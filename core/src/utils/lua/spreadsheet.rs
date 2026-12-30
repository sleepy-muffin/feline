//! SpreadsheetML (`.xlsx`) building for the Lua extension.
//!
//! A new workbook starts as a valid package with one sheet, and `add_sheet`
//! appends a data sheet from a Lua array of rows. Cells keep their nature:
//! numbers become numeric cells, strings become inline strings, booleans
//! become boolean cells, tables become formulas and `nil` leaves the cell
//! empty. Sheets can carry column widths, per-column number formats, merged
//! ranges and a frozen header, and the first row is bold by default so a table
//! reads correctly without hand-written XML.
//!
//! The workbook keeps the same parts handle as every other container, so a
//! script can still read or rewrite `xl/workbook.xml` directly.

use std::collections::HashMap;

use super::container::{self, Container};
use super::extract::{self, Element, Node};
use super::xml;
use crate::utils::workspace::Workspace;

const STYLES_XML: &str = include_str!("res/xlsx_styles.xml");
const MAX_CELLS: usize = 20_000;
/// Custom number-format ids start here; 0..163 are Excel's built-ins.
const FIRST_CUSTOM_FORMAT: u32 = 164;

const CONTENT_TYPES_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    "<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
    "<Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
    "<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    "</Types>"
);

const ROOT_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>",
    "</Relationships>"
);

const WORKBOOK_RELS_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rIdSheet1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>",
    "<Relationship Id=\"rIdStyles\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
    "</Relationships>"
);

const WORKBOOK_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" ",
    "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
    "<sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rIdSheet1\"/></sheets>",
    "</workbook>"
);

const STYLES_RELATIONSHIP: &str = concat!(
    "<Relationship Id=\"rIdStyles\" ",
    "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" ",
    "Target=\"styles.xml\"/>"
);

/// One table cell, kept in the shape the spreadsheet needs.
pub(crate) enum Cell {
    Empty,
    Text(String),
    Number(String),
    Boolean(bool),
    Formula { expression: String, value: Option<String> },
}

/// How a sheet is laid out beyond its cells.
pub(crate) struct SheetOptions {
    pub(crate) header: bool,
    /// `(column index, width in characters)` — 1-based columns.
    pub(crate) widths: Vec<(usize, f64)>,
    /// `(column index, number format code)` applied to data rows.
    pub(crate) formats: Vec<(usize, String)>,
    /// Ranges such as `A1:D1` merged into one cell.
    pub(crate) merges: Vec<String>,
    /// Number of leading rows kept visible while scrolling.
    pub(crate) freeze_rows: usize,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            header: true,
            widths: Vec::new(),
            formats: Vec::new(),
            merges: Vec::new(),
            freeze_rows: 0,
        }
    }
}

pub(crate) fn create(
    workspace: &Workspace,
    raw: &str,
    rows: &[Vec<Cell>],
    options: &SheetOptions,
) -> Result<Container, String> {
    let (styles, column_styles) = formatted_styles(STYLES_XML, options)?;
    let sheet = worksheet_xml(rows, options, &column_styles)?;
    Container::from_entries(
        workspace,
        raw,
        vec![
            ("[Content_Types].xml".to_owned(), CONTENT_TYPES_XML.as_bytes().to_vec()),
            ("_rels/.rels".to_owned(), ROOT_RELS_XML.as_bytes().to_vec()),
            ("xl/workbook.xml".to_owned(), WORKBOOK_XML.as_bytes().to_vec()),
            ("xl/_rels/workbook.xml.rels".to_owned(), WORKBOOK_RELS_XML.as_bytes().to_vec()),
            ("xl/worksheets/sheet1.xml".to_owned(), sheet.into_bytes()),
            ("xl/styles.xml".to_owned(), styles.into_bytes()),
        ],
    )
}

/// Append a sheet, returning the sanitised name it was stored under.
pub(crate) fn add_sheet(
    package: &mut Container,
    name: &str,
    rows: &[Vec<Cell>],
    options: &SheetOptions,
) -> Result<String, String> {
    let workbook = package.read("xl/workbook.xml").map_err(|_| {
        "This archive is not a workbook; use xlsx.create or open an .xlsx file.".to_owned()
    })?;
    let workbook = String::from_utf8(workbook)
        .map_err(|err| format!("`xl/workbook.xml` is not valid UTF-8: {err}"))?;
    let index = next_sheet_index(package);

    let sheet_name = sheet_name(name, index);
    let (styles, column_styles) = formatted_styles(&stylesheet(package)?, options)?;
    let sheet = worksheet_xml(rows, options, &column_styles)?;

    package.write(&format!("xl/worksheets/sheet{index}.xml"), sheet.as_bytes())?;
    package.write("xl/styles.xml", styles.as_bytes())?;
    let rels = package
        .read("xl/_rels/workbook.xml.rels")
        .map_err(|err| format!("This archive is not a workbook: {err}"))?;
    let relationship = format!(
        "<Relationship Id=\"rIdSheet{index}\" \
         Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" \
         Target=\"worksheets/sheet{index}.xml\"/>"
    );
    package
        .write("xl/_rels/workbook.xml.rels", add_relationship(&rels, &relationship)?.as_bytes())?;
    let content_types = package
        .read("[Content_Types].xml")
        .map_err(|err| format!("This archive has no content types: {err}"))?;
    let override_element = format!(
        "<Override PartName=\"/xl/worksheets/sheet{index}.xml\" \
         ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
    );
    package.write(
        "[Content_Types].xml",
        add_override(&content_types, &override_element)?.as_bytes(),
    )?;

    let sheet_element = format!(
        "<sheet name=\"{}\" sheetId=\"{index}\" r:id=\"rIdSheet{index}\"/>",
        xml::escape_attr(&sheet_name)
    );
    let updated = xml::insert_before(&workbook, "</sheets>", &sheet_element)?;
    package.write("xl/workbook.xml", updated.as_bytes())?;
    Ok(sheet_name)
}

/// The workbook's styles part, created on demand for packages written elsewhere.
fn stylesheet(package: &mut Container) -> Result<String, String> {
    if let Ok(data) = package.read("xl/styles.xml") {
        return String::from_utf8(data)
            .map_err(|err| format!("`xl/styles.xml` is not valid UTF-8: {err}"));
    }
    package.write("xl/styles.xml", STYLES_XML.as_bytes())?;
    let rels = package
        .read("xl/_rels/workbook.xml.rels")
        .map_err(|err| format!("This archive is not a workbook: {err}"))?;
    let existing = String::from_utf8_lossy(&rels);
    if !existing.contains("rIdStyles") {
        package.write(
            "xl/_rels/workbook.xml.rels",
            add_relationship(&rels, STYLES_RELATIONSHIP)?.as_bytes(),
        )?;
    }
    let content_types = package
        .read("[Content_Types].xml")
        .map_err(|err| format!("This archive has no content types: {err}"))?;
    let existing = String::from_utf8_lossy(&content_types);
    if !existing.contains("/xl/styles.xml") {
        let override_element = "<Override PartName=\"/xl/styles.xml\" \
             ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>";
        package.write(
            "[Content_Types].xml",
            add_override(&content_types, override_element)?.as_bytes(),
        )?;
    }
    Ok(STYLES_XML.to_owned())
}

fn worksheet_xml(
    rows: &[Vec<Cell>],
    options: &SheetOptions,
    column_styles: &HashMap<usize, u32>,
) -> Result<String, String> {
    let mut cells = 0usize;
    for row in rows {
        cells += row.len();
    }
    if cells > MAX_CELLS {
        return Err(format!("A sheet may hold at most {MAX_CELLS} cells."));
    }
    for range in &options.merges {
        if !valid_range(range) {
            return Err(format!(
                "\"{range}\" is not a cell range; use a reference such as \"A1:D1\"."
            ));
        }
    }

    let mut sheet = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
    );
    if options.freeze_rows > 0 {
        let frozen = options.freeze_rows;
        sheet.push_str(&format!(
            "<sheetViews><sheetView workbookViewId=\"0\">\
             <pane ySplit=\"{frozen}\" topLeftCell=\"A{}\" activePane=\"bottomLeft\" state=\"frozen\"/>\
             <selection pane=\"bottomLeft\" activeCell=\"A{}\" sqref=\"A{}\"/>\
             </sheetView></sheetViews>",
            frozen + 1,
            frozen + 1,
            frozen + 1
        ));
    } else {
        sheet.push_str("<sheetViews><sheetView workbookViewId=\"0\"/></sheetViews>");
    }
    sheet.push_str("<sheetFormatPr defaultRowHeight=\"15\"/>");
    if !options.widths.is_empty() {
        let mut widths = options.widths.clone();
        widths.sort_by_key(|(column, _)| *column);
        sheet.push_str("<cols>");
        for (column, width) in widths {
            let width = width.max(0.0);
            sheet.push_str(&format!(
                "<col min=\"{column}\" max=\"{column}\" width=\"{width}\" customWidth=\"1\"/>"
            ));
        }
        sheet.push_str("</cols>");
    }
    sheet.push_str("<sheetData>");
    for (row_index, row) in rows.iter().enumerate() {
        let row_number = row_index + 1;
        sheet.push_str(&format!("<row r=\"{row_number}\">"));
        for (cell_index, cell) in row.iter().enumerate() {
            let column = cell_index + 1;
            let reference = format!(
                "{}{row_number}",
                column_name(column).ok_or_else(|| {
                    format!("A sheet may hold at most {} columns.", column_limit())
                })?
            );
            let style = if options.header && row_index == 0 {
                Some(1)
            } else {
                column_styles.get(&column).copied()
            };
            let style = style.map(|id| format!(" s=\"{id}\"")).unwrap_or_default();
            match cell {
                Cell::Empty => {
                    if !style.is_empty() {
                        sheet.push_str(&format!("<c r=\"{reference}\"{style}/>"));
                    }
                }
                Cell::Text(text) => {
                    sheet.push_str(&format!("<c r=\"{reference}\"{style} t=\"inlineStr\"><is><t>"));
                    sheet.push_str(&xml::escape_text(text));
                    sheet.push_str("</t></is></c>");
                }
                Cell::Number(number) => {
                    sheet.push_str(&format!("<c r=\"{reference}\"{style}><v>"));
                    sheet.push_str(&xml::escape_text(number));
                    sheet.push_str("</v></c>");
                }
                Cell::Boolean(boolean) => {
                    sheet.push_str(&format!(
                        "<c r=\"{reference}\"{style} t=\"b\"><v>{}</v></c>",
                        if *boolean { 1 } else { 0 }
                    ));
                }
                Cell::Formula { expression, value } => {
                    sheet.push_str(&format!("<c r=\"{reference}\"{style}><f>"));
                    sheet.push_str(&xml::escape_text(expression));
                    sheet.push_str("</f>");
                    if let Some(value) = value {
                        sheet.push_str("<v>");
                        sheet.push_str(&xml::escape_text(value));
                        sheet.push_str("</v>");
                    }
                    sheet.push_str("</c>");
                }
            }
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData>");
    if !options.merges.is_empty() {
        sheet.push_str(&format!("<mergeCells count=\"{}\">", options.merges.len()));
        for range in &options.merges {
            sheet.push_str(&format!("<mergeCell ref=\"{}\"/>", xml::escape_attr(range)));
        }
        sheet.push_str("</mergeCells>");
    }
    sheet.push_str("</worksheet>");
    Ok(sheet)
}

/// Register the requested number formats in the styles part and return the
/// number-format style id for each column that asked for one.
fn formatted_styles(
    styles: &str,
    options: &SheetOptions,
) -> Result<(String, HashMap<usize, u32>), String> {
    if options.formats.is_empty() {
        return Ok((styles.to_owned(), HashMap::new()));
    }
    let mut codes: Vec<String> = Vec::new();
    for (_, code) in &options.formats {
        if !codes.iter().any(|existing| existing == code) {
            codes.push(code.clone());
        }
    }
    let (styles, ids) = register_formats(styles, &codes)?;
    let mut column_styles = HashMap::new();
    for (column, code) in &options.formats {
        let position = codes
            .iter()
            .position(|existing| existing == code)
            .ok_or_else(|| "A number format vanished while registering it.".to_owned())?;
        column_styles.insert(*column, ids[position]);
    }
    Ok((styles, column_styles))
}

/// Append the custom number formats and their cell styles to a styles part.
fn register_formats(styles: &str, codes: &[String]) -> Result<(String, Vec<u32>), String> {
    let mut entries = existing_number_formats(styles);
    let mut next_id = entries
        .iter()
        .map(|(id, _)| *id)
        .max()
        .unwrap_or(FIRST_CUSTOM_FORMAT - 1)
        .max(FIRST_CUSTOM_FORMAT - 1)
        + 1;
    let mut ids = Vec::new();
    for code in codes {
        let escaped = xml::escape_attr(code);
        if let Some((id, _)) = entries.iter().find(|(_, existing)| *existing == escaped) {
            ids.push(*id);
            continue;
        }
        ids.push(next_id);
        entries.push((next_id, escaped));
        next_id += 1;
    }

    let styles = replace_number_formats(styles, &entries)?;
    let (styles, style_ids) = append_cell_styles(&styles, &ids)?;
    Ok((styles, style_ids))
}

fn existing_number_formats(styles: &str) -> Vec<(u32, String)> {
    let mut entries = Vec::new();
    let Some((start, after_open)) = element_tag(styles, "numFmts") else {
        return entries;
    };
    if styles[start..after_open].ends_with("/>") {
        return entries;
    }
    let Some((_, end)) = element_block(styles, "numFmts") else {
        return entries;
    };
    let body = &styles[after_open..end];
    let mut rest = body;
    while let Some(start) = rest.find("<numFmt ") {
        let Some(end) = rest[start..].find("/>") else { break };
        let tag = &rest[start..start + end];
        if let (Some(id), Some(code)) = (attribute(tag, "numFmtId"), attribute(tag, "formatCode")) {
            if let Ok(id) = id.parse::<u32>() {
                entries.push((id, code));
            }
        }
        rest = &rest[start + end + 2..];
    }
    entries
}

fn replace_number_formats(styles: &str, entries: &[(u32, String)]) -> Result<String, String> {
    if entries.is_empty() {
        return Ok(styles.to_owned());
    }
    let mut block = format!("<numFmts count=\"{}\">", entries.len());
    for (id, code) in entries {
        block.push_str(&format!("<numFmt numFmtId=\"{id}\" formatCode=\"{code}\"/>"));
    }
    block.push_str("</numFmts>");
    match element_block(styles, "numFmts") {
        Some((start, end)) => {
            let mut updated = String::with_capacity(styles.len() + block.len());
            updated.push_str(&styles[..start]);
            updated.push_str(&block);
            updated.push_str(&styles[end..]);
            Ok(updated)
        }
        None => {
            let (start, _) = element_tag(styles, "fonts")
                .ok_or_else(|| "The styles part has no `fonts` section.".to_owned())?;
            let mut updated = String::with_capacity(styles.len() + block.len());
            updated.push_str(&styles[..start]);
            updated.push_str(&block);
            updated.push_str(&styles[start..]);
            Ok(updated)
        }
    }
}

/// Add a cell style (`xf`) for each number-format id and return its style index.
fn append_cell_styles(styles: &str, num_fmt_ids: &[u32]) -> Result<(String, Vec<u32>), String> {
    let Some((start, open_end)) = element_tag(styles, "cellXfs") else {
        return Err("The styles part has no `cellXfs` section.".to_owned());
    };
    if styles[start..open_end].ends_with("/>") {
        return Err("The styles part's `cellXfs` section is empty and self-closing.".to_owned());
    }
    let Some((_, end)) = element_block(styles, "cellXfs") else {
        return Err("The styles part has no `cellXfs` section.".to_owned());
    };
    let body = &styles[open_end..end - "</cellXfs>".len()];
    let existing = existing_cell_styles(body);
    let mut total = existing.len() as u32;
    let mut style_ids = Vec::new();
    let mut appended = String::new();
    for num_fmt_id in num_fmt_ids {
        if let Some((_, index)) = existing.iter().find(|(id, _)| *id == *num_fmt_id) {
            style_ids.push(*index);
            continue;
        }
        let index = total;
        total += 1;
        style_ids.push(index);
        appended.push_str(&format!(
            "<xf numFmtId=\"{num_fmt_id}\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" \
             applyNumberFormat=\"1\"/>"
        ));
    }
    let block = format!("<cellXfs count=\"{total}\">{body}{appended}</cellXfs>");
    let mut updated = String::with_capacity(styles.len() + block.len());
    updated.push_str(&styles[..start]);
    updated.push_str(&block);
    updated.push_str(&styles[end..]);
    Ok((updated, style_ids))
}

fn existing_cell_styles(body: &str) -> Vec<(u32, u32)> {
    let mut entries = Vec::new();
    let mut rest = body;
    let mut index = 0u32;
    while let Some(start) = rest.find("<xf ") {
        let Some(close) = rest[start..].find('>') else { break };
        let tag = &rest[start..start + close];
        let id = attribute(tag, "numFmtId").and_then(|id| id.parse::<u32>().ok()).unwrap_or(0);
        entries.push((id, index));
        index += 1;
        rest = &rest[start + close + 1..];
    }
    entries
}

/// The opening tag of `name` as `(start, index after the tag's `>`)`.
fn element_tag(document: &str, name: &str) -> Option<(usize, usize)> {
    let marker = format!("<{name}");
    let start = document.find(&marker)?;
    let after = document[start..].find('>')? + start + 1;
    Some((start, after))
}

/// `(start, end)` of the whole `name` element, self-closing included.
fn element_block(document: &str, name: &str) -> Option<(usize, usize)> {
    let (start, after_open) = element_tag(document, name)?;
    if document[start..after_open].ends_with("/>") {
        return Some((start, after_open));
    }
    let close = format!("</{name}>");
    let end = document[after_open..].find(&close)? + after_open + close.len();
    Some((start, end))
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let marker = format!("{name}=\"");
    let start = tag.find(&marker)? + marker.len();
    let end = tag[start..].find('"')? + start;
    Some(tag[start..end].to_owned())
}

/// A simple `A1`, `A1:D9` range check.
fn valid_range(range: &str) -> bool {
    let mut parts = range.split(':');
    let Some(first) = parts.next() else { return false };
    let second = parts.next();
    if parts.next().is_some() {
        return false;
    }
    valid_reference(first) && second.map(valid_reference).unwrap_or(true)
}

fn valid_reference(reference: &str) -> bool {
    let letters = reference.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&letters) {
        return false;
    }
    let digits = &reference[letters..];
    !digits.is_empty() && digits.len() <= 5 && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// Excel column references: A..Z, AA..AZ, BA..BZ, ...
fn column_name(index: usize) -> Option<String> {
    if index == 0 {
        return None;
    }
    let mut index = index;
    let mut name = String::new();
    while index > 0 {
        let remainder = (index - 1) % 26;
        name.insert(0, (b'A' + remainder as u8) as char);
        index = (index - 1) / 26;
    }
    if name.len() > 3 { None } else { Some(name) }
}

fn column_limit() -> usize {
    26 * 26 * 26
}

fn sheet_name(raw: &str, fallback: u32) -> String {
    let cleaned: String =
        raw.chars().filter(|ch| !matches!(ch, ':' | '\\' | '/' | '?' | '*' | '[' | ']')).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return format!("Sheet{fallback}");
    }
    cleaned.chars().take(31).collect()
}

fn next_sheet_index(package: &Container) -> u32 {
    package
        .parts()
        .iter()
        .filter_map(|name| {
            name.strip_prefix("xl/worksheets/sheet")?.strip_suffix(".xml")?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

fn add_relationship(existing: &[u8], relationship: &str) -> Result<String, String> {
    let existing = String::from_utf8(existing.to_vec())
        .map_err(|err| format!("Relationship part is not valid UTF-8: {err}"))?;
    xml::insert_before(&existing, "</Relationships>", relationship)
}

fn add_override(existing: &[u8], override_element: &str) -> Result<String, String> {
    let existing = String::from_utf8(existing.to_vec())
        .map_err(|err| format!("`[Content_Types].xml` is not valid UTF-8: {err}"))?;
    xml::insert_before(&existing, "</Types>", override_element)
}

/// The workbook's sheets as `(name, part)`, in the order the workbook lists them.
pub(crate) fn sheet_parts(package: &Container) -> Result<Vec<(String, String)>, String> {
    let data = package
        .read("xl/workbook.xml")
        .map_err(|_| "This archive is not a workbook: it has no `xl/workbook.xml`.".to_owned())?;
    let workbook = String::from_utf8(data)
        .map_err(|err| format!("`xl/workbook.xml` is not valid UTF-8: {err}"))?;
    let root = extract::parse_xml(&workbook)?;
    let relationships = container::read_relationships(package, "xl/workbook.xml");
    let mut sheets = Vec::new();
    if let Some(list) = root.child("sheets") {
        for child in &list.children {
            let Node::Element(sheet) = child else { continue };
            if sheet.name != "sheet" {
                continue;
            }
            let Some(name) = sheet.attr("name") else { continue };
            // Attributes are stored by local name, so `id` and `r:id` collide; pick
            // whichever value is actually a relationship target instead of a key.
            let target = sheet.attrs.iter().find_map(|(_, value)| relationships.get(value));
            let part = target
                .map(|target| container::resolve_target("xl/workbook.xml", target))
                .filter(|part| !part.is_empty());
            if let Some(part) = part {
                sheets.push((name.to_owned(), part));
            }
        }
    }
    if !sheets.is_empty() {
        return Ok(sheets);
    }
    // A workbook whose relationships are missing or unreadable still has its
    // worksheet parts; name them by their position so a script can inspect them.
    let mut parts: Vec<(u32, String)> = package
        .parts()
        .into_iter()
        .filter_map(|name| {
            let index = name
                .strip_prefix("xl/worksheets/sheet")?
                .strip_suffix(".xml")?
                .parse::<u32>()
                .ok()?;
            Some((index, name))
        })
        .collect();
    parts.sort_by_key(|(index, _)| *index);
    if parts.is_empty() {
        return Err("This workbook has no worksheet parts.".to_owned());
    }
    Ok(parts.into_iter().map(|(index, name)| (format!("Sheet{index}"), name)).collect())
}

/// The cells of one sheet as a dense array of rows.
pub(crate) fn read_rows(
    package: &Container,
    sheet: Option<&str>,
) -> Result<Vec<Vec<Cell>>, String> {
    let (_, part) = select_sheet(package, sheet)?;
    let data = package.read(&part).map_err(|err| format!("Could not read `{part}`: {err}"))?;
    let source =
        String::from_utf8(data).map_err(|err| format!("`{part}` is not valid UTF-8: {err}"))?;
    let root = extract::parse_xml(&source)?;
    let shared = shared_strings(package);
    let data =
        root.child("sheetData").ok_or_else(|| format!("`{part}` has no `sheetData` element."))?;
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut next_row = 1usize;
    for child in &data.children {
        let Node::Element(row) = child else { continue };
        if row.name != "row" {
            continue;
        }
        let row_number = row
            .attr("r")
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(next_row);
        next_row = row_number + 1;
        if row_number > MAX_CELLS {
            return Err(format!("`{part}` has a row beyond the {MAX_CELLS}-cell limit."));
        }
        if rows.len() < row_number {
            rows.resize_with(row_number, Vec::new);
        }
        let mut next_column = 1usize;
        for cell in &row.children {
            let Node::Element(cell) = cell else { continue };
            if cell.name != "c" {
                continue;
            }
            let column = cell.attr("r").and_then(reference_column).unwrap_or(next_column);
            next_column = column + 1;
            if column > MAX_CELLS || row_number.saturating_mul(column) > MAX_CELLS {
                return Err(format!("`{part}` holds more than {MAX_CELLS} cells."));
            }
            let value = read_cell(cell, &shared)?;
            let row = &mut rows[row_number - 1];
            if row.len() < column {
                row.resize_with(column, || Cell::Empty);
            }
            row[column - 1] = value;
        }
    }
    for row in &mut rows {
        while matches!(row.last(), Some(Cell::Empty)) {
            row.pop();
        }
    }
    Ok(rows)
}

/// One sheet rendered as CSV; formula cells use their cached value when there is
/// one and the formula itself (`=SUM(A1:A3)`) otherwise.
pub(crate) fn to_csv(package: &Container, sheet: Option<&str>) -> Result<String, String> {
    let rows = read_rows(package, sheet)?;
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for (cell, value) in row.iter().enumerate() {
            if cell > 0 {
                out.push(',');
            }
            out.push_str(&csv_field(value));
        }
    }
    Ok(out)
}

/// The sheet names of a workbook, in order.
pub(crate) fn sheet_names(package: &Container) -> Result<Vec<String>, String> {
    Ok(sheet_parts(package)?.into_iter().map(|(name, _)| name).collect())
}

fn select_sheet(package: &Container, sheet: Option<&str>) -> Result<(String, String), String> {
    let sheets = sheet_parts(package)?;
    match sheet {
        None => sheets.into_iter().next().ok_or_else(|| "This workbook has no sheets.".to_owned()),
        Some(name) => {
            let names = sheets.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>().join(", ");
            sheets
                .into_iter()
                .find(|(candidate, _)| candidate == name || candidate.eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    format!("The workbook has no sheet named `{name}`; it has: {names}.")
                })
        }
    }
}

fn shared_strings(package: &Container) -> Vec<String> {
    let Ok(data) = package.read("xl/sharedStrings.xml") else { return Vec::new() };
    let Ok(source) = String::from_utf8(data) else { return Vec::new() };
    let Ok(root) = extract::parse_xml(&source) else { return Vec::new() };
    root.children
        .iter()
        .filter_map(|node| match node {
            Node::Element(element) if element.name == "si" => Some(shared_string(element)),
            _ => None,
        })
        .collect()
}

fn shared_string(item: &Element) -> String {
    let mut text = String::new();
    collect_shared_text(item, &mut text);
    text
}

fn collect_shared_text(element: &Element, out: &mut String) {
    for child in &element.children {
        match child {
            Node::Text(value) => out.push_str(value),
            // Phonetic guides are a reading aid, not part of the string.
            Node::Element(element) if element.name != "rPh" => {
                collect_shared_text(element, out);
            }
            Node::Element(_) => {}
        }
    }
}

fn read_cell(cell: &Element, shared: &[String]) -> Result<Cell, String> {
    let kind = cell.attr("t").unwrap_or("n");
    let value = cell.child("v").map(Element::text).unwrap_or_default();
    let inline = cell.child("is").map(Element::text).unwrap_or_default();
    let formula = cell.child("f").map(Element::text);
    Ok(match kind {
        "s" => {
            let index = value.trim().parse::<usize>().map_err(|_| {
                "A shared-string cell has a value that is not a string index.".to_owned()
            })?;
            let text = shared.get(index).ok_or_else(|| {
                format!("The workbook refers to shared string {index}, which is missing.")
            })?;
            Cell::Text(text.clone())
        }
        "inlineStr" => {
            if inline.is_empty() {
                Cell::Empty
            } else {
                Cell::Text(inline)
            }
        }
        "b" => Cell::Boolean(matches!(value.trim(), "1" | "true" | "TRUE")),
        "str" | "e" => {
            if value.is_empty() {
                Cell::Empty
            } else {
                Cell::Text(value)
            }
        }
        _ => {
            if let Some(expression) = formula.filter(|expression| !expression.is_empty()) {
                Cell::Formula { expression, value: Some(value).filter(|value| !value.is_empty()) }
            } else if value.is_empty() {
                Cell::Empty
            } else {
                Cell::Number(value)
            }
        }
    })
}

/// The 1-based column a reference such as `B7` names.
fn reference_column(reference: &str) -> Option<usize> {
    let letters = reference.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&letters) {
        return None;
    }
    let mut column = 0usize;
    for byte in reference.bytes().take(letters) {
        let digit = byte.to_ascii_uppercase().checked_sub(b'A')? as usize;
        column = column * 26 + digit + 1;
    }
    Some(column)
}

fn csv_field(cell: &Cell) -> String {
    let raw = match cell {
        Cell::Empty => return String::new(),
        Cell::Text(text) => text.clone(),
        Cell::Number(number) => number.clone(),
        Cell::Boolean(boolean) => if *boolean { "TRUE" } else { "FALSE" }.to_owned(),
        Cell::Formula { expression, value } => match value {
            Some(value) => value.clone(),
            None => format!("={expression}"),
        },
    };
    if raw.chars().any(|ch| matches!(ch, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw
    }
}
