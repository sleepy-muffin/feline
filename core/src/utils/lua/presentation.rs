//! PresentationML (`.pptx`) building for the Lua extension.
//!
//! A new deck is a complete 16:9 package — presentation, slide master, blank
//! layout, theme, and the presentation/view/table-style parts PowerPoint expects
//! — with no slides yet. A slide is described by a `SlideSpec`: an optional
//! title and body drawn in the classic geometry, an optional background, and any
//! number of positioned shapes (text boxes, rectangles, rounded cards and
//! ellipses) written as DrawingML. Slides and their shapes can still be edited
//! afterwards through the parts handle, which every container exposes.

use super::container::{self, Container};
use super::extract::{self, Element, Node};
use super::image;
use super::xml;
use crate::utils::workspace::Workspace;

const THEME_XML: &str = include_str!("res/pptx_theme.xml");
const MASTER_XML: &str = include_str!("res/pptx_master.xml");
const LAYOUT_XML: &str = include_str!("res/pptx_layout.xml");
const PRES_PROPS_XML: &str = include_str!("res/pptx_pres_props.xml");
const VIEW_PROPS_XML: &str = include_str!("res/pptx_view_props.xml");
const TABLE_STYLES_XML: &str = include_str!("res/pptx_table_styles.xml");

const CONTENT_TYPES_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    "<Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>",
    "<Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>",
    "<Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>",
    "<Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>",
    "<Override PartName=\"/ppt/presProps.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presProps+xml\"/>",
    "<Override PartName=\"/ppt/viewProps.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.viewProps+xml\"/>",
    "<Override PartName=\"/ppt/tableStyles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml\"/>",
    "</Types>"
);

const ROOT_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/>",
    "</Relationships>"
);

const PRESENTATION_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" ",
    "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" ",
    "xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" saveSubsetFonts=\"1\">",
    "<p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rIdMaster\"/></p:sldMasterIdLst>",
    "<p:sldIdLst></p:sldIdLst>",
    "<p:sldSz cx=\"12192000\" cy=\"6858000\"/>",
    "<p:notesSz cx=\"6858000\" cy=\"9144000\"/>",
    "<p:defaultTextStyle><a:defPPr><a:defRPr lang=\"en-US\"/></a:defPPr></p:defaultTextStyle>",
    "</p:presentation>"
);

const PRESENTATION_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rIdMaster\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>",
    "<Relationship Id=\"rIdPresProps\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/presProps\" Target=\"presProps.xml\"/>",
    "<Relationship Id=\"rIdViewProps\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/viewProps\" Target=\"viewProps.xml\"/>",
    "<Relationship Id=\"rIdTableStyles\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/tableStyles\" Target=\"tableStyles.xml\"/>",
    "</Relationships>"
);

const MASTER_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rIdLayout\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>",
    "<Relationship Id=\"rIdTheme\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme\" Target=\"../theme/theme1.xml\"/>",
    "</Relationships>"
);

const LAYOUT_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rIdMaster\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/>",
    "</Relationships>"
);

const SLIDE_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rIdLayout\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>",
    "</Relationships>"
);

/// The 16:9 slide canvas, in English Metric Units (1 inch = 914400 EMU).
pub(crate) const SLIDE_WIDTH: i64 = 12_192_000;
pub(crate) const SLIDE_HEIGHT: i64 = 6_858_000;

const IMAGE_RELATIONSHIP: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Anchor {
    Top,
    Middle,
    Bottom,
}

impl Anchor {
    fn attr(self) -> &'static str {
        match self {
            Anchor::Top => "t",
            Anchor::Middle => "ctr",
            Anchor::Bottom => "b",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Left,
    Center,
    Right,
}

impl Align {
    fn attr(self) -> &'static str {
        match self {
            Align::Left => "l",
            Align::Center => "ctr",
            Align::Right => "r",
        }
    }
}

/// A paragraph inside a text box: runs plus paragraph-level layout.
#[derive(Default)]
pub(crate) struct Paragraph {
    pub(crate) runs: Vec<Run>,
    pub(crate) align: Option<Align>,
    /// Line spacing multiplier (1.5 = 150%).
    pub(crate) line: Option<f64>,
    /// Space before/after, in points.
    pub(crate) before: Option<f64>,
    pub(crate) after: Option<f64>,
    /// Bullet character; `None` explicitly removes bullets.
    pub(crate) bullet: Option<String>,
    /// Left indent and hanging indent for bulleted paragraphs, in EMU.
    pub(crate) indent: Option<i64>,
}

/// A run of text with uniform formatting.
#[derive(Default)]
pub(crate) struct Run {
    pub(crate) text: String,
    /// Font size in hundredths of a point (1800 = 18 pt).
    pub(crate) size: Option<u32>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) color: Option<String>,
    pub(crate) font: Option<String>,
}

/// A positioned text box.
pub(crate) struct TextBox {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) cx: i64,
    pub(crate) cy: i64,
    pub(crate) paragraphs: Vec<Paragraph>,
    pub(crate) anchor: Anchor,
    pub(crate) fill: Option<String>,
}

/// A positioned preset shape (rect, roundRect, ellipse).
pub(crate) struct ShapeBox {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) cx: i64,
    pub(crate) cy: i64,
    pub(crate) fill: Option<String>,
    pub(crate) line: Option<String>,
    /// Outline width in EMU (12700 = 1 pt).
    pub(crate) line_width: Option<i64>,
    /// Rounded-corner adjustment (0..50000) for `roundRect`.
    pub(crate) radius: Option<i64>,
    pub(crate) prst: Option<String>,
}

/// A positioned picture. A zero extent means "use the intrinsic size".
pub(crate) struct PictureBox {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) cx: i64,
    pub(crate) cy: i64,
    pub(crate) image: image::Image,
}

pub(crate) enum Shape {
    Text(TextBox),
    Preset(ShapeBox),
    Picture(PictureBox),
}

pub(crate) struct SlideSpec {
    pub(crate) title: Option<String>,
    pub(crate) body: Vec<String>,
    pub(crate) background: Option<String>,
    pub(crate) shapes: Vec<Shape>,
}

impl SlideSpec {
    /// The classic "title + body" slide, kept for the positional call form.
    pub(crate) fn legacy(title: Option<String>, body: Vec<String>) -> Self {
        Self { title, body, background: None, shapes: Vec::new() }
    }
}

pub(crate) fn create(workspace: &Workspace, raw: &str) -> Result<Container, String> {
    Container::from_entries(
        workspace,
        raw,
        vec![
            ("[Content_Types].xml".to_owned(), CONTENT_TYPES_XML.as_bytes().to_vec()),
            ("_rels/.rels".to_owned(), ROOT_RELS_XML.as_bytes().to_vec()),
            ("ppt/presentation.xml".to_owned(), PRESENTATION_XML.as_bytes().to_vec()),
            (
                "ppt/_rels/presentation.xml.rels".to_owned(),
                PRESENTATION_RELS_XML.as_bytes().to_vec(),
            ),
            ("ppt/slideMasters/slideMaster1.xml".to_owned(), MASTER_XML.as_bytes().to_vec()),
            (
                "ppt/slideMasters/_rels/slideMaster1.xml.rels".to_owned(),
                MASTER_RELS_XML.as_bytes().to_vec(),
            ),
            ("ppt/slideLayouts/slideLayout1.xml".to_owned(), LAYOUT_XML.as_bytes().to_vec()),
            (
                "ppt/slideLayouts/_rels/slideLayout1.xml.rels".to_owned(),
                LAYOUT_RELS_XML.as_bytes().to_vec(),
            ),
            ("ppt/theme/theme1.xml".to_owned(), THEME_XML.as_bytes().to_vec()),
            ("ppt/presProps.xml".to_owned(), PRES_PROPS_XML.as_bytes().to_vec()),
            ("ppt/viewProps.xml".to_owned(), VIEW_PROPS_XML.as_bytes().to_vec()),
            ("ppt/tableStyles.xml".to_owned(), TABLE_STYLES_XML.as_bytes().to_vec()),
        ],
    )
}

/// Append a slide described by `spec`, returning its 1-based number.
pub(crate) fn add_slide(package: &mut Container, spec: &SlideSpec) -> Result<u32, String> {
    let presentation = package.read("ppt/presentation.xml").map_err(|_| {
        "This archive is not a presentation; use pptx.create or open a .pptx file.".to_owned()
    })?;
    let index = next_slide_index(package);
    let parts = slide_xml(package, spec)?;
    package.write(&format!("ppt/slides/slide{index}.xml"), parts.xml.as_bytes())?;
    let mut rels = SLIDE_RELS_XML.to_owned();
    for element in &parts.relationships {
        rels = add_to_part(rels.as_bytes(), "</Relationships>", element)?;
    }
    package.write(&format!("ppt/slides/_rels/slide{index}.xml.rels"), rels.as_bytes())?;
    for (extension, content_type) in &parts.defaults {
        add_default_content_type(package, extension, content_type)?;
    }

    let rels = package
        .read("ppt/_rels/presentation.xml.rels")
        .map_err(|err| format!("This archive is not a presentation: {err}"))?;
    let relationship = format!(
        "<Relationship Id=\"rIdSlide{index}\" \
         Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" \
         Target=\"slides/slide{index}.xml\"/>"
    );
    package.write(
        "ppt/_rels/presentation.xml.rels",
        add_to_part(&rels, "</Relationships>", &relationship)?.as_bytes(),
    )?;

    let content_types = package
        .read("[Content_Types].xml")
        .map_err(|err| format!("This archive has no content types: {err}"))?;
    let override_element = format!(
        "<Override PartName=\"/ppt/slides/slide{index}.xml\" \
         ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
    );
    package.write(
        "[Content_Types].xml",
        add_to_part(&content_types, "</Types>", &override_element)?.as_bytes(),
    )?;

    let presentation = String::from_utf8(presentation)
        .map_err(|err| format!("`ppt/presentation.xml` is not valid UTF-8: {err}"))?;
    let slide_id = format!("<p:sldId id=\"{}\" r:id=\"rIdSlide{index}\"/>", 255 + index);
    let updated = xml::insert_before(&presentation, "</p:sldIdLst>", &slide_id)?;
    package.write("ppt/presentation.xml", updated.as_bytes())?;
    Ok(index)
}

fn slide_xml(package: &mut Container, spec: &SlideSpec) -> Result<SlideParts, String> {
    let mut shapes = String::new();
    let mut relationships = Vec::new();
    let mut defaults = Vec::new();
    let mut media_index = next_media_index(package);
    let mut next_id = 2;
    // A spec with explicit shapes owns the layout; the automatic title and body
    // boxes are only drawn for the classic title/body form.
    if spec.shapes.is_empty() {
        if let Some(title) = spec.title.as_deref().filter(|title| !title.trim().is_empty()) {
            let paragraphs = title.lines().map(|line| Paragraph {
                runs: vec![Run {
                    text: line.to_owned(),
                    size: Some(3200),
                    bold: true,
                    ..Run::default()
                }],
                ..Paragraph::default()
            });
            let title_box = TextBox {
                x: 838_200,
                y: 365_125,
                cx: 10_515_600,
                cy: 1_325_563,
                paragraphs: paragraphs.collect(),
                anchor: Anchor::Top,
                fill: None,
            };
            shapes.push_str(&text_box(next_id, "Title", &title_box));
            next_id += 1;
        }
        if !spec.body.is_empty() {
            let paragraphs = spec.body.iter().map(|line| Paragraph {
                runs: vec![Run { text: line.clone(), size: Some(1800), ..Run::default() }],
                ..Paragraph::default()
            });
            let body_box = TextBox {
                x: 838_200,
                y: 1_825_625,
                cx: 10_515_600,
                cy: 4_351_338,
                paragraphs: paragraphs.collect(),
                anchor: Anchor::Top,
                fill: None,
            };
            shapes.push_str(&text_box(next_id, "Body", &body_box));
            next_id += 1;
        }
    }
    for shape in &spec.shapes {
        match shape {
            Shape::Picture(picture) => {
                let media = format!("ppt/media/image{media_index}.{}", picture.image.extension);
                let rid = format!("rIdImage{media_index}");
                media_index += 1;
                package.write(&media, &picture.image.bytes)?;
                relationships.push(format!(
                    "<Relationship Id=\"{rid}\" Type=\"{IMAGE_RELATIONSHIP}\" \
                     Target=\"../media/{media}\"/>"
                ));
                defaults.push((picture.image.extension, picture.image.content_type));
                shapes.push_str(&picture_xml(next_id, &rid, picture));
            }
            other => shapes.push_str(&shape_xml(next_id, other)),
        }
        next_id += 1;
    }
    let background = match spec.background.as_deref() {
        Some(color) => format!(
            "<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill>\
             <a:effectLst/></p:bgPr></p:bg>"
        ),
        None => String::new(),
    };
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
         xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\
         <p:cSld>{background}<p:spTree>{group_shape}{shapes}</p:spTree></p:cSld>\
         <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>",
        group_shape = GROUP_SHAPE,
    );
    Ok(SlideParts { xml, relationships, defaults })
}

struct SlideParts {
    xml: String,
    relationships: Vec<String>,
    defaults: Vec<(&'static str, &'static str)>,
}

fn picture_xml(id: u32, rid: &str, picture: &PictureBox) -> String {
    let (cx, cy) = match (picture.cx > 0, picture.cy > 0) {
        (true, true) => (picture.cx, picture.cy),
        (true, false) => (picture.cx, picture.image.height_for(picture.cx)),
        (false, true) => (picture.image.width_for(picture.cy), picture.cy),
        (false, false) => picture.image.native(96.0),
    };
    format!(
        "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"Picture {id}\"/>\
         <p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>\
         <p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>\
         <p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
        picture.x, picture.y
    )
}

fn next_media_index(package: &Container) -> u32 {
    package.parts().iter().filter(|part| part.starts_with("ppt/media/")).count() as u32 + 1
}

fn add_default_content_type(
    package: &mut Container,
    extension: &str,
    content_type: &str,
) -> Result<(), String> {
    let types = package.read("[Content_Types].xml")?;
    let types = String::from_utf8(types)
        .map_err(|err| format!("`[Content_Types].xml` is not valid UTF-8: {err}"))?;
    if types.contains(&format!("Extension=\"{extension}\"")) {
        return Ok(());
    }
    let element = format!("<Default Extension=\"{extension}\" ContentType=\"{content_type}\"/>");
    let updated = add_to_part(types.as_bytes(), "</Types>", &element)?;
    package.write("[Content_Types].xml", updated.as_bytes())
}

fn shape_xml(id: u32, shape: &Shape) -> String {
    match shape {
        Shape::Text(text) => text_box(id, &format!("TextBox{id}"), text),
        Shape::Preset(shape) => preset_shape(id, shape),
        Shape::Picture(_) => String::new(),
    }
}

fn text_box(id: u32, name: &str, text: &TextBox) -> String {
    let fill = match text.fill.as_deref() {
        Some(color) => format!("<a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill>"),
        None => String::new(),
    };
    let mut paragraphs = String::new();
    for paragraph in &text.paragraphs {
        paragraphs.push_str(&paragraph_xml(paragraph));
    }
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr txBox=\"1\"/>\
         <p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/>\
         <a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>\
         {fill}</p:spPr><p:txBody><a:bodyPr wrap=\"square\" anchor=\"{}\"/>\
         <a:lstStyle/>{paragraphs}</p:txBody></p:sp>",
        text.x,
        text.y,
        text.cx,
        text.cy,
        text.anchor.attr(),
    )
}

fn preset_shape(id: u32, shape: &ShapeBox) -> String {
    let preset = shape.prst.as_deref().unwrap_or("rect");
    let adjustments = match shape.radius {
        Some(radius) => format!(
            "<a:avLst><a:gd name=\"adj\" fmla=\"val {}\"/></a:avLst>",
            radius.clamp(0, 50_000)
        ),
        None => "<a:avLst/>".to_owned(),
    };
    let fill = match shape.fill.as_deref() {
        Some(color) => format!("<a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill>"),
        None => "<a:noFill/>".to_owned(),
    };
    let line = match shape.line.as_deref() {
        Some(color) => {
            let width = shape.line_width.unwrap_or(9_525).max(0);
            format!(
                "<a:ln w=\"{width}\"><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill></a:ln>"
            )
        }
        None => "<a:ln><a:noFill/></a:ln>".to_owned(),
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Shape{id}\"/><p:cNvSpPr/><p:nvPr/>\
         </p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/>\
         </a:xfrm><a:prstGeom prst=\"{}\">{adjustments}</a:prstGeom>{fill}{line}</p:spPr></p:sp>",
        shape.x, shape.y, shape.cx, shape.cy, preset
    )
}

fn paragraph_xml(paragraph: &Paragraph) -> String {
    let mut properties = String::new();
    if let Some(align) = paragraph.align {
        properties.push_str(&format!(" algn=\"{}\"", align.attr()));
    }
    if let Some(indent) = paragraph.indent {
        properties.push_str(&format!(" marL=\"{indent}\" indent=\"-{indent}\""));
    }
    let mut inner = String::new();
    if let Some(line) = paragraph.line.filter(|line| *line > 0.0) {
        inner.push_str(&format!(
            "<a:lnSpc><a:spcPct val=\"{}\"/></a:lnSpc>",
            (line * 100_000.0).round() as i64
        ));
    }
    if let Some(before) = paragraph.before.filter(|before| *before >= 0.0) {
        inner.push_str(&format!(
            "<a:spcBef><a:spcPts val=\"{}\"/></a:spcBef>",
            (before * 100.0).round() as i64
        ));
    }
    if let Some(after) = paragraph.after.filter(|after| *after >= 0.0) {
        inner.push_str(&format!(
            "<a:spcAft><a:spcPts val=\"{}\"/></a:spcAft>",
            (after * 100.0).round() as i64
        ));
    }
    match paragraph.bullet.as_deref().and_then(|bullet| bullet.chars().next()) {
        Some(character) => inner.push_str(&format!(
            "<a:buFont typeface=\"Arial\"/><a:buChar char=\"{}\"/>",
            xml::escape_attr(&character.to_string())
        )),
        None => inner.push_str("<a:buNone/>"),
    }
    let runs: String = paragraph.runs.iter().map(run_xml).collect();
    if inner.is_empty() && runs.is_empty() {
        return "<a:p/>".to_owned();
    }
    format!("<a:p><a:pPr{properties}>{inner}</a:pPr>{runs}</a:p>")
}

fn run_xml(run: &Run) -> String {
    let mut attributes = String::from(" lang=\"en-US\"");
    if let Some(size) = run.size {
        attributes.push_str(&format!(" sz=\"{size}\""));
    }
    if run.bold {
        attributes.push_str(" b=\"1\"");
    }
    if run.italic {
        attributes.push_str(" i=\"1\"");
    }
    attributes.push_str(" dirty=\"0\"");
    let mut inner = String::new();
    if let Some(color) = run.color.as_deref() {
        inner.push_str(&format!("<a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill>"));
    }
    if let Some(font) = run.font.as_deref() {
        let font = xml::escape_attr(font);
        inner.push_str(&format!("<a:latin typeface=\"{font}\"/><a:ea typeface=\"{font}\"/>"));
    }
    let properties = if inner.is_empty() {
        format!("<a:rPr{attributes}/>")
    } else {
        format!("<a:rPr{attributes}>{inner}</a:rPr>")
    };
    format!("<a:r>{properties}<a:t>{}</a:t></a:r>", xml::escape_text(&run.text))
}

const GROUP_SHAPE: &str = concat!(
    "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>",
    "<p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/>",
    "<a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>"
);

fn next_slide_index(package: &Container) -> u32 {
    package
        .parts()
        .iter()
        .filter_map(|name| {
            name.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

fn add_to_part(existing: &[u8], closing: &str, addition: &str) -> Result<String, String> {
    let existing = String::from_utf8(existing.to_vec())
        .map_err(|err| format!("A package part is not valid UTF-8: {err}"))?;
    xml::insert_before(&existing, closing, addition)
}

/// One slide as a reader sees it: its title, the text of its other shapes, and
/// whether a picture is on it.
pub(crate) struct Slide {
    pub(crate) title: String,
    pub(crate) paragraphs: Vec<String>,
    pub(crate) shapes: usize,
    pub(crate) has_picture: bool,
}

/// Read every slide in presentation order, resolving `sldId` through the
/// presentation's relationships so a deck built elsewhere still reads correctly.
pub(crate) fn read_slides(package: &Container) -> Result<Vec<Slide>, String> {
    let parts = slide_parts(package)?;
    let mut slides = Vec::with_capacity(parts.len());
    for part in parts {
        let data = package.read(&part).map_err(|err| format!("Could not read `{part}`: {err}"))?;
        let source =
            String::from_utf8(data).map_err(|err| format!("`{part}` is not valid UTF-8: {err}"))?;
        let root = extract::parse_xml(&source)?;
        let tree = root
            .child("cSld")
            .and_then(|canvas| canvas.child("spTree"))
            .or_else(|| root.child("spTree"))
            .ok_or_else(|| format!("`{part}` has no `spTree` element."))?;
        let mut slide =
            Slide { title: String::new(), paragraphs: Vec::new(), shapes: 0, has_picture: false };
        for child in &tree.children {
            let Node::Element(shape) = child else { continue };
            match shape.name.as_str() {
                "sp" => {
                    slide.shapes += 1;
                    let text = shape_text(shape);
                    if text.is_empty() {
                        continue;
                    }
                    if slide.title.is_empty() && is_title_shape(shape) {
                        slide.title = text;
                    } else {
                        slide.paragraphs.push(text);
                    }
                }
                "pic" => {
                    slide.shapes += 1;
                    slide.has_picture = true;
                }
                "graphicFrame" | "cxnSp" | "grpSp" => slide.shapes += 1,
                _ => {}
            }
        }
        slides.push(slide);
    }
    Ok(slides)
}

/// The slide parts in the order `sldIdLst` names them, or by their part number
/// when the presentation has no usable relationship map.
fn slide_parts(package: &Container) -> Result<Vec<String>, String> {
    if let Ok(data) = package.read("ppt/presentation.xml") {
        if let Ok(source) = String::from_utf8(data) {
            if let Ok(root) = extract::parse_xml(&source) {
                let relationships = container::read_relationships(package, "ppt/presentation.xml");
                if let Some(list) = root.child("sldIdLst") {
                    let parts: Vec<String> = list
                        .children
                        .iter()
                        .filter_map(|child| match child {
                            Node::Element(id) if id.name == "sldId" => Some(id),
                            _ => None,
                        })
                        // `sldId` carries a numeric `id` and a `r:id`; local names
                        // collide, so look the value up in the relationship map.
                        .filter_map(|id| {
                            id.attrs.iter().find_map(|(_, value)| relationships.get(value))
                        })
                        .map(|target| container::resolve_target("ppt/presentation.xml", target))
                        .filter(|part| !part.is_empty())
                        .collect();
                    if !parts.is_empty() {
                        return Ok(parts);
                    }
                }
            }
        }
    }
    let mut parts: Vec<(u32, String)> = package
        .parts()
        .into_iter()
        .filter_map(|name| {
            let index =
                name.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse::<u32>().ok()?;
            Some((index, name))
        })
        .collect();
    parts.sort_by_key(|(index, _)| *index);
    if parts.is_empty() {
        return Err("This archive is not a presentation: it has no slides.".to_owned());
    }
    Ok(parts.into_iter().map(|(_, name)| name).collect())
}

fn shape_text(shape: &Element) -> String {
    let Some(body) = shape.child("txBody") else { return String::new() };
    let mut lines = Vec::new();
    for child in &body.children {
        let Node::Element(paragraph) = child else { continue };
        if paragraph.name != "p" {
            continue;
        }
        let text = paragraph_text(paragraph);
        if !text.trim().is_empty() {
            lines.push(text.trim_end().to_owned());
        }
    }
    lines.join("\n")
}

/// Runs are concatenated without separators; a line break becomes a newline.
fn paragraph_text(paragraph: &Element) -> String {
    let mut text = String::new();
    collect_paragraph_text(paragraph, &mut text);
    text
}

fn collect_paragraph_text(element: &Element, out: &mut String) {
    for child in &element.children {
        match child {
            Node::Text(value) => out.push_str(value),
            Node::Element(element) if element.name == "br" => out.push('\n'),
            Node::Element(element) => collect_paragraph_text(element, out),
        }
    }
}

fn is_title_shape(shape: &Element) -> bool {
    let placeholder = shape
        .child("nvSpPr")
        .and_then(|properties| properties.child("nvPr"))
        .and_then(|properties| properties.child("ph"));
    if let Some(kind) = placeholder.and_then(|placeholder| placeholder.attr("type")) {
        if kind.eq_ignore_ascii_case("title") || kind.eq_ignore_ascii_case("ctrTitle") {
            return true;
        }
    }
    // The classic boxes this module writes carry no placeholder; their name says it.
    shape_name(shape).is_some_and(|name| name.eq_ignore_ascii_case("title"))
}

fn shape_name(shape: &Element) -> Option<&str> {
    shape
        .child("nvSpPr")
        .and_then(|properties| properties.child("cNvPr"))
        .and_then(|properties| properties.attr("name"))
}
