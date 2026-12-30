//! WordprocessingML to Markdown extraction for `docx.open(...):to_markdown()`.
//!
//! The document body is parsed into a small XML tree, then rendered as
//! CommonMark: heading outline levels (or `HeadingN` paragraph styles), bold,
//! italic, strikethrough, inline code and fenced code blocks, list and task
//! markers, block quotes, horizontal rules, GFM tables and external hyperlinks
//! resolved through `word/_rels/document.xml.rels`.

use std::collections::HashMap;

use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

pub(crate) fn document_to_markdown(
    document_xml: &str,
    rels_xml: &str,
    numbering_xml: &str,
) -> Result<String, String> {
    let document = parse_xml(document_xml)?;
    let relationships = parse_relationships(rels_xml);
    let numbering = parse_numbering(numbering_xml);
    let mut counters = ListCounters::default();
    let body = if document.name == "body" {
        &document
    } else {
        document.child("body").ok_or_else(|| "`word/document.xml` has no `w:body`.".to_owned())?
    };
    let mut blocks = Vec::new();
    collect_blocks(body, &relationships, &numbering, &mut counters, &mut blocks);
    Ok(render_blocks(&blocks))
}

#[derive(Debug)]
pub(crate) struct Element {
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) children: Vec<Node>,
}

#[derive(Debug)]
pub(crate) enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    pub(crate) fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find_map(|node| match node {
            Node::Element(element) if element.name == name => Some(element),
            _ => None,
        })
    }

    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for child in &self.children {
            match child {
                Node::Text(value) => text.push_str(value),
                Node::Element(element) => text.push_str(&element.text()),
            }
        }
        text
    }
}

pub(crate) fn parse_xml(source: &str) -> Result<Element, String> {
    let mut reader = Reader::from_str(source);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => stack.push(element_from_start(&start)?),
            Ok(Event::Empty(start)) => {
                let element = element_from_start(&start)?;
                attach(&mut stack, &mut root, Node::Element(element));
            }
            Ok(Event::End(_)) => {
                if let Some(element) = stack.pop() {
                    attach(&mut stack, &mut root, Node::Element(element));
                }
            }
            Ok(Event::Text(text)) => {
                let decoded =
                    text.decode().map_err(|err| format!("Could not decode XML text: {err}"))?;
                attach_text(&mut stack, &decoded);
            }
            Ok(Event::CData(data)) => {
                let decoded =
                    data.decode().map_err(|err| format!("Could not decode XML data: {err}"))?;
                attach_text(&mut stack, &decoded);
            }
            Ok(Event::GeneralRef(reference)) => {
                let resolved = resolve_reference(&reference)?;
                attach_text(&mut stack, &resolved);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => return Err(format!("Could not parse XML: {err}")),
        }
    }
    root.ok_or_else(|| "Could not parse XML: no root element.".to_owned())
}

fn element_from_start(start: &BytesStart<'_>) -> Result<Element, String> {
    let name = local_name(start.name().as_ref());
    let mut attrs = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|err| format!("Could not parse XML attribute: {err}"))?;
        let key = local_name(attribute.key.as_ref());
        let value = attribute
            .normalized_value(XmlVersion::Explicit1_0)
            .map_err(|err| format!("Could not decode XML attribute: {err}"))?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(Element { name, attrs, children: Vec::new() })
}

fn resolve_reference(reference: &BytesRef<'_>) -> Result<String, String> {
    if let Some(ch) = reference
        .resolve_char_ref()
        .map_err(|err| format!("Could not resolve XML reference: {err}"))?
    {
        return Ok(ch.to_string());
    }
    let name =
        reference.decode().map_err(|err| format!("Could not decode XML reference: {err}"))?;
    Ok(match name.as_ref() {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "apos" => "'".to_owned(),
        "quot" => "\"".to_owned(),
        other => format!("&{other};"),
    })
}

fn local_name(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let local = text.rsplit(':').next().unwrap_or(&text);
    local.to_owned()
}

fn attach(stack: &mut Vec<Element>, root: &mut Option<Element>, node: Node) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if let Node::Element(element) = node {
        *root = Some(element);
    }
}

fn attach_text(stack: &mut [Element], text: &str) {
    if let Some(parent) = stack.last_mut() {
        if let Some(Node::Text(existing)) = parent.children.last_mut() {
            existing.push_str(text);
        } else {
            parent.children.push(Node::Text(text.to_owned()));
        }
    }
}

fn parse_relationships(source: &str) -> HashMap<String, String> {
    let mut relationships = HashMap::new();
    if source.trim().is_empty() {
        return relationships;
    }
    if let Ok(root) = parse_xml(source) {
        collect_relationships(&root, &mut relationships);
    }
    relationships
}

fn collect_relationships(element: &Element, relationships: &mut HashMap<String, String>) {
    if element.name == "Relationship" {
        if let (Some(id), Some(target)) = (element.attr("Id"), element.attr("Target")) {
            if !target.is_empty() {
                relationships.insert(id.to_owned(), target.to_owned());
            }
        }
    }
    for child in &element.children {
        if let Node::Element(element) = child {
            collect_relationships(element, relationships);
        }
    }
}

enum Block {
    Paragraph(String),
    Heading { level: u8, text: String },
    Quote(String),
    List { depth: usize, prefix: String, text: String },
    Code { language: Option<String>, lines: Vec<String> },
    Table(Vec<Vec<String>>),
    Rule,
}

fn collect_blocks(
    container: &Element,
    relationships: &HashMap<String, String>,
    numbering: &Numbering,
    counters: &mut ListCounters,
    blocks: &mut Vec<Block>,
) {
    for child in &container.children {
        let Node::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "p" => extract_paragraph(element, relationships, numbering, counters, blocks),
            "tbl" => extract_table(element, relationships, blocks),
            "sdt" => {
                if let Some(content) = element.child("sdtContent") {
                    collect_blocks(content, relationships, numbering, counters, blocks);
                }
            }
            "customXml" | "ins" => {
                collect_blocks(element, relationships, numbering, counters, blocks)
            }
            _ => {}
        }
    }
}

/// The style id `from_markdown` puts on the first paragraph of each fence; the
/// language follows a `-` as hex, so any info string survives inside the id.
const FENCE_STYLE: &str = "FelineCode";

#[derive(Clone)]
struct ParagraphStyle {
    heading: u8,
    quote: bool,
    rule: bool,
    code: bool,
    /// True on the first paragraph of a fence written by `from_markdown`.
    fence_start: bool,
    /// The language carried by that marker, when the fence had an info string.
    fence_language: Option<String>,
    list: Option<usize>,
    /// The `w:numId` of a numbered list paragraph (Word owns the marker).
    list_numbering: Option<String>,
}

impl ParagraphStyle {
    fn from(paragraph: &Element) -> Self {
        let mut style = Self {
            heading: 0,
            quote: false,
            rule: false,
            code: false,
            fence_start: false,
            fence_language: None,
            list: None,
            list_numbering: None,
        };
        let Some(properties) = paragraph.child("pPr") else {
            return style;
        };
        if let Some(outline) = properties
            .child("outlineLvl")
            .and_then(|element| element.attr("val"))
            .and_then(|value| value.parse::<u8>().ok())
        {
            if outline < 6 {
                style.heading = outline + 1;
            }
        }
        if let Some(name) = properties.child("pStyle").and_then(|element| element.attr("val")) {
            if style.heading == 0 {
                style.heading = heading_from_style(name);
            }
            let lower = name.to_ascii_lowercase();
            if lower.contains("code") || lower.contains("verbatim") || lower.contains("source") {
                style.code = true;
            }
            if let Some(encoded) = name.strip_prefix(FENCE_STYLE) {
                style.fence_start = true;
                style.fence_language = encoded.strip_prefix('-').and_then(decode_fence_language);
            }
        }
        if let Some(border) = properties.child("pBdr") {
            if border.child("left").is_some() {
                style.quote = true;
            }
            if border.child("bottom").is_some() {
                style.rule = true;
            }
        }
        if let Some(fill) = properties.child("shd").and_then(|element| element.attr("fill")) {
            if fill.eq_ignore_ascii_case("F2F2F2") {
                style.code = true;
            }
        }
        style.list = list_depth(properties);
        style.list_numbering = properties
            .child("numPr")
            .and_then(|properties| properties.child("numId"))
            .and_then(|element| element.attr("val"))
            .filter(|value| *value != "0")
            .map(str::to_owned);
        style
    }
}

fn heading_from_style(name: &str) -> u8 {
    let normalized: String =
        name.chars().filter(|ch| ch.is_ascii_alphanumeric()).flat_map(char::to_lowercase).collect();
    if let Some(number) = normalized.strip_prefix("heading") {
        if let Ok(level) = number.parse::<u8>() {
            if (1..=6).contains(&level) {
                return level;
            }
        }
    }
    if normalized == "title" {
        return 1;
    }
    0
}

fn list_depth(properties: &Element) -> Option<usize> {
    if let Some(numbering) = properties.child("numPr") {
        let level = numbering
            .child("ilvl")
            .and_then(|element| element.attr("val"))
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        return Some(level);
    }
    let indent = properties.child("ind")?;
    if indent.attr("hanging").is_none() {
        return None;
    }
    let left = indent.attr("left").and_then(|value| value.parse::<i32>().ok()).unwrap_or(720);
    let depth = if left > 720 { ((left - 720) / 360) as usize } else { 0 };
    Some(depth)
}

fn extract_paragraph(
    paragraph: &Element,
    relationships: &HashMap<String, String>,
    numbering: &Numbering,
    counters: &mut ListCounters,
    blocks: &mut Vec<Block>,
) {
    let style = ParagraphStyle::from(paragraph);
    if style.code {
        let fence = style.fence_start.then(|| style.fence_language.clone());
        push_code_line(blocks, plain_text(paragraph), fence);
        return;
    }
    let plain = plain_text(paragraph);
    if style.rule && plain.trim().is_empty() {
        blocks.push(Block::Rule);
        return;
    }
    if style.heading > 0 {
        let mut text = String::new();
        render_inline_children(
            paragraph,
            relationships,
            InlineContext { in_table: false, suppress_bold: true },
            &mut text,
        );
        let text = text.trim().to_owned();
        if !text.is_empty() {
            blocks.push(Block::Heading { level: style.heading, text });
        }
        return;
    }
    let mut inline = String::new();
    render_inline_children(
        paragraph,
        relationships,
        InlineContext { in_table: false, suppress_bold: false },
        &mut inline,
    );
    if let Some(depth) = style.list {
        let trimmed = inline.trim();
        let marker = marker_prefix(trimmed);
        let body = marker.as_ref().map(|(_, rest)| *rest).unwrap_or(trimmed);
        let numbered = style.list_numbering.as_deref().and_then(|id| numbering.kind(id));
        let prefix = match (numbered, &marker) {
            (Some(_), Some((prefix, _))) if is_task_prefix(prefix) => prefix.clone(),
            (Some(true), _) => {
                let id = style.list_numbering.as_deref().unwrap_or_default();
                format!("{}.", counters.advance(id, depth))
            }
            (Some(false), _) => "-".to_owned(),
            (None, Some((prefix, _))) => prefix.clone(),
            (None, None) => "-".to_owned(),
        };
        let text = escape_block_start(body.trim_end());
        blocks.push(Block::List { depth, prefix, text });
        return;
    }
    let trimmed = inline.trim();
    if trimmed.is_empty() {
        return;
    }
    if style.quote {
        blocks.push(Block::Quote(escape_block_start(trimmed)));
    } else {
        blocks.push(Block::Paragraph(escape_block_start(trimmed)));
    }
}

/// A literal marker written by tools that do not use Word numbering: a bullet,
/// a task-list glyph or an ordered number. Returns the Markdown prefix and the
/// remaining text.
fn marker_prefix(text: &str) -> Option<(String, &str)> {
    if let Some(rest) = text.strip_prefix("• ") {
        return Some(("-".to_owned(), rest));
    }
    if let Some(rest) = text.strip_prefix("☐ ") {
        return Some(("- [ ]".to_owned(), rest));
    }
    if let Some(rest) = text.strip_prefix("☒ ") {
        return Some(("- [x]".to_owned(), rest));
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        let tail = &text[digits..];
        if let Some(rest) = tail.strip_prefix(". ") {
            return Some((format!("{}.", &text[..digits]), rest));
        }
        if let Some(rest) = tail.strip_prefix(") ") {
            return Some((format!("{}.", &text[..digits]), rest));
        }
    }
    None
}

fn is_task_prefix(prefix: &str) -> bool {
    prefix == "- [ ]" || prefix == "- [x]"
}

/// Decode the hex language stored in a [`FENCE_STYLE`] id.
fn decode_fence_language(encoded: &str) -> Option<String> {
    if encoded.is_empty() || encoded.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    let mut digits = encoded.chars();
    while let (Some(high), Some(low)) = (digits.next(), digits.next()) {
        let high = high.to_digit(16)?;
        let low = low.to_digit(16)?;
        bytes.push((high * 16 + low) as u8);
    }
    String::from_utf8(bytes).ok()
}

fn push_code_line(blocks: &mut Vec<Block>, line: String, fence: Option<Option<String>>) {
    // `Some` is the marked first paragraph of a new fence; `None` continues the
    // open one, or starts a bare block when the document was built in Word.
    if fence.is_none() {
        if let Some(Block::Code { lines, .. }) = blocks.last_mut() {
            lines.push(line);
            return;
        }
    }
    blocks.push(Block::Code { language: fence.flatten(), lines: vec![line] });
}

fn plain_text(element: &Element) -> String {
    let mut text = String::new();
    collect_plain(element, &mut text);
    text
}

fn collect_plain(element: &Element, text: &mut String) {
    for child in &element.children {
        match child {
            Node::Text(value) => text.push_str(value),
            Node::Element(element) => match element.name.as_str() {
                "pPr" | "rPr" | "del" | "moveFrom" | "instrText" | "delText" => {}
                "t" => text.push_str(&element.text()),
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                "noBreakHyphen" => text.push('-'),
                _ => collect_plain(element, text),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct InlineContext {
    in_table: bool,
    suppress_bold: bool,
}

fn render_inline_children(
    container: &Element,
    relationships: &HashMap<String, String>,
    context: InlineContext,
    out: &mut String,
) {
    for child in &container.children {
        let Node::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "r" => render_run(element, context, out),
            "hyperlink" => render_hyperlink(element, relationships, context, out),
            "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" | "customXml" => {
                render_inline_children(element, relationships, context, out);
            }
            _ => {}
        }
    }
}

fn render_hyperlink(
    element: &Element,
    relationships: &HashMap<String, String>,
    context: InlineContext,
    out: &mut String,
) {
    let mut inner = String::new();
    render_inline_children(element, relationships, context, &mut inner);
    if inner.is_empty() {
        return;
    }
    let target = element.attr("id").and_then(|id| relationships.get(id)).map(String::as_str);
    match target {
        Some(url) if !url.is_empty() => {
            out.push('[');
            out.push_str(&inner);
            out.push_str("](");
            out.push_str(&markdown_url(url));
            out.push(')');
        }
        _ => out.push_str(&inner),
    }
}

fn markdown_url(url: &str) -> String {
    if url.chars().any(|ch| ch.is_whitespace() || ch == '(' || ch == ')' || ch == '<') {
        format!("<{}>", url.replace('<', "%3C").replace('>', "%3E"))
    } else {
        url.replace('\\', "\\\\")
    }
}

fn render_run(run: &Element, context: InlineContext, out: &mut String) {
    let properties = run.child("rPr");
    let code = properties.map(run_is_code).unwrap_or(false);
    let bold = properties.and_then(|props| props.child("b")).map(toggle_on).unwrap_or(false);
    let italic = properties.and_then(|props| props.child("i")).map(toggle_on).unwrap_or(false);
    let strike = properties
        .and_then(|props| props.child("strike").or_else(|| props.child("dstrike")))
        .map(toggle_on)
        .unwrap_or(false);
    let mut raw = String::new();
    collect_run_text(run, &mut raw);
    if raw.is_empty() {
        return;
    }
    let mut text = if code { code_span(&raw) } else { escape_markdown(&raw, context.in_table) };
    if strike {
        text = format!("~~{text}~~");
    }
    if italic {
        text = format!("*{text}*");
    }
    if bold && !context.suppress_bold {
        text = format!("**{text}**");
    }
    out.push_str(&text);
}

fn collect_run_text(run: &Element, text: &mut String) {
    for child in &run.children {
        let Node::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "t" => text.push_str(&element.text()),
            "tab" => text.push('\t'),
            "br" | "cr" => text.push('\n'),
            "noBreakHyphen" => text.push('-'),
            _ => {}
        }
    }
}

fn toggle_on(element: &Element) -> bool {
    match element.attr("val") {
        Some(value) => {
            !matches!(value.to_ascii_lowercase().as_str(), "0" | "false" | "off" | "none")
        }
        None => true,
    }
}

fn run_is_code(properties: &Element) -> bool {
    if let Some(fonts) = properties.child("rFonts") {
        for name in ["ascii", "hAnsi", "cs", "eastAsia"] {
            if let Some(value) = fonts.attr(name) {
                let lower = value.to_ascii_lowercase();
                if lower.contains("consolas")
                    || lower.contains("courier")
                    || lower.contains("mono")
                    || lower.contains("code")
                {
                    return true;
                }
            }
        }
    }
    if let Some(style) = properties.child("rStyle").and_then(|element| element.attr("val")) {
        let lower = style.to_ascii_lowercase();
        if lower.contains("code") || lower.contains("verbatim") {
            return true;
        }
    }
    if let Some(fill) = properties.child("shd").and_then(|element| element.attr("fill")) {
        if fill.eq_ignore_ascii_case("F2F2F2") {
            return true;
        }
    }
    false
}

fn code_span(text: &str) -> String {
    let mut max_run = 0usize;
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn escape_markdown(text: &str, in_table: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            '|' if in_table => out.push_str("\\|"),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn escape_block_start(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let first_end = text.find('\n').unwrap_or(text.len());
    let first = &text[..first_end];
    if first.starts_with('#')
        || first.starts_with('>')
        || first.starts_with("- ")
        || first.starts_with("+ ")
        || first.starts_with("* ")
    {
        let mut out = String::with_capacity(text.len() + 1);
        out.push('\\');
        out.push_str(text);
        return out;
    }
    let digits = first.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        let tail = &first[digits..];
        if tail.starts_with(". ") || tail.starts_with(") ") {
            let mut out = String::with_capacity(text.len() + 1);
            out.push_str(&text[..digits]);
            out.push('\\');
            out.push_str(&text[digits..]);
            return out;
        }
    }
    text.to_owned()
}

fn extract_table(
    table: &Element,
    relationships: &HashMap<String, String>,
    blocks: &mut Vec<Block>,
) {
    let mut rows = Vec::new();
    let mut row_index = 0usize;
    for child in &table.children {
        let Node::Element(element) = child else {
            continue;
        };
        if element.name != "tr" {
            continue;
        }
        let mut cells = Vec::new();
        collect_cells(element, relationships, row_index == 0, &mut cells);
        if !cells.is_empty() {
            rows.push(cells);
            row_index += 1;
        }
    }
    if !rows.is_empty() {
        blocks.push(Block::Table(rows));
    }
}

fn collect_cells(
    container: &Element,
    relationships: &HashMap<String, String>,
    header: bool,
    cells: &mut Vec<String>,
) {
    for child in &container.children {
        let Node::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "tc" => cells.push(extract_cell(element, relationships, header)),
            "sdt" => {
                if let Some(content) = element.child("sdtContent") {
                    collect_cells(content, relationships, header, cells);
                }
            }
            "customXml" | "ins" => collect_cells(element, relationships, header, cells),
            _ => {}
        }
    }
}

fn extract_cell(cell: &Element, relationships: &HashMap<String, String>, header: bool) -> String {
    let mut pieces = Vec::new();
    collect_cell_paragraphs(cell, relationships, header, &mut pieces);
    pieces.join(" ")
}

fn collect_cell_paragraphs(
    container: &Element,
    relationships: &HashMap<String, String>,
    header: bool,
    pieces: &mut Vec<String>,
) {
    for child in &container.children {
        let Node::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "p" => {
                let mut text = String::new();
                render_inline_children(
                    element,
                    relationships,
                    InlineContext { in_table: true, suppress_bold: header },
                    &mut text,
                );
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    pieces.push(trimmed.to_owned());
                }
            }
            "sdt" => {
                if let Some(content) = element.child("sdtContent") {
                    collect_cell_paragraphs(content, relationships, header, pieces);
                }
            }
            "customXml" | "ins" => {
                collect_cell_paragraphs(element, relationships, header, pieces);
            }
            _ => {}
        }
    }
}

fn render_blocks(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut previous_list = false;
    for (index, block) in blocks.iter().enumerate() {
        let list = matches!(block, Block::List { .. });
        if index > 0 {
            if list && previous_list {
                out.push('\n');
            } else {
                out.push_str("\n\n");
            }
        }
        match block {
            Block::Paragraph(text) => out.push_str(text),
            Block::Heading { level, text } => {
                for _ in 0..*level {
                    out.push('#');
                }
                out.push(' ');
                out.push_str(text);
            }
            Block::Quote(text) => {
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        out.push('\n');
                    }
                    out.push_str("> ");
                    out.push_str(line);
                }
            }
            Block::List { depth, prefix, text } => {
                for _ in 0..*depth {
                    out.push_str("  ");
                }
                out.push_str(prefix);
                if !text.is_empty() {
                    out.push(' ');
                    out.push_str(text);
                }
            }
            Block::Code { language, lines } => {
                let content = lines.join("\n");
                let fence = code_fence(&content);
                out.push_str(&fence);
                if let Some(language) = language {
                    out.push_str(language);
                }
                out.push('\n');
                out.push_str(&content);
                out.push('\n');
                out.push_str(&fence);
            }
            Block::Table(rows) => render_table(rows, &mut out),
            Block::Rule => out.push_str("---"),
        }
        previous_list = list;
    }
    out.trim_end().to_owned()
}

fn code_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut run = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(max_run.saturating_add(1).max(3))
}

fn render_table(rows: &[Vec<String>], out: &mut String) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
    render_table_row(&rows[0], columns, out);
    out.push('\n');
    out.push('|');
    for _ in 0..columns {
        out.push_str(" --- |");
    }
    for row in rows.iter().skip(1) {
        out.push('\n');
        render_table_row(row, columns, out);
    }
}

fn render_table_row(row: &[String], columns: usize, out: &mut String) {
    out.push('|');
    for index in 0..columns {
        out.push(' ');
        let cell = row.get(index).map(String::as_str).unwrap_or("");
        let cell = cell.replace('\n', " ");
        out.push_str(cell.trim());
        out.push_str(" |");
    }
}

/// Whether each `w:numId` renders an ordered (non-bullet) marker.
#[derive(Default)]
struct Numbering {
    ordered: HashMap<String, bool>,
}

impl Numbering {
    fn kind(&self, num_id: &str) -> Option<bool> {
        self.ordered.get(num_id).copied()
    }
}

fn parse_numbering(source: &str) -> Numbering {
    let mut numbering = Numbering::default();
    if source.trim().is_empty() {
        return numbering;
    }
    let Ok(root) = parse_xml(source) else {
        return numbering;
    };
    let mut abstracts: HashMap<String, bool> = HashMap::new();
    for child in &root.children {
        let Node::Element(element) = child else {
            continue;
        };
        if element.name != "abstractNum" {
            continue;
        }
        let Some(id) = element.attr("abstractNumId") else {
            continue;
        };
        let ordered = element
            .children
            .iter()
            .filter_map(|node| match node {
                Node::Element(element) if element.name == "lvl" => Some(element),
                _ => None,
            })
            .find(|level| level.attr("ilvl").unwrap_or("0") == "0")
            .and_then(|level| level.child("numFmt"))
            .and_then(|format| format.attr("val"))
            .map(|value| value != "bullet" && value != "none")
            .unwrap_or(true);
        abstracts.insert(id.to_owned(), ordered);
    }
    for child in &root.children {
        let Node::Element(element) = child else {
            continue;
        };
        if element.name != "num" {
            continue;
        }
        let (Some(num_id), Some(abstract_id)) = (
            element.attr("numId"),
            element.child("abstractNumId").and_then(|element| element.attr("val")),
        ) else {
            continue;
        };
        if let Some(ordered) = abstracts.get(abstract_id) {
            numbering.ordered.insert(num_id.to_owned(), *ordered);
        }
    }
    numbering
}

/// Counters for Word-numbered lists, keyed by `(numId, outline level)`.
#[derive(Default)]
struct ListCounters {
    next: HashMap<(String, usize), u64>,
}

impl ListCounters {
    fn advance(&mut self, num_id: &str, depth: usize) -> u64 {
        let key = (num_id.to_owned(), depth);
        let counter = self.next.entry(key).or_insert(0);
        *counter += 1;
        let value = *counter;
        for ((id, level), counter) in self.next.iter_mut() {
            if id == num_id && *level > depth {
                *counter = 0;
            }
        }
        value
    }
}
