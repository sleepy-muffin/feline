//! The `help()` reference for the Lua sandbox.
//!
//! Kept apart from the runtime so the host tables stay small: every table a
//! script can touch is documented here, including the known lossy conversions
//! so an agent does not have to rediscover them. The whole text must stay under
//! the 8000-character output cap, so it is deliberately terse.

const GENERAL_REFERENCE: &str = r##"Lua 5.4 sandbox for workspace scripts.
Libraries: string, table, math and utf8, plus the base functions; load, loadfile, dofile and
require are removed, and io, os, package and debug are not available.
print(...) writes a line to the returned output; the chunk's non-nil return values follow it.
Output printed before an error is kept: the result ends with "Error: ...". Output beyond the
8000-character cap ends with "… (N more characters)", where N counts what was not shown.
Script arguments: arg[1]..arg[n] and the chunk's `...` hold the tool's `args` array; arg[0] is
the script path (inline source is named "inline.lua"). Errors are raised as Lua errors (usable with
pcall).
time table (UTC): time.now() -> epoch seconds; time.iso(epoch?) -> ISO-8601;
  time.date(epoch?) -> {year, month, day, hour, minute, second, weekday (Sunday=0), yearday}.
create-style calls refuse an existing path; open it instead.
Limits: 20 s of script time (time spent inside a browser or download call is not counted; a script
may use 90 s in the browser in total), 64 MiB Lua memory, 8000 characters of returned text."##;

const WS_REFERENCE: &str = r##"ws table (workspace files; paths are relative to the workspace root):
  ws.read(path, start_line?, end_line?) -> string    UTF-8 text, optional 1-based inclusive line range.
  ws.read_bytes(path, start?, end?) -> string        The file's exact bytes, optional 1-based inclusive byte range.
  ws.write(path, content) -> true                    Create or overwrite UTF-8 text; parent dirs are created.
  ws.write_bytes(path, content) -> integer           Write raw bytes (any Lua string), e.g. an image.
  ws.edit(path, old, new, replace_all?) -> integer   Replace exact text; returns the count.
  ws.list(path?, recursive?) -> array, truncated     Entries {path=, dir=, symlink=, size=}.
  ws.grep(pattern, path?, ignore_case?) -> array     Matches {path=, line=, text=}.
  ws.delete(path, recursive?) -> true                Delete a file or directory.
  ws.move(from, to) -> true                          Move or rename.
  ws.exists(path) -> boolean                         Whether the path exists inside the workspace.

Line endings: read is text, not the file. \r is removed and the final newline trimmed, so for
CRLF files it returns neither the stored bytes nor the string edit matches; read_bytes returns
the bytes unchanged (use it for copies, checksums and archives), and edit compares old_text
with what is stored, so a CRLF file needs \r\n."##;

const IMAGE_REFERENCE: &str = r##"image table (PNG and JPEG pictures, edited in memory):
  image.open(path) -> handle                         Decode a workspace PNG or JPEG. Refused when over
                                                     32 MiB, over 8192 px a side or over 16 megapixels.
  image.size(path) -> { width=, height=, format= }   Header read only; no pixels are decoded.
  h:size() -> { width=, height=, format= }           Decoded size; format is where it was opened from.
  h:resize(width?, height?, options?) -> handle      A new picture. One side nil scales the other to keep the
                                                     ratio; both given is an exact stretch (the ratio is NOT
                                                     forced). options.filter = "nearest"|"bilinear"|
                                                     "gaussian"|"catmull_rom"|"lanczos3" (default
                                                     "lanczos3"); upscaling is allowed. Output sides are
                                                     1..8192 px, at most 16 megapixels.
  h:crop(x, y, width?, height?) -> handle            A new picture cut out of this one. x and y are the top-left
                                                     pixel (0-based, and they must lie inside the picture). A nil
                                                     width or height runs to the right or bottom edge; a side that
                                                     asks for more than what is left stops at the edge.
  h:save(path, options?) -> string                   Encode and write; returns the workspace path. The format
                                                     comes from the extension (.png, .jpg, .jpeg) or
                                                     options.format = "png"|"jpeg". PNG keeps transparency;
                                                     JPEG flattens it onto white. options.quality = 1..100
                                                     (default 85, JPEG only). Overwrites like ws.write.

Example:
  local thumb = image.open("photo.png"):resize(320, nil, { filter = "bilinear" })
  print(thumb:save("photo-320.jpg", { quality = 90 }), thumb:size().width)
  local cut = image.open("photo.png"):crop(16, 8, 32, nil)  -- from (16, 8) to the right edge
  print(cut:size().width, cut:save("photo-cut.png"))
  local d = docx.create("report.docx")
  d:add_picture("photo-320.jpg", { width_cm = 8 }); print(d:save())"##;

const DOCX_REFERENCE: &str = r##"docx table (direct .docx access; a .docx is a ZIP of XML and media parts):
  docx.open(path) -> handle                          Load a .docx.
  docx.create(path, text?) -> handle                 New .docx; `text` is plain text, one paragraph per line.
  docx.from_markdown(path, markdown) -> handle       New .docx from Markdown: headings, paragraphs, emphasis,
                                                     inline code, fenced blocks, lists, task lists, quotes,
                                                     tables, rules and links. Lists are real Word numbering.
  docx.to_markdown(path) -> string                  Body converted back to Markdown.
  docx.measure(text, size, width?) -> points, lines  Width estimate from a per-character advance table (no
                                                     kerning, ligatures or bidi; CJK glyphs count one em);
                                                     with `width`, also the wrapped line count.
  h:parts() -> array                                 Part names, e.g. "word/document.xml". New .docx: A4, Word
                                                     styles/numbering, update-fields, Microsoft YaHei East Asian.
  h:read(name, start?, end?) -> string               Raw bytes, optional 1-based inclusive byte range.
  h:write(name, content) -> true                     Replace or add a part.
  h:remove(name) -> true                             Remove a part.
  h:save(output_path?) -> string                     Write the .docx; returns its workspace path.
  h:to_markdown() -> string                          Convert this loaded body to Markdown.
  h:add_toc(depth?, title?, before?) -> true         Append/place a TOC field (levels 1..depth, default 3).
  h:add_page_break(before?) -> true                   Insert a manual page break.
  h:set_header(lines) -> true                        Replace the default header (string or array of lines).
  h:set_footer(lines, page_numbers?) -> true          Replace the default footer; page_numbers adds "Page X of Y".
  h:blocks() -> array                                Direct children of w:body, 1-based: { kind = "paragraph"|
                                                     "table"|"content"|"section"|"other", text = "80 chars" }.
  h:add_picture(path, options?) -> true              Inline PNG or JPEG; intrinsic size sets the aspect.
                                                     options: width_cm/width_in/width_pt/width_emu, the height
                                                     peers, dpi (default 96) and before.
                                                     `before` is a 1-based body block index (see h:blocks()) or,
                                                     for compatibility, a raw word/document.xml substring; the
                                                     new block goes just before it. Indices shift after each
                                                     insert, so read h:blocks() again before the next block.

Notes: body spacing/w:lang live in <w:docDefaults>; from_markdown marks each fence's first
paragraph, so to_markdown recovers the original blocks and their language tags; code typed
directly into Word comes back as a bare fence.

Examples:
  local d = docx.from_markdown("report.docx", "# Report\n\nBody")
  local blocks = d:blocks()          -- blocks[1] is the title paragraph
  d:add_toc(2, "Contents", 1); d:set_footer("Page", true); print(d:save())"##;

const ZIP_REFERENCE: &str = r##"zip table (any ZIP archive; the handle shares the parts methods):
  zip.open(path) / zip.create(path) -> handle        Load an archive / create an empty one.
  zip.pack(directory, path) -> handle                 Archive every file under a workspace folder.
  h:parts() -> array                                 Part names.
  h:entries() -> array                               { name=, size= } for every part.
  h:add_file(path, name?) -> string                   Add or replace a part from a workspace file (name
                                                      defaults to the file's last segment).
  h:extract(directory?) -> integer                    Unpack every part into a folder (default "."); returns
                                                      the file count. Part names cannot escape the workspace."##;

const XLSX_REFERENCE: &str = r##"xlsx table (build .xlsx spreadsheets):
  xlsx.open(path) -> handle                          Load an existing workbook (parts/read/write/remove/save).
  xlsx.create(path, rows?) -> handle                 Workbook with one "Sheet1", optionally filled from `rows`.
  h:add_sheet(name, rows, header?, options?) -> string Append a data sheet. `rows` is an array of rows; each cell
                                                     is a number, string, boolean, nil, or a formula table
                                                     { f = "SUM(A1:A3)", v = 6 }. options: header = false,
                                                     widths = { A = 22, B = 12 }, formats = { B = "0.00" },
                                                     merges = { "A1:B1" }, freeze = 1. The header row is bold by
                                                     default. At most 20000 cells per sheet; names are trimmed to
                                                     31 characters. xl/worksheets/*.xml can be edited directly.
   h:sheets() -> array                                Sheet names in workbook order.
   h:rows(sheet?) -> array                            Dense rows of cells: number, string, boolean, or the
                                                      formula string "=SUM(A1:A3)"; empty cells are nil. `sheet`
                                                      defaults to the first sheet. Dates stay serial numbers.
   h:to_csv(sheet?) -> string                         The sheet as CSV; a formula cell uses its cached value.

Example:
  local book = xlsx.create("scores.xlsx", {{"Name", "Score"}, {"Ada", 42}})
  book:add_sheet("Totals", {{"Sum"}, {{ f = "SUM(Sheet1!B2:B2)", v = 42 }}}, true)
  print(book:save())"##;

const PPTX_REFERENCE: &str = r##"pptx table (build .pptx decks):
  pptx.open(path) -> handle                          Load an existing deck (parts/read/write/remove/save).
  pptx.create(path, spec?) -> handle                 16:9 deck; with `spec`, its first slide is added.
  pptx.inches(n) / pptx.points(n) / pptx.cm(n) -> EMU Unit helpers; pptx.slide_size() -> { width, height }.
  h:add_slide(title?, body?) -> integer               Classic title + body slide.
  h:add_slide(spec) -> integer                         Slide from { title, body, background = "1F3864",
                                                     shapes }. A non-empty shapes list owns the layout;
                                                     combining it with title/body raises. Shapes:
                                                       { kind = "text"|"box", x, y, cx, cy, text|paragraphs,
                                                         size, bold, color, align, anchor, fill }
                                                       { kind = "rect"|"roundRect"|"ellipse", ... geometry,
                                                         fill, line, line_width, radius }
                                                       { kind = "picture", path, x?, y?, cx?, cy? }
                                                     Coordinates are EMU; a missing picture cx/cy uses the image's
                                                     intrinsic size. Paragraphs are { t, size, bold, italic,
                                                     color, font } or { runs, align, line, bullet, indent };
                                                     align l/ctr/r, anchor t/ctr/b (aliases accepted).
  h:slides() -> array                                { number, title, body, shapes, has_picture } per slide, in
                                                     deck order.
  h:to_text() -> string                              Titles and body text as Markdown-like lines.
  h:slide_size() -> { width=, height= }               The deck size, same values as pptx.slide_size().

Example:
  local deck = pptx.create("talk.pptx")
  deck:add_slide("Feline", "Local-first chat\nRust core + Compose UI")
  deck:add_slide({ shapes = { { kind = "picture", path = "logo.png", x = 0, y = 0 } } })
  print(deck:save())"##;

const DOWNLOAD_REFERENCE: &str = r##"Network (wget-style transfer into the workspace, resumable):
  download(url, path?, options?) -> { path=, bytes=, status=, content_type=, resumed=, skipped= }
    HTTP GET, http and https only. The body is streamed to disk, not held in memory, so a
    release-sized file is fine; it arrives as a sibling `.part` file and is renamed only when
    complete. Only 2xx answers are kept. `path` defaults to the URL's last segment
    (`download.bin` when it has none).
    A stop or a dropped connection keeps the `.part`, so calling download again with the same
    URL and path resumes it with a ranged request; a resource that changed (ETag/Last-Modified
    mismatch) restarts cleanly instead of stitching two versions. `resumed` says the transfer
    continued an earlier attempt, and `skipped` is how many bytes it reused. A complete
    transfer, or an oversized body, leaves no `.part` behind. options: timeout (seconds,
    default 600, max 3600), max_bytes (default 256 MiB, max 4 GiB), overwrite (default true;
    false refuses an existing path), headers (a table of extra request headers, e.g.
    { ["Referer"] = "https://example.com" }; it can also replace the default User-Agent). Example:
  local file = download("https://example.com/chart.png")
  print(file.path, file.bytes, file.content_type, file.resumed)

"##;

const BROWSER_REFERENCE: &str = r##"browser table (drives the app's own browser; absent on a front end without one):
  browser.open(url) -> string                 Load http(s) and return the page's readable text.
  browser.read() -> string                    Re-read the page that is already loaded.
  browser.page() -> table                     The current page: { url=, title=, text= }.
  browser.links() -> string                   The page's links, numbered, label then address.
  browser.elements(selector) -> string        Up to 40 matches, numbered: tag, real attributes
                                              (id, class, name, type, href, value, role,
                                              aria-label, placeholder) and visible text, all cut
                                              short. Build a selector from what is really there;
                                              do not guess.
  browser.search(query, count?, engine?) -> string
                                              A web search rendered in the browser (count 1..20,
                                              default 10). The engine is `duckduckgo` by default;
                                              `bing` renders `www.bing.com` (which mainland
                                              networks redirect to `cn.bing.com`), for
                                              networks where DuckDuckGo cannot be reached.
  browser.click(selector) -> string           Scroll the CSS-selected element into view, click it,
                                              then return the page's text afterwards.
  browser.click("text=Learn more") -> string  The same, but picks the first clickable element whose
                                              visible text matches, exactly first, then partly.
  browser.type(selector, text) -> string      Set an input/textarea value and fire input/change.
  browser.value(selector) -> string           The field's current value (may be the empty string);
                                              raises if nothing matches or the element is not a
                                              field.
  browser.scroll(dy) -> string                Scroll by dy pixels (positive is down, default 600).
  browser.back() -> string                    Go back one page in this session's history.
  browser.forward() -> string                 Go forward again, after a back.
  browser.wait_for(target, timeout_ms?) -> string
                                              Poll until `target` exists and is visible, then return
                                              the page's text. A target starting with "text=" waits
                                              for that visible text instead of a selector. timeout_ms
                                              is 100..30000 (default 5000); raises when nothing
                                              matches by then. Use it after a click that changed the
                                              page without navigating.
  browser.wait(ms?) -> string                 Pause (`ms`, 100..30000, default 1000), then read the
                                              page again: the plain retry for slow content.
  browser.shot(path?, options?) -> table      Capture the viewport. Saves a JPEG by default at
                                              Pictures/Browser/page-<epoch>.jpg, or to `path`.
                                              Returns { path=, bytes=, width=, height=, url= }.
                                              options.format = "jpeg"|"png", options.quality =
                                              1..100 (default 85), options.max = longest edge in
                                              pixels (default 1600). It captures only what is on
                                              screen: a page taller than the viewport needs
                                              browser.scroll between several shots.

A failed click/type/elements names the selectors or texts that are nearby; read that suggestion
instead of guessing a second time. To probe the page use browser.elements, browser.read or
browser.page: pcall(browser.click, sel) still clicks, it does not check. browser.page() is how you
tell whether an action navigated, since the text alone does not say which page it came from.

This table and the `browser` tool share one page and one history: a tool call can be followed by
a script, and browser.search renders a real results page into the same history, so a later back()
returns to whatever was open before the search.

Each ordinary call waits at most 10 seconds, then raises a Lua error; a wait_for or wait call
gets the time it asked for. The page stays loaded either way, so a timeout does not lose it. A bot
check is shown to the user, who solves it, after which the waiting call answers. One call runs at
a time. A script's own 20 seconds count script time, not time spent inside a browser or download
call, and a script may use 90 seconds in the browser in total, after which a call raises instead
of being made. The page normally stays hidden; shot needs it on screen, so the app shows it for
the capture and puts it away afterwards. A saved capture is looked at with the standard
`view_picture` tool, which can crop it: image bytes never travel back through Lua. On a text-only
preset nothing can look at the picture, so tell the user its path."##;

const SECTION_INDEX: &str = r##"Sections (help() prints this index; help("<name>") prints one in full):
  general   sandbox rules, time table, limits and script arguments
  ws        workspace files: read, read_bytes, write, write_bytes, edit, list, grep, delete, move, exists
  download  wget-style, resumable transfer from http(s) into the workspace
  browser   the app's own browser: open, read, page, links, elements, search, click, type,
            value, scroll, back, forward, wait_for, wait, shot
  image     PNG/JPEG decode, resize (up and down) and re-encode
  docx      direct .docx access, plus from_markdown/to_markdown
  zip       any ZIP archive, pack and extract
  xlsx      build .xlsx workbooks
  pptx      build .pptx decks"##;

fn sections() -> [&'static str; 9] {
    ["general", "ws", "download", "browser", "image", "docx", "zip", "xlsx", "pptx"]
}

fn section_text(name: &str) -> Option<&'static str> {
    match name {
        "general" => Some(GENERAL_REFERENCE),
        "ws" => Some(WS_REFERENCE),
        "download" => Some(DOWNLOAD_REFERENCE),
        "browser" => Some(BROWSER_REFERENCE),
        "image" => Some(IMAGE_REFERENCE),
        "docx" => Some(DOCX_REFERENCE),
        "zip" => Some(ZIP_REFERENCE),
        "xlsx" => Some(XLSX_REFERENCE),
        "pptx" => Some(PPTX_REFERENCE),
        _ => None,
    }
}

/// The runtime reference for scripts. No section may be returned whole alongside
/// another: the manual outgrew the tool output cap, so the index stays short and
/// the details are one `help("<name>")` away.
pub(crate) fn help_text(section: Option<&str>) -> Result<String, String> {
    let Some(section) = section else {
        return Ok(format!("{GENERAL_REFERENCE}\n\n{SECTION_INDEX}"));
    };
    let name = section.trim().to_ascii_lowercase();
    section_text(&name).map(str::to_owned).ok_or_else(|| {
        format!("Unknown help section `{section}`; available: {}.", sections().join(", "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each section is returned through the tool output cap, so each has to fit on its own.
    #[test]
    fn every_section_stays_within_the_output_cap() {
        let index = help_text(None).expect("index");
        assert!(index.chars().count() <= 8000, "index is {} characters", index.chars().count());
        let names = sections();
        assert_eq!(
            names,
            ["general", "ws", "download", "browser", "image", "docx", "zip", "xlsx", "pptx"]
        );
        for name in names {
            let text = help_text(Some(name)).expect("section");
            let length = text.chars().count();
            assert!(length <= 8000, "help({name}) is {length} characters, over the 8000 cap");
        }
    }

    #[test]
    fn an_unknown_section_names_the_ones_that_exist() {
        let err = help_text(Some("slides")).expect_err("unknown section refused");
        assert!(err.contains("slides"), "{err}");
        assert!(err.contains("pptx"), "{err}");
        assert!(help_text(Some("DOCX")).is_ok(), "section names ignore case");
    }
}
