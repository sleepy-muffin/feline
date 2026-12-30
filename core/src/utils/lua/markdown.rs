//! Markdown to WordprocessingML body rendering for the `docx` extension.
//!
//! The renderer emits direct formatting (heading sizes, bold/italic, table
//! borders, code shading) alongside references to the shared `styles.xml`
//! paragraph/character styles, and collects external hyperlink targets for the
//! caller to write into `word/_rels/document.xml.rels`.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

const QUOTE_BORDER: &str =
    "<w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"8\" w:color=\"BFBFBF\"/></w:pBdr>";

/// Numbering definition ids in `word/numbering.xml`: bullet and decimal.
const BULLET_NUM_ID: u32 = 1;
const ORDERED_NUM_ID: u32 = 2;

pub(crate) struct RenderedMarkdown {
    pub(crate) body: String,
    pub(crate) links: Vec<(String, String)>,
}

pub(crate) fn render(markdown: &str) -> RenderedMarkdown {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(markdown, options);
    let mut renderer = Renderer::default();
    for event in parser {
        renderer.event(event);
    }
    renderer.finish()
}

#[derive(Clone, Copy)]
enum ParagraphKind {
    Body,
    Heading(u8),
    /// A list paragraph. `num_id` is the numbering definition Word should use
    /// (see `BULLET_NUM_ID` and `ORDERED_NUM_ID`); it is `None` for task items,
    /// whose glyph is a literal run, and for continuation paragraphs of an item.
    List {
        depth: usize,
        num_id: Option<u32>,
        glyph: Option<&'static str>,
    },
}

#[derive(Default)]
struct InlineFormat {
    bold: u32,
    italic: u32,
    strike: u32,
    link: u32,
}

struct ListState {
    ordered: bool,
}

struct ItemState {
    depth: usize,
    ordered: bool,
    /// The literal task-list glyph, emitted once before the item's text.
    glyph: Option<&'static str>,
    /// Whether a paragraph has already been opened for this item.
    opened: bool,
}

struct TableBuilder {
    alignments: Vec<Alignment>,
    head_rows: Vec<Vec<String>>,
    body_rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    current_cell: String,
    in_cell: bool,
    in_head: bool,
    indent: u32,
}

impl TableBuilder {
    fn new(alignments: Vec<Alignment>, quote_depth: usize) -> Self {
        Self {
            alignments,
            head_rows: Vec::new(),
            body_rows: Vec::new(),
            current_row: Vec::new(),
            current_cell: String::new(),
            in_cell: false,
            in_head: false,
            indent: (quote_depth * 360) as u32,
        }
    }

    fn flush_row(&mut self) {
        if self.current_row.is_empty() {
            return;
        }
        let row = std::mem::take(&mut self.current_row);
        if self.in_head {
            self.head_rows.push(row);
        } else {
            self.body_rows.push(row);
        }
    }

    fn render(&self) -> String {
        let cols = self.alignments.len().max(
            self.head_rows.iter().chain(self.body_rows.iter()).map(Vec::len).max().unwrap_or(0),
        );
        if cols == 0 {
            return String::new();
        }
        let width = 9360 / cols as u32;
        let mut out = String::from("<w:tbl><w:tblPr><w:tblW w:w=\"5000\" w:type=\"pct\"/>");
        if self.indent > 0 {
            out.push_str(&format!("<w:tblInd w:w=\"{}\" w:type=\"dxa\"/>", self.indent));
        }
        out.push_str("<w:tblBorders>");
        for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            out.push_str(&format!(
                "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"BFBFBF\"/>"
            ));
        }
        out.push_str("</w:tblBorders></w:tblPr><w:tblGrid>");
        for _ in 0..cols {
            out.push_str(&format!("<w:gridCol w:w=\"{width}\"/>"));
        }
        out.push_str("</w:tblGrid>");
        for row in &self.head_rows {
            render_table_row(&mut out, row, true, &self.alignments, cols, width);
        }
        for row in &self.body_rows {
            render_table_row(&mut out, row, false, &self.alignments, cols, width);
        }
        out.push_str("</w:tbl>");
        out
    }
}

fn render_table_row(
    out: &mut String,
    cells: &[String],
    header: bool,
    alignments: &[Alignment],
    cols: usize,
    width: u32,
) {
    out.push_str("<w:tr>");
    if header {
        out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
    }
    for col in 0..cols {
        let content = cells.get(col).map(String::as_str).unwrap_or("");
        let alignment = alignments.get(col).copied().unwrap_or(Alignment::None);
        out.push_str(&format!("<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>"));
        if header {
            out.push_str("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"E8EEF7\"/>");
        }
        out.push_str("</w:tcPr><w:p><w:pPr><w:spacing w:before=\"40\" w:after=\"40\"/>");
        match alignment {
            Alignment::Left => out.push_str("<w:jc w:val=\"left\"/>"),
            Alignment::Center => out.push_str("<w:jc w:val=\"center\"/>"),
            Alignment::Right => out.push_str("<w:jc w:val=\"right\"/>"),
            Alignment::None => {}
        }
        out.push_str("</w:pPr>");
        out.push_str(content);
        out.push_str("</w:p></w:tc>");
    }
    out.push_str("</w:tr>");
}

/// A fenced block being collected: its text and the info string of its opening
/// fence, which is what a reader calls the language.
#[derive(Default)]
struct CodeBlockState {
    text: String,
    language: Option<String>,
}

/// The paragraph style that marks the first paragraph of a fence for
/// `to_markdown`. An unknown style id renders as the default style in Word, so
/// the look still comes from the direct shading below; the id only carries
/// metadata. The language is hex-encoded, so any info string survives inside an
/// attribute value.
const FENCE_STYLE: &str = "FelineCode";

fn fence_style(language: Option<&str>) -> String {
    let mut style = String::from(FENCE_STYLE);
    let Some(language) = language.filter(|language| !language.is_empty()) else {
        return style;
    };
    style.push('-');
    for byte in language.as_bytes() {
        for nibble in [byte >> 4, byte & 0x0f] {
            style.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }
    style
}

#[derive(Default)]
struct Renderer {
    body: String,
    links: Vec<(String, String)>,
    format: InlineFormat,
    paragraph: Option<ParagraphKind>,
    list_stack: Vec<ListState>,
    item_stack: Vec<ItemState>,
    quote_depth: usize,
    code_block: Option<CodeBlockState>,
    table: Option<TableBuilder>,
    link_stack: Vec<bool>,
}

impl Renderer {
    fn finish(mut self) -> RenderedMarkdown {
        self.close_paragraph();
        if self.body.is_empty() {
            self.body.push_str("<w:p/>");
        }
        RenderedMarkdown { body: self.body, links: self.links }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => self.end(end),
            Event::Text(text) => self.text(&text),
            Event::Code(text) => self.write_run(&text, true),
            Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            Event::SoftBreak => self.soft_break(),
            Event::HardBreak => self.hard_break(),
            Event::Rule => self.rule(),
            Event::TaskListMarker(checked) => self.task_marker(checked),
            Event::InlineMath(text) | Event::DisplayMath(text) => self.write_run(&text, true),
            Event::FootnoteReference(label) => self.text(&format!("[{label}]")),
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                if self.table.is_some() {
                    return;
                }
                self.close_paragraph();
                let kind = self.item_paragraph_kind();
                self.open_paragraph(kind);
            }
            Tag::Heading { level, .. } => {
                self.close_paragraph();
                self.open_paragraph(ParagraphKind::Heading(heading_number(level)));
            }
            Tag::BlockQuote(_) => {
                self.close_paragraph();
                self.quote_depth = self.quote_depth.saturating_add(1);
            }
            Tag::CodeBlock(kind) => {
                self.close_paragraph();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let info = info.trim();
                        if info.is_empty() { None } else { Some(info.to_owned()) }
                    }
                    CodeBlockKind::Indented => None,
                };
                self.code_block = Some(CodeBlockState { text: String::new(), language });
            }
            Tag::List(start) => {
                self.close_paragraph();
                self.list_stack.push(ListState { ordered: start.is_some() });
            }
            Tag::Item => {
                self.close_paragraph();
                let depth = self.list_stack.len().saturating_sub(1);
                let ordered = self.list_stack.last().map(|list| list.ordered).unwrap_or(false);
                self.item_stack.push(ItemState { depth, ordered, glyph: None, opened: false });
            }
            Tag::Table(alignments) => {
                self.close_paragraph();
                self.table = Some(TableBuilder::new(alignments, self.quote_depth));
            }
            Tag::TableHead => {
                if let Some(table) = self.table.as_mut() {
                    table.current_row.clear();
                    table.in_head = true;
                }
            }
            Tag::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    table.current_row.clear();
                }
            }
            Tag::TableCell => {
                if let Some(table) = self.table.as_mut() {
                    table.current_cell.clear();
                    table.in_cell = true;
                }
            }
            Tag::Emphasis => self.format.italic += 1,
            Tag::Strong => self.format.bold += 1,
            Tag::Strikethrough => self.format.strike += 1,
            Tag::Link { dest_url, .. } => self.open_link(&dest_url),
            Tag::Image { dest_url, .. } => self.open_link(&dest_url),
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph => {
                if self.table.is_none() {
                    self.close_paragraph();
                }
            }
            TagEnd::Heading(_) => self.close_paragraph(),
            TagEnd::BlockQuote(_) => {
                self.close_paragraph();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                self.close_paragraph();
                if let Some(code) = self.code_block.take() {
                    self.render_code_block(&code.text, code.language.as_deref());
                }
            }
            TagEnd::List(_) => {
                self.close_paragraph();
                self.list_stack.pop();
            }
            TagEnd::Item => {
                let opened = self.item_stack.last().map(|item| item.opened).unwrap_or(true);
                if !opened {
                    let kind = self.item_paragraph_kind();
                    self.open_paragraph(kind);
                }
                self.close_paragraph();
                self.item_stack.pop();
            }
            TagEnd::TableHead => {
                if let Some(table) = self.table.as_mut() {
                    table.flush_row();
                    table.in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    table.flush_row();
                }
            }
            TagEnd::TableCell => {
                if let Some(table) = self.table.as_mut() {
                    if table.in_cell {
                        let cell = std::mem::take(&mut table.current_cell);
                        table.current_row.push(cell);
                        table.in_cell = false;
                    }
                }
            }
            TagEnd::Table => {
                if let Some(mut table) = self.table.take() {
                    table.in_head = false;
                    table.flush_row();
                    let markup = table.render();
                    self.body.push_str(&markup);
                }
            }
            TagEnd::Emphasis => self.format.italic = self.format.italic.saturating_sub(1),
            TagEnd::Strong => self.format.bold = self.format.bold.saturating_sub(1),
            TagEnd::Strikethrough => {
                self.format.strike = self.format.strike.saturating_sub(1);
            }
            TagEnd::Link | TagEnd::Image => self.close_link(),
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if let Some(code) = self.code_block.as_mut() {
            code.text.push_str(text);
            return;
        }
        self.write_run(text, false);
    }

    fn soft_break(&mut self) {
        if let Some(code) = self.code_block.as_mut() {
            code.text.push('\n');
            return;
        }
        self.write_run(" ", false);
    }

    fn hard_break(&mut self) {
        if let Some(code) = self.code_block.as_mut() {
            code.text.push('\n');
            return;
        }
        self.push_inline("<w:r><w:br/></w:r>");
    }

    fn task_marker(&mut self, checked: bool) {
        let glyph = if checked { "☒ " } else { "☐ " };
        if self.table.is_none() && self.item_stack.last().is_some() {
            // The glyph is a literal run inside the item's first paragraph, which
            // opens lazily at the first text event.
            if let Some(item) = self.item_stack.last_mut() {
                item.glyph = Some(glyph);
            }
            return;
        }
        self.write_run(glyph, false);
    }

    fn rule(&mut self) {
        self.close_paragraph();
        let mut xml = String::from(
            "<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" \
			 w:color=\"BFBFBF\"/></w:pBdr><w:spacing w:before=\"120\" w:after=\"120\"/>",
        );
        if self.quote_depth > 0 {
            xml.push_str(&format!("<w:ind w:left=\"{}\"/>", self.quote_depth * 360));
        }
        xml.push_str("</w:pPr></w:p>");
        self.body.push_str(&xml);
    }

    fn open_link(&mut self, url: &str) {
        let wrapped = !url.is_empty();
        if wrapped {
            let id = format!("rId{}", self.links.len() + 2);
            self.links.push((id.clone(), url.to_owned()));
            let opening = format!("<w:hyperlink r:id=\"{id}\">");
            self.push_inline(&opening);
        }
        self.link_stack.push(wrapped);
        self.format.link += 1;
    }

    fn close_link(&mut self) {
        if let Some(wrapped) = self.link_stack.pop() {
            if wrapped {
                self.push_inline("</w:hyperlink>");
            }
        }
        self.format.link = self.format.link.saturating_sub(1);
    }

    fn item_paragraph_kind(&mut self) -> ParagraphKind {
        let Some(item) = self.item_stack.last_mut() else {
            return ParagraphKind::Body;
        };
        let glyph = item.glyph.take();
        let num_id = if glyph.is_some() || item.opened {
            None
        } else {
            Some(if item.ordered { ORDERED_NUM_ID } else { BULLET_NUM_ID })
        };
        ParagraphKind::List { depth: item.depth, num_id, glyph }
    }

    fn ensure_paragraph(&mut self) {
        if self.paragraph.is_some() {
            return;
        }
        let kind = self.item_paragraph_kind();
        self.open_paragraph(kind);
    }

    fn open_paragraph(&mut self, kind: ParagraphKind) {
        if self.paragraph.is_some() {
            self.close_paragraph();
        }
        self.paragraph = Some(kind);
        self.body.push_str("<w:p>");
        let properties = self.paragraph_properties(&kind);
        if !properties.is_empty() {
            self.body.push_str("<w:pPr>");
            self.body.push_str(&properties);
            self.body.push_str("</w:pPr>");
        }
        if let ParagraphKind::List { glyph, .. } = kind {
            if let Some(item) = self.item_stack.last_mut() {
                item.opened = true;
            }
            if let Some(glyph) = glyph {
                self.body.push_str(&plain_run(glyph));
            }
        }
    }

    fn close_paragraph(&mut self) {
        if self.paragraph.take().is_some() {
            self.body.push_str("</w:p>");
        }
    }

    fn paragraph_properties(&self, kind: &ParagraphKind) -> String {
        let quote = self.quote_depth;
        let mut properties = String::new();
        match *kind {
            ParagraphKind::Heading(level) => {
                properties.push_str(&format!("<w:pStyle w:val=\"Heading{level}\"/>"));
                properties.push_str("<w:keepNext/>");
                if quote > 0 {
                    properties.push_str(QUOTE_BORDER);
                }
                if quote > 0 {
                    properties.push_str(&format!("<w:ind w:left=\"{}\"/>", quote * 360));
                }
                properties
                    .push_str(&format!("<w:outlineLvl w:val=\"{}\"/>", level.saturating_sub(1)));
            }
            ParagraphKind::List { depth, num_id, .. } => {
                // Schema order inside `w:pPr`: numPr, pBdr, spacing, ind.
                if let Some(num_id) = num_id {
                    properties.push_str(&format!(
                        "<w:numPr><w:ilvl w:val=\"{depth}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>"
                    ));
                }
                if quote > 0 {
                    properties.push_str(QUOTE_BORDER);
                }
                properties.push_str("<w:spacing w:after=\"80\"/>");
                properties.push_str(&format!(
                    "<w:ind w:left=\"{}\" w:hanging=\"360\"/>",
                    720 + depth * 360 + quote * 360
                ));
            }
            ParagraphKind::Body => {
                if quote > 0 {
                    properties.push_str(QUOTE_BORDER);
                    properties.push_str(&format!("<w:ind w:left=\"{}\"/>", quote * 360));
                }
            }
        }
        properties
    }

    fn push_inline(&mut self, markup: &str) {
        if let Some(table) = self.table.as_mut() {
            table.current_cell.push_str(markup);
            return;
        }
        self.ensure_paragraph();
        self.body.push_str(markup);
    }

    fn write_run(&mut self, text: &str, code: bool) {
        let markup = self.run_markup(text, code);
        self.push_inline(&markup);
    }

    fn run_markup(&self, text: &str, code: bool) -> String {
        let properties = self.run_properties(code);
        let mut markup = String::from("<w:r>");
        if !properties.is_empty() {
            markup.push_str("<w:rPr>");
            markup.push_str(&properties);
            markup.push_str("</w:rPr>");
        }
        markup.push_str("<w:t xml:space=\"preserve\">");
        push_escaped_text(&mut markup, text);
        markup.push_str("</w:t></w:r>");
        markup
    }

    fn run_properties(&self, code: bool) -> String {
        let heading = if self.table.is_some() { None } else { self.heading_level() };
        let table_header = self.table.as_ref().map(|table| table.in_head).unwrap_or(false);
        let mut properties = String::new();
        if self.format.link > 0 {
            properties.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
        }
        if code {
            properties.push_str(
                "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>",
            );
        }
        if table_header || self.format.bold > 0 || heading.is_some() {
            properties.push_str("<w:b/>");
        }
        if self.format.italic > 0 {
            properties.push_str("<w:i/>");
        }
        if self.format.strike > 0 {
            properties.push_str("<w:strike/>");
        }
        if self.format.link > 0 {
            properties.push_str("<w:color w:val=\"1F4E79\"/>");
        } else if heading.is_some() && !code {
            properties.push_str("<w:color w:val=\"1F3864\"/>");
        }
        if code {
            properties.push_str("<w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/>");
        } else if let Some(level) = heading {
            let size = heading_size(level);
            properties.push_str(&format!("<w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>"));
        }
        if self.format.link > 0 {
            properties.push_str("<w:u w:val=\"single\"/>");
        }
        if code {
            properties.push_str("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/>");
        }
        properties
    }

    fn heading_level(&self) -> Option<u8> {
        match self.paragraph {
            Some(ParagraphKind::Heading(level)) => Some(level),
            _ => None,
        }
    }

    fn render_code_block(&mut self, code: &str, language: Option<&str>) {
        let content = code.strip_suffix('\n').unwrap_or(code);
        let indent = 360 + self.quote_depth * 360;
        let style = fence_style(language);
        let mut xml = String::new();
        for (index, line) in content.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            xml.push_str("<w:p><w:pPr>");
            // Only the first paragraph carries the marker, so a later fence starts a
            // new block while the other lines continue this one.
            if index == 0 {
                xml.push_str(&format!("<w:pStyle w:val=\"{style}\"/>"));
            }
            xml.push_str(
                "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/>\
				 <w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/>",
            );
            xml.push_str(&format!("<w:ind w:left=\"{indent}\" w:right=\"360\"/></w:pPr>"));
            if !line.is_empty() {
                let run = self.run_markup(line, true);
                xml.push_str(&run);
            }
            xml.push_str("</w:p>");
        }
        self.body.push_str(&xml);
    }
}

fn heading_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn heading_size(level: u8) -> u32 {
    match level {
        1 => 32,
        2 => 28,
        3 => 26,
        4 => 24,
        5 => 22,
        _ => 21,
    }
}

/// A run with no inline formatting, used for literal list glyphs so they never
/// inherit the emphasis of the text that follows.
fn plain_run(text: &str) -> String {
    let mut markup = String::from("<w:r><w:t xml:space=\"preserve\">");
    push_escaped_text(&mut markup, text);
    markup.push_str("</w:t></w:r>");
    markup
}

fn push_escaped_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => {}
            other => out.push(other),
        }
    }
}
