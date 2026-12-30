//! Direct `.docx` support for the Lua extension.
//!
//! A new document starts from a complete package — content types, relationships,
//! WordprocessingML body, styles, settings and core properties — so a generated
//! file opens with a sane typographic baseline (A4 page, 12 pt East Asian body
//! text, single-spaced headings and Chinese line-breaking defaults). Opening an
//! existing document loads its parts into memory so a script can inspect and
//! rewrite them without manual unzip/repack steps.

use super::container::Container;
use super::{body, extract, image, markdown, xml};
use crate::utils::workspace::Workspace;

const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const REL_HEADER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const REL_FOOTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
const REL_IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

const STYLES_XML: &str = include_str!("res/docx_styles.xml");

const NUMBERING_XML: &str = include_str!("res/docx_numbering.xml");

const CONTENT_TYPES_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    "<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>",
    "<Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>",
    "<Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/>",
    "<Override PartName=\"/word/settings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml\"/>",
    "<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>",
    "</Types>"
);

const ROOT_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>",
    "<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>",
    "</Relationships>"
);

const STYLES_RELATIONSHIP: &str = concat!(
    "<Relationship Id=\"rId1\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" ",
    "Target=\"styles.xml\"/>"
);

const SETTINGS_RELATIONSHIP: &str = concat!(
    "<Relationship Id=\"rIdSettings\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings\" ",
    "Target=\"settings.xml\"/>"
);

const NUMBERING_RELATIONSHIP: &str = concat!(
    "<Relationship Id=\"rIdNumbering\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" ",
    "Target=\"numbering.xml\"/>"
);

const SETTINGS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">",
    "<w:updateFields w:val=\"true\"/>",
    "<w:compat><w:compatSetting w:name=\"compatibilityMode\" ",
    "w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat>",
    "</w:settings>"
);

const DOCUMENT_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" ",
    "Target=\"styles.xml\"/>",
    "<Relationship Id=\"rIdSettings\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings\" ",
    "Target=\"settings.xml\"/>",
    "<Relationship Id=\"rIdNumbering\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" ",
    "Target=\"numbering.xml\"/>",
    "</Relationships>"
);

pub(crate) struct Docx {
    container: Container,
}

impl Docx {
    pub(crate) fn open(workspace: &Workspace, raw: &str) -> Result<Self, String> {
        Ok(Self { container: Container::open(workspace, raw)? })
    }

    pub(crate) fn create(
        workspace: &Workspace,
        raw: &str,
        text: Option<&str>,
    ) -> Result<Self, String> {
        let title = text.and_then(|text| first_line(text));
        Self::create_with_body(
            workspace,
            raw,
            &text_body(text),
            DOCUMENT_RELS_XML.to_owned(),
            title.as_deref(),
        )
    }

    pub(crate) fn from_markdown(
        workspace: &Workspace,
        raw: &str,
        markdown_text: &str,
    ) -> Result<Self, String> {
        let rendered = markdown::render(markdown_text);
        let rels = document_rels_xml(&rendered.links);
        Self::create_with_body(
            workspace,
            raw,
            &rendered.body,
            rels,
            markdown_title(markdown_text).as_deref(),
        )
    }

    fn create_with_body(
        workspace: &Workspace,
        raw: &str,
        body: &str,
        document_rels: String,
        title: Option<&str>,
    ) -> Result<Self, String> {
        let container = Container::from_entries(
            workspace,
            raw,
            vec![
                ("[Content_Types].xml".to_owned(), CONTENT_TYPES_XML.as_bytes().to_vec()),
                ("_rels/.rels".to_owned(), ROOT_RELS_XML.as_bytes().to_vec()),
                ("word/document.xml".to_owned(), document_xml(body).into_bytes()),
                ("word/styles.xml".to_owned(), STYLES_XML.as_bytes().to_vec()),
                ("word/numbering.xml".to_owned(), NUMBERING_XML.as_bytes().to_vec()),
                ("word/settings.xml".to_owned(), SETTINGS_XML.as_bytes().to_vec()),
                ("word/_rels/document.xml.rels".to_owned(), document_rels.into_bytes()),
                ("docProps/core.xml".to_owned(), core_properties(title).into_bytes()),
            ],
        )?;
        Ok(Self { container })
    }

    pub(crate) fn to_markdown(&self) -> Result<String, String> {
        let document = self.read("word/document.xml")?;
        let document = std::str::from_utf8(&document)
            .map_err(|err| format!("`word/document.xml` is not valid UTF-8: {err}"))?;
        let relationships = match self.read("word/_rels/document.xml.rels") {
            Ok(data) => String::from_utf8(data).map_err(|err| {
                format!("`word/_rels/document.xml.rels` is not valid UTF-8: {err}")
            })?,
            Err(_) => String::new(),
        };
        let numbering = match self.read("word/numbering.xml") {
            Ok(data) => String::from_utf8(data)
                .map_err(|err| format!("`word/numbering.xml` is not valid UTF-8: {err}"))?,
            Err(_) => String::new(),
        };
        extract::document_to_markdown(document, &relationships, &numbering)
    }

    pub(crate) fn parts(&self) -> Vec<String> {
        self.container.parts()
    }

    /// The body's direct children, the anchors `before` can name.
    pub(crate) fn blocks(&self) -> Result<Vec<body::Block>, String> {
        body::blocks(&self.read_string("word/document.xml")?)
    }

    pub(crate) fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.container.read(name)
    }

    pub(crate) fn write(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        self.container.write(name, data)
    }

    pub(crate) fn remove(&mut self, name: &str) -> Result<(), String> {
        self.container.remove(name)
    }

    pub(crate) fn save(&self, dest: Option<&str>) -> Result<String, String> {
        self.container.save(dest)
    }

    pub(crate) fn workspace(&self) -> &Workspace {
        self.container.workspace()
    }

    /// Insert a table-of-contents field; `before` places it (see [`Anchor`]).
    pub(crate) fn add_toc(
        &mut self,
        depth: u32,
        title: Option<&str>,
        before: Option<&Anchor>,
    ) -> Result<(), String> {
        let document = self.read_string("word/document.xml")?;
        let depth = depth.clamp(1, 9);
        let mut xml = String::new();
        if let Some(title) = title.filter(|title| !title.trim().is_empty()) {
            xml.push_str("<w:p><w:r><w:rPr><w:b/><w:sz w:val=\"32\"/><w:szCs w:val=\"32\"/></w:rPr><w:t xml:space=\"preserve\">");
            xml.push_str(&xml::escape_text(title));
            xml.push_str("</w:t></w:r></w:p>");
        }
        xml.push_str(&toc_field(depth));
        let mut updated = document;
        insert_at(&mut updated, &xml, before)?;
        self.write_string("word/document.xml", &updated)
    }

    /// Insert a manual page break; `before` places it like `add_toc`.
    pub(crate) fn add_page_break(&mut self, before: Option<&Anchor>) -> Result<(), String> {
        let mut document = self.read_string("word/document.xml")?;
        insert_at(&mut document, "<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>", before)?;
        self.write_string("word/document.xml", &document)
    }

    /// Replace the default header with one paragraph per line.
    pub(crate) fn set_header(&mut self, lines: &[String]) -> Result<(), String> {
        self.set_header_footer(HeaderFooter::Header, lines, false)
    }

    /// Replace the default footer. `page_numbers` appends a centred "Page X of Y".
    pub(crate) fn set_footer(
        &mut self,
        lines: &[String],
        page_numbers: bool,
    ) -> Result<(), String> {
        self.set_header_footer(HeaderFooter::Footer, lines, page_numbers)
    }

    /// Append (or place, with `options.before`) an inline picture.
    pub(crate) fn add_picture(
        &mut self,
        image: &image::Image,
        options: &PictureOptions,
    ) -> Result<(), String> {
        let (cx, cy) = picture_size(image, options);
        let part = self.next_media_name(image.extension);
        self.container.write(&part, &image.bytes)?;
        self.ensure_default_content_type(image.extension, image.content_type)?;
        let rid = self.ensure_relationship(
            "word/_rels/document.xml.rels",
            REL_IMAGE,
            &format!("media/{}", part.trim_start_matches("word/media/")),
            "rIdImage",
        )?;
        let mut document = self.read_string("word/document.xml")?;
        ensure_document_namespaces(
            &mut document,
            &[("wp", NS_WP), ("a", NS_A), ("pic", NS_PIC), ("r", NS_R)],
        );
        let id = document.matches("<wp:docPr").count() + 1;
        let picture = inline_picture(id, &rid, cx, cy);
        insert_at(
            &mut document,
            &format!("<w:p><w:r>{picture}</w:r></w:p>"),
            options.before.as_ref(),
        )?;
        self.write_string("word/document.xml", &document)
    }

    fn set_header_footer(
        &mut self,
        kind: HeaderFooter,
        lines: &[String],
        page_numbers: bool,
    ) -> Result<(), String> {
        if lines.iter().all(|line| line.trim().is_empty()) && !page_numbers {
            return Err("Provide at least one header or footer line.".to_owned());
        }
        let part = format!("word/{}", kind.part());
        self.write_string(&part, &header_footer_xml(kind.tag(), lines, page_numbers))?;
        self.ensure_content_type_override(&part, kind.content_type())?;
        let rid = self.ensure_relationship(
            "word/_rels/document.xml.rels",
            kind.relationship_type(),
            kind.part(),
            kind.relationship_id(),
        )?;
        let mut document = self.read_string("word/document.xml")?;
        ensure_document_namespaces(&mut document, &[("r", NS_R)]);
        set_section_reference(&mut document, kind.reference_tag(), &rid)?;
        self.write_string("word/document.xml", &document)
    }

    fn read_string(&self, name: &str) -> Result<String, String> {
        let data = self.read(name)?;
        String::from_utf8(data).map_err(|err| format!("`{name}` is not valid UTF-8: {err}"))
    }

    fn write_string(&mut self, name: &str, data: &str) -> Result<(), String> {
        self.write(name, data.as_bytes())
    }

    fn next_media_name(&self, extension: &str) -> String {
        for index in 1.. {
            let name = format!("word/media/image{index}.{extension}");
            if !self.parts().iter().any(|part| part == &name) {
                return name;
            }
        }
        unreachable!()
    }

    fn ensure_default_content_type(
        &mut self,
        extension: &str,
        content_type: &str,
    ) -> Result<(), String> {
        let types = self.read_string("[Content_Types].xml")?;
        if types.contains(&format!("Extension=\"{extension}\"")) {
            return Ok(());
        }
        let element =
            format!("<Default Extension=\"{extension}\" ContentType=\"{content_type}\"/>");
        let updated = insert_last(&types, "</Types>", &element)?;
        self.write_string("[Content_Types].xml", &updated)
    }

    fn ensure_content_type_override(
        &mut self,
        part: &str,
        content_type: &str,
    ) -> Result<(), String> {
        let types = self.read_string("[Content_Types].xml")?;
        if types.contains(&format!("PartName=\"/{part}\"")) {
            return Ok(());
        }
        let element = format!("<Override PartName=\"/{part}\" ContentType=\"{content_type}\"/>");
        let updated = insert_last(&types, "</Types>", &element)?;
        self.write_string("[Content_Types].xml", &updated)
    }

    /// Reuse an existing relationship of `rel_type`, or add one with `base_id`.
    fn ensure_relationship(
        &mut self,
        rels_part: &str,
        rel_type: &str,
        target: &str,
        base_id: &str,
    ) -> Result<String, String> {
        let rels = self.read_string(rels_part)?;
        if let Some(id) = relationship_id(&rels, rel_type) {
            return Ok(id);
        }
        let id = unique_relationship_id(&rels, base_id);
        let element =
            format!("<Relationship Id=\"{id}\" Type=\"{rel_type}\" Target=\"{target}\"/>");
        let updated = insert_last(&rels, "</Relationships>", &element)?;
        self.write_string(rels_part, &updated)?;
        Ok(id)
    }
}

/// Where a new body block goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Anchor {
    /// A raw `word/document.xml` substring: kept for compatibility, fragile.
    Marker(String),
    /// A 1-based index into the blocks listed by [`Docx::blocks`].
    Block(usize),
}

/// Image sizing overrides; unset fields fall back to the intrinsic size.
pub(crate) struct PictureOptions {
    pub(crate) width_emu: Option<i64>,
    pub(crate) height_emu: Option<i64>,
    pub(crate) dpi: Option<f64>,
    /// Where the picture's paragraph goes.
    pub(crate) before: Option<Anchor>,
}

impl PictureOptions {
    pub(crate) fn new(width_emu: Option<i64>, height_emu: Option<i64>, dpi: Option<f64>) -> Self {
        Self { width_emu, height_emu, dpi, before: None }
    }
}

fn picture_size(image: &image::Image, options: &PictureOptions) -> (i64, i64) {
    let (native_width, native_height) = image.native(options.dpi.unwrap_or(96.0));
    match (options.width_emu, options.height_emu) {
        (Some(width), Some(height)) => (width.max(1), height.max(1)),
        (Some(width), None) => (width.max(1), image.height_for(width.max(1))),
        (None, Some(height)) => (image.width_for(height.max(1)), height.max(1)),
        (None, None) => (native_width, native_height),
    }
}

enum HeaderFooter {
    Header,
    Footer,
}

impl HeaderFooter {
    fn tag(&self) -> &'static str {
        match self {
            Self::Header => "hdr",
            Self::Footer => "ftr",
        }
    }

    fn part(&self) -> &'static str {
        match self {
            Self::Header => "header1.xml",
            Self::Footer => "footer1.xml",
        }
    }

    fn reference_tag(&self) -> &'static str {
        match self {
            Self::Header => "headerReference",
            Self::Footer => "footerReference",
        }
    }

    fn relationship_type(&self) -> &'static str {
        match self {
            Self::Header => REL_HEADER,
            Self::Footer => REL_FOOTER,
        }
    }

    fn relationship_id(&self) -> &'static str {
        match self {
            Self::Header => "rIdHeader",
            Self::Footer => "rIdFooter",
        }
    }

    fn content_type(&self) -> &'static str {
        match self {
            Self::Header => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"
            }
            Self::Footer => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"
            }
        }
    }
}

fn first_line(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|line| !line.is_empty()).map(|line| clip(line, 120))
}

/// The title metadata is the first level-one heading; other headings are skipped.
fn markdown_title(markdown_text: &str) -> Option<String> {
    markdown_text.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix("# ")?;
        let title = rest.trim().trim_end_matches('#').trim();
        if title.is_empty() { None } else { Some(clip(title, 120)) }
    })
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn text_body(text: Option<&str>) -> String {
    let mut body = String::new();
    match text {
        Some(text) if !text.is_empty() => {
            for line in text.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line);
                append_paragraph(&mut body, line);
            }
        }
        _ => body.push_str("<w:p/>"),
    }
    body
}

fn document_xml(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
		 <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
		 xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
		 <w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
		 <w:pgMar w:top=\"1440\" w:right=\"1800\" w:bottom=\"1440\" w:left=\"1800\" \
		 w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"
    )
}

fn core_properties(title: Option<&str>) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
		 <cp:coreProperties \
		 xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
		 xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
		 xmlns:dcterms=\"http://purl.org/dc/terms/\" \
		 xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" \
		 xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">",
    );
    if let Some(title) = title {
        xml.push_str("<dc:title>");
        xml.push_str(&xml::escape_text(title));
        xml.push_str("</dc:title>");
    }
    xml.push_str("<dc:creator>Feline</dc:creator><cp:lastModifiedBy>Feline</cp:lastModifiedBy>");
    xml.push_str("</cp:coreProperties>");
    xml
}

fn document_rels_xml(links: &[(String, String)]) -> String {
    if links.is_empty() {
        return DOCUMENT_RELS_XML.to_owned();
    }
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
		 <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    xml.push_str(STYLES_RELATIONSHIP);
    xml.push_str(SETTINGS_RELATIONSHIP);
    xml.push_str(NUMBERING_RELATIONSHIP);
    for (id, url) in links {
        xml.push_str(&format!(
            "<Relationship Id=\"{id}\" \
			 Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" \
			 Target=\"",
        ));
        xml.push_str(&xml::escape_attr(url));
        xml.push_str("\" TargetMode=\"External\"/>");
    }
    xml.push_str("</Relationships>");
    xml
}

fn append_paragraph(body: &mut String, line: &str) {
    if line.is_empty() {
        body.push_str("<w:p/>");
        return;
    }
    body.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
    body.push_str(&xml::escape_text(line));
    body.push_str("</w:t></w:r></w:p>");
}

const PAGE_NUMBER_PARAGRAPH: &str = concat!(
    "<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>",
    "<w:r><w:t xml:space=\"preserve\">Page </w:t></w:r>",
    "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>",
    "<w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r>",
    "<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>",
    "<w:r><w:t>1</w:t></w:r>",
    "<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>",
    "<w:r><w:t xml:space=\"preserve\"> of </w:t></w:r>",
    "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>",
    "<w:r><w:instrText xml:space=\"preserve\"> NUMPAGES </w:instrText></w:r>",
    "<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>",
    "<w:r><w:t>1</w:t></w:r>",
    "<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>",
    "</w:p>"
);

fn toc_field(depth: u32) -> String {
    format!(
        "<w:p><w:pPr><w:tabs><w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"9060\"/></w:tabs></w:pPr>\
         \
         <w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
         \
         <w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"1-{depth}\" \\h \\z \\u </w:instrText></w:r>\
         \
         <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>\
         \
         <w:r><w:t>Right-click and choose \"Update field\" to build the table of contents.</w:t></w:r>\
         \
         <w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>"
    )
}

fn header_footer_xml(tag: &str, lines: &[String], page_numbers: bool) -> String {
    let mut paragraphs = String::new();
    for line in lines.iter().filter(|line| !line.trim().is_empty()) {
        paragraphs.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
        paragraphs.push_str(&xml::escape_text(line));
        paragraphs.push_str("</w:t></w:r></w:p>");
    }
    if page_numbers {
        paragraphs.push_str(PAGE_NUMBER_PARAGRAPH);
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <w:{tag} xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:r=\"{NS_R}\">{paragraphs}</w:{tag}>"
    )
}

fn inline_picture(id: usize, rid: &str, cx: i64, cy: i64) -> String {
    format!(
        "<w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
         \
         <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>\
         \
         <wp:docPr id=\"{id}\" name=\"Picture {id}\"/>\
         \
         <wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
         \
         <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
         \
         <pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"Picture {id}\"/><pic:cNvPicPr/></pic:nvPicPr>\
         \
         <pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
         \
         <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
         \
         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>\
         \
         </a:graphicData></a:graphic></wp:inline></w:drawing>"
    )
}

fn ensure_document_namespaces(document: &mut String, namespaces: &[(&str, &str)]) {
    let Some(open) = document.find("<w:document") else {
        return;
    };
    let Some(close) = document[open..].find('>') else {
        return;
    };
    let tag = document[open..open + close].to_owned();
    let mut addition = String::new();
    for (prefix, uri) in namespaces {
        if !tag.contains(&format!("xmlns:{prefix}=")) {
            addition.push_str(&format!(" xmlns:{prefix}=\"{uri}\""));
        }
    }
    if !addition.is_empty() {
        let insertion = open + "<w:document".len();
        document.insert_str(insertion, &addition);
    }
}

struct Section {
    start: usize,
    open_end: usize,
    end: usize,
    self_closing: bool,
}

fn find_section(document: &str) -> Result<Section, String> {
    let start = document
        .rfind("<w:sectPr")
        .ok_or_else(|| "This document has no section properties to edit.".to_owned())?;
    let open_end = document[start..]
        .find('>')
        .map(|offset| start + offset + 1)
        .ok_or_else(|| "The section properties tag is unterminated.".to_owned())?;
    let self_closing = document[start..open_end].trim_end().ends_with("/>");
    let end = if self_closing {
        open_end
    } else {
        let close = document[open_end..]
            .find("</w:sectPr>")
            .map(|offset| open_end + offset)
            .ok_or_else(|| "The section properties tag is unterminated.".to_owned())?;
        close + "</w:sectPr>".len()
    };
    Ok(Section { start, open_end, end, self_closing })
}

fn insert_before_section(document: &mut String, xml: &str) -> Result<(), String> {
    let section = find_section(document)?;
    document.insert_str(section.start, xml);
    Ok(())
}

/// Insert before the named anchor, or before the final `sectPr` when unset.
fn insert_at(document: &mut String, xml: &str, before: Option<&Anchor>) -> Result<(), String> {
    match before {
        None => insert_before_section(document, xml),
        Some(Anchor::Marker(marker)) => {
            let marker = marker.trim();
            if marker.is_empty() {
                return insert_before_section(document, xml);
            }
            let index = document.find(marker).ok_or_else(|| {
                format!("The `before` marker was not found in word/document.xml: {marker}")
            })?;
            document.insert_str(index, xml);
            Ok(())
        }
        Some(Anchor::Block(position)) => {
            let blocks = body::blocks(document)?;
            let Some(block) = position.checked_sub(1).and_then(|index| blocks.get(index)) else {
                return Err(format!(
                    "`before` block {position} is out of range: {}. Call h:blocks() to list the body blocks.",
                    if blocks.is_empty() {
                        "the body is empty".to_owned()
                    } else {
                        format!("the body has {} blocks (1..={})", blocks.len(), blocks.len())
                    }
                ));
            };
            document.insert_str(block.start, xml);
            Ok(())
        }
    }
}

fn prepend_inside_section(document: &mut String, xml: &str) -> Result<(), String> {
    let section = find_section(document)?;
    if section.self_closing {
        let open_tag = document[section.start..section.open_end].trim_end().to_owned();
        let open_tag = open_tag
            .strip_suffix("/>")
            .ok_or_else(|| "The section properties tag is not self-closing.".to_owned())?
            .to_owned();
        let replacement = format!("{open_tag}>{xml}</w:sectPr>");
        document.replace_range(section.start..section.end, &replacement);
    } else {
        document.insert_str(section.open_end, xml);
    }
    Ok(())
}

fn set_section_reference(document: &mut String, kind: &str, id: &str) -> Result<(), String> {
    let element = format!("<w:{kind} w:type=\"default\" r:id=\"{id}\"/>");
    let section = find_section(document)?;
    let needle = format!("<w:{kind}");
    if let Some(offset) = document[section.start..section.end].find(&needle) {
        let position = section.start + offset;
        let open_end = document[position..]
            .find('>')
            .map(|offset| position + offset + 1)
            .ok_or_else(|| "The section reference tag is unterminated.".to_owned())?;
        if document[position..open_end].contains("w:type=\"default\"") {
            document.replace_range(position..open_end, &element);
            return Ok(());
        }
    }
    prepend_inside_section(document, &element)
}

fn insert_last(document: &str, marker: &str, addition: &str) -> Result<String, String> {
    let index =
        document.rfind(marker).ok_or_else(|| format!("The document has no `{marker}` section."))?;
    let mut updated = String::with_capacity(document.len() + addition.len());
    updated.push_str(&document[..index]);
    updated.push_str(addition);
    updated.push_str(&document[index..]);
    Ok(updated)
}

fn relationship_id(rels: &str, rel_type: &str) -> Option<String> {
    let mut cursor = 0;
    while let Some(offset) = rels[cursor..].find("<Relationship") {
        let start = cursor + offset;
        let end = rels[start..].find('>').map(|offset| start + offset + 1)?;
        let element = &rels[start..end];
        if element.contains(rel_type) {
            return attribute_value(element, "Id");
        }
        cursor = end;
    }
    None
}

fn attribute_value(element: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = element.find(&needle)? + needle.len();
    let end = element[start..].find('"')? + start;
    Some(element[start..end].to_owned())
}

fn unique_relationship_id(rels: &str, base: &str) -> String {
    let mut candidate = base.to_owned();
    let mut suffix = 1;
    while rels.contains(&format!("Id=\"{candidate}\"")) {
        suffix += 1;
        candidate = format!("{base}{suffix}");
    }
    candidate
}
