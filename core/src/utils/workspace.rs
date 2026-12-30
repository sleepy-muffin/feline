//! Native workspace tools: file operations, literal search, archive handling,
//! the sandboxed Lua extension, and URL fetching, all implemented in Rust so
//! neither Android nor desktop needs a shell for them.
//!
//! On Android the workspace is the app's private directory. On desktop the
//! `Automatic` profile uses the real working directory (shared directories are
//! not used), while `Restricted` runs against a virtual root whose entries
//! symlink to the configured shared directories.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::thread;

use serde_json::{Map, Value, json};

use crate::api::model::{ApiKind, BrowserHost, Profile, ToolCall, ToolResult};
use crate::utils::{lua, picture, tools};

pub const LIST_DIRECTORY_TOOL: &str = "list_directory";
pub const READ_FILE_TOOL: &str = "read_file";
pub const WRITE_FILE_TOOL: &str = "write_file";
pub const EDIT_FILE_TOOL: &str = "edit_file";
pub const DELETE_PATH_TOOL: &str = "delete_path";
pub const MOVE_PATH_TOOL: &str = "move_path";
pub const GREP_TOOL: &str = "grep";
pub const PRESENT_FILE_TOOL: &str = "present_file";
pub const VIEW_PICTURE_TOOL: &str = "view_picture";
pub const LUA_TOOL: &str = "lua";

pub(crate) const OUTPUT_LIMIT: usize = 8000;
pub(crate) const STOPPED: &str = "[stopped]";
const FETCH_OUTPUT_LIMIT: usize = 8000;
const MAX_LIST_ENTRIES: usize = 2000;
const MAX_GREP_MATCHES: usize = 200;
const MAX_GREP_FILE_BYTES: u64 = 2_000_000;

/// Tool definitions shaped for the selected API family. `vision` adds the picture
/// inspector; a model that cannot read pictures is never offered it.
pub fn tool_definitions(api: ApiKind, profile: Profile, vision: bool) -> Vec<Value> {
    let mut functions = tool_functions(profile, vision);
    if functions.is_empty() {
        return Vec::new();
    }
    functions.push(tools::fetch_function());
    functions.push(tools::search_function());
    tools::shape_tools(api, functions)
}

/// The workspace tools without `fetch`, so the desktop definition builder can
/// combine them with its terminal tool.
pub fn tool_functions(profile: Profile, vision: bool) -> Vec<Value> {
    if !tools::has_tools(profile) {
        return Vec::new();
    }
    let mut functions = vec![
        function(
            LIST_DIRECTORY_TOOL,
            "List files and directories under `path` in the workspace. Paths are relative to the \
             workspace root. Set `recursive` to true to walk subdirectories.",
            json!({
                "path": {
                    "type": "string",
                    "description": "Directory path relative to the workspace root (default `.`)."
                },
                "recursive": {
                    "type": "boolean",
                    "description": "Walk subdirectories recursively (default false)."
                }
            }),
            &[],
        ),
        function(
            READ_FILE_TOOL,
            "Read a UTF-8 text file from the workspace and return its raw text. Optional \
             `start_line` (1-based) and `end_line` (inclusive) select a range. Binary files such as \
             .docx are not text; open them with the `lua` tool's `docx` API.",
            json!({
                "path": {
                    "type": "string",
                    "description": "File path relative to the workspace root."
                },
                "start_line": {
                    "type": "integer",
                    "description": "First line to return, 1-based (optional)."
                },
                "end_line": {
                    "type": "integer",
                    "description": "Last line to return, inclusive (optional)."
                }
            }),
            &["path"],
        ),
        function(
            WRITE_FILE_TOOL,
            "Create or overwrite a UTF-8 text file in the workspace. Parent directories are \
             created as needed.",
            json!({
                "path": {
                    "type": "string",
                    "description": "File path relative to the workspace root."
                },
                "content": {
                    "type": "string",
                    "description": "Complete file contents."
                }
            }),
            &["path", "content"],
        ),
        function(
            EDIT_FILE_TOOL,
            "Replace exact text in a UTF-8 file in the workspace. `old_text` must match the file; \
             if it occurs more than once, include more context or set `replace_all` to true.",
            json!({
                "path": {
                    "type": "string",
                    "description": "File path relative to the workspace root."
                },
                "old_text": {
                    "type": "string",
                    "description": "Exact text to find."
                },
                "new_text": {
                    "type": "string",
                    "description": "Replacement text."
                },
                "replace_all": {
                    "type": "boolean",
                    "description": "Replace every occurrence (default false)."
                }
            }),
            &["path", "old_text", "new_text"],
        ),
        function(
            DELETE_PATH_TOOL,
            "Delete a file or directory in the workspace. Directories require `recursive` true.",
            json!({
                "path": {
                    "type": "string",
                    "description": "Path relative to the workspace root."
                },
                "recursive": {
                    "type": "boolean",
                    "description": "Delete directories and their contents (default false)."
                }
            }),
            &["path"],
        ),
        function(
            MOVE_PATH_TOOL,
            "Move or rename a file or directory inside the workspace.",
            json!({
                "from": {
                    "type": "string",
                    "description": "Existing path relative to the workspace root."
                },
                "to": {
                    "type": "string",
                    "description": "New path relative to the workspace root."
                }
            }),
            &["from", "to"],
        ),
        function(
            GREP_TOOL,
            "Search UTF-8 text files in the workspace for a literal string. Returns \
             `path:line: text` matches. Optional `path` limits the search to a file or directory.",
            json!({
                "pattern": {
                    "type": "string",
                    "description": "Literal text to search for."
                },
                "path": {
                    "type": "string",
                    "description": "File or directory to search (default `.`)."
                },
                "ignore_case": {
                    "type": "boolean",
                    "description": "Case-insensitive search (default false)."
                }
            }),
            &["pattern"],
        ),
        function(
            PRESENT_FILE_TOOL,
            "Present an existing workspace file to the user as a download card. The card is shown \
             inline in the transcript exactly where this tool was called, so it usually appears above \
             your final reply rather than at the bottom. Mention the file in your reply and tell the user \
             where to find it; they can tap the card to save or share it. Returns the file's relative path.",
            json!({
                "path": {
                    "type": "string",
                    "description": "File path relative to the workspace root."
                }
            }),
            &["path"],
        ),
        function(
            LUA_TOOL,
            "Run Lua 5.4 in a sandbox. Either `path` runs a .lua script file from the workspace \
             (write it first with `write_file`), or `source` runs Lua text handed over directly, which \
             needs no file for a one-off edit or check; inline source is named `inline.lua` so errors \
             point at it. Scripts have the `string`, `table`, `math` and `utf8` libraries, `print(...)`, \
             the `ws` table for workspace files, the `image` table for PNG/JPEG pixels (decode, crop, \
             resize in either direction and re-encode), the `docx` table for WordprocessingML (create, \
             Markdown conversion, inspection and direct part editing), the `xlsx` table for \
             spreadsheets, the `pptx` table for 16:9 decks, the `zip` table for any ZIP archive \
             (including unpacking with `h:extract`), and, where the app has its own browser, the \
             `browser` table (`open`, `read`, `links`, `search`, `click`, `type`, `scroll`, `back`, \
             and `shot`, which saves a capture into the workspace so `view_picture` can look at \
             it). A `browser` call waits at most 10 seconds; the page stays loaded between calls. \
             `d:write(name, content)` replaces a part with its full new content, for example \
             `d:write(\"word/document.xml\", (xml:gsub(\"old\", \"new\"))). ` \
             There is no `io`, `os`, `package`, `load`, `loadfile`, `dofile` or `require`. \
             `print(...)` output and a non-nil return value are returned; errors report the script \
             name and line. Optional `args` strings are exposed as `arg[1..]` and `...` inside the \
             script. Run `print(help())` in a script for the full API reference. Execution is limited \
             in time (~20 s) and memory (64 MiB). On Android the library seeds runnable examples in \
             `Scripts/` (`md2docx.lua`, `table_to_xlsx.lua`, `slides_to_pptx.lua`, \
             `archive_roundtrip.lua`, `image_resize.lua`, `browser_shot.lua`); read them with \
             `ws.read` before writing a new script.",
            json!({
                "path": {
                    "type": "string",
                    "description": "Lua script path relative to the workspace root."
                },
                "source": {
                    "type": "string",
                    "description": "Inline Lua source to run instead of a file (named `inline.lua`)."
                },
                "args": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Optional script arguments (default empty)."
                }
            }),
            &[],
        ),
    ];
    if vision {
        functions.push(view_picture_function());
    }
    functions
}

fn view_picture_function() -> Value {
    function(
        VIEW_PICTURE_TOOL,
        "Look at a picture that already exists in the workspace. It is normalised to at most \
             1600 px on the long edge and attached to this result, so you see it in the next step. \
             Pass `x`, `y`, `width` and `height` together to crop a region of the source; a crop shows \
             the same pixels with much higher effective detail, which is how to read small text in a \
             rendered page. PNG and JPEG only. One full page costs roughly 1,000 image tokens, a crop \
             far less, so prefer a crop when you only need a paragraph or a table.",
        json!({
            "path": {
                "type": "string",
                "description": "Picture path relative to the workspace root."
            },
            "x": {
                "type": "integer",
                "description": "Crop origin, in source pixels (optional)."
            },
            "y": {
                "type": "integer",
                "description": "Crop origin, in source pixels (optional)."
            },
            "width": {
                "type": "integer",
                "description": "Crop width, in source pixels (optional)."
            },
            "height": {
                "type": "integer",
                "description": "Crop height, in source pixels (optional)."
            }
        }),
        &["path"],
    )
}

fn function(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "parameters": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        }
    })
}

/// Whether `name` is one of the file/archive/script workspace tools (not `fetch`).
pub fn is_workspace_tool(name: &str) -> bool {
    matches!(
        name,
        LIST_DIRECTORY_TOOL
            | READ_FILE_TOOL
            | WRITE_FILE_TOOL
            | EDIT_FILE_TOOL
            | DELETE_PATH_TOOL
            | MOVE_PATH_TOOL
            | GREP_TOOL
            | PRESENT_FILE_TOOL
            | VIEW_PICTURE_TOOL
            | LUA_TOOL
    )
}

/// Execute one tool call against `workspace`.
#[cfg(test)]
pub fn execute(workspace: &Path, call: &ToolCall) -> ToolResult {
    execute_until(workspace, call, &|| false)
}

/// Execute one tool call against `workspace`, checking `cancelled` in loops so
/// a user stop can end a long listing, search, archive or script operation early.
#[cfg(test)]
pub fn execute_until(
    workspace: &Path,
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
) -> ToolResult {
    execute_capturing(workspace, call, cancelled, &mut Vec::new(), None)
}

/// The turn pipeline's entry point: collects the pictures a call produced so it
/// can store them against the result row it is about to write. `browser` is the
/// front end's own browser, which the Lua sandbox drives when it is present.
pub(crate) fn execute_capturing(
    workspace: &Path,
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
    pictures: &mut Vec<picture::CapturedPicture>,
    browser: Option<&Arc<dyn BrowserHost>>,
) -> ToolResult {
    if call.name.as_str() == tools::TERMINAL_TOOL {
        return tools::execute_workspace_terminal(workspace, call, cancelled);
    }
    execute_with(workspace, false, call, cancelled, pictures, browser)
}

/// Execute against a virtual root whose top-level entries are symlinks to the
/// shared directories (desktop `Restricted` profile), collecting pictures.
pub(crate) fn execute_shared_capturing(
    workspace: &Path,
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
    pictures: &mut Vec<picture::CapturedPicture>,
    browser: Option<&Arc<dyn BrowserHost>>,
) -> ToolResult {
    execute_with(workspace, true, call, cancelled, pictures, browser)
}

fn execute_with(
    workspace: &Path,
    allow_symlinks: bool,
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
    pictures: &mut Vec<picture::CapturedPicture>,
    browser: Option<&Arc<dyn BrowserHost>>,
) -> ToolResult {
    let output = if call.name.as_str() == tools::FETCH_TOOL {
        fetch_workspace(&call.arguments)
    } else if call.name.as_str() == tools::SEARCH_TOOL {
        search_workspace(&call.arguments)
    } else if is_workspace_tool(call.name.as_str()) {
        let ws = match Workspace::new(workspace, allow_symlinks) {
            Ok(ws) => ws,
            Err(message) => {
                return ToolResult {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    output: message,
                };
            }
        };
        match call.name.as_str() {
            LIST_DIRECTORY_TOOL => list_directory(&ws, &call.arguments, cancelled),
            READ_FILE_TOOL => read_file(&ws, &call.arguments),
            WRITE_FILE_TOOL => write_file(&ws, &call.arguments),
            EDIT_FILE_TOOL => edit_file(&ws, &call.arguments),
            DELETE_PATH_TOOL => delete_path(&ws, &call.arguments),
            MOVE_PATH_TOOL => move_path(&ws, &call.arguments),
            GREP_TOOL => grep(&ws, &call.arguments, cancelled),
            PRESENT_FILE_TOOL => present_file(&ws, &call.arguments),
            VIEW_PICTURE_TOOL => view_picture(&ws, call, pictures),
            LUA_TOOL => run_lua(&ws, &call.arguments, cancelled, browser),
            _ => unreachable!("workspace tool list and dispatch disagree"),
        }
    } else {
        unknown_tool(&call.name)
    };
    ToolResult { call_id: call.id.clone(), name: call.name.clone(), output }
}

fn unknown_tool(name: &str) -> String {
    format!(
        "Unknown tool `{name}`; available tools are `{}`, `{LIST_DIRECTORY_TOOL}`, \
         `{READ_FILE_TOOL}`, `{WRITE_FILE_TOOL}`, `{EDIT_FILE_TOOL}`, `{DELETE_PATH_TOOL}`, \
         `{MOVE_PATH_TOOL}`, `{GREP_TOOL}`, `{PRESENT_FILE_TOOL}`, `{VIEW_PICTURE_TOOL}`, \
         `{LUA_TOOL}`, `{}` and `{}`.",
        tools::TERMINAL_TOOL,
        tools::FETCH_TOOL,
        tools::SEARCH_TOOL
    )
}

/// Normalise a workspace picture and queue it for the result row. The file must
/// already exist: the tool never creates pixels, so it cannot be used to smuggle
/// image data that did not come from the user's own workspace.
fn view_picture(
    ws: &Workspace,
    call: &ToolCall,
    pictures: &mut Vec<picture::CapturedPicture>,
) -> String {
    let args = match parse_object(&call.arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let raw_path = match required_string(&args, "path") {
        Ok(path) => path,
        Err(message) => return message,
    };
    let region = match region_argument(&args) {
        Ok(region) => region,
        Err(message) => return message,
    };
    let target = match ws.resolve_existing(&raw_path) {
        Ok(target) => target,
        Err(message) => return message,
    };
    if !target.is_file() {
        return format!("`{raw_path}` is not a file.");
    }
    let bytes = match fs::metadata(&target) {
        Ok(metadata) if metadata.len() > picture::MAX_SOURCE_BYTES => {
            return format!(
                "`{raw_path}` is {} MB; pictures over {} MB are refused.",
                metadata.len() / 1_048_576,
                picture::MAX_SOURCE_BYTES / 1_048_576
            );
        }
        Ok(_) => match fs::read(&target) {
            Ok(bytes) => bytes,
            Err(err) => return format!("Could not read `{raw_path}`: {err}"),
        },
        Err(err) => return format!("Could not read `{raw_path}`: {err}"),
    };
    let normalised = match picture::normalise(&bytes, region, &raw_path) {
        Ok(normalised) => normalised,
        Err(message) => return message,
    };

    let caption = match region {
        Some(region) => format!(
            "{raw_path} (crop {}×{} at {}, {})",
            normalised.width, normalised.height, region.x, region.y
        ),
        None => raw_path.clone(),
    };
    let width = normalised.width;
    let height = normalised.height;
    let kilobytes = normalised.data.len().div_ceil(1024);
    let sha256 = normalised.sha256;
    pictures.push(picture::CapturedPicture {
        caption,
        width,
        height,
        sha256: sha256.clone(),
        data: normalised.data,
    });

    format!(
        "The picture `{raw_path}` follows this result as a {width}×{height} JPEG ({kilobytes} KB, \
         sha256 {}). Look at it before choosing the next step. A `region` crop shows the same \
         pixels at higher effective detail for far fewer image tokens.",
        &sha256[..8]
    )
}

/// The optional crop rectangle. All four bounds or none: a partial rectangle is a
/// mistake worth reporting rather than guessing what was meant.
fn region_argument(args: &Map<String, Value>) -> Result<Option<picture::Region>, String> {
    const KEYS: [&str; 4] = ["x", "y", "width", "height"];
    let present = KEYS.iter().any(|key| args.contains_key(*key));
    if !present {
        return Ok(None);
    }
    let mut bounds = [0u32; 4];
    for (index, key) in KEYS.iter().enumerate() {
        let value = args.get(*key).and_then(Value::as_u64).ok_or_else(|| {
            "Invalid tool arguments: `x`, `y`, `width` and `height` must be given together as \
             positive integers."
                .to_owned()
        })?;
        if value == 0 {
            return Err(format!("Invalid tool arguments: `{key}` must be greater than zero."));
        }
        bounds[index] = value.min(u64::from(u32::MAX)) as u32;
    }
    Ok(Some(picture::Region { x: bounds[0], y: bounds[1], width: bounds[2], height: bounds[3] }))
}

fn fetch_workspace(arguments: &str) -> String {
    let url = match tools::parse_url(arguments) {
        Ok(url) => url,
        Err(message) => return message,
    };
    // reqwest's blocking client starts its own runtime, so keep it off the turn
    // pipeline's tokio worker thread.
    thread::spawn(move || tools::fetch_url_capped(&url, FETCH_OUTPUT_LIMIT))
        .join()
        .unwrap_or_else(|_| "Fetch failed.".to_owned())
}

fn search_workspace(_arguments: &str) -> String {
    // A search needs a real page on the front end; this executor has none.
    tools::search_unavailable()
}

// --- argument helpers ---

fn parse_object(arguments: &str) -> Result<Map<String, Value>, String> {
    let value: Value =
        serde_json::from_str(arguments).map_err(|err| format!("Invalid tool arguments: {err}"))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| "Invalid tool arguments: expected an object.".to_owned())
}

fn required_string(args: &Map<String, Value>, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("Invalid tool arguments: missing `{key}`."))
}

fn optional_string(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn optional_bool(args: &Map<String, Value>, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn optional_usize(args: &Map<String, Value>, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).map(|value| value as usize)
}

fn optional_string_array(args: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = args.get(key) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .ok_or_else(|| format!("Invalid tool arguments: `{key}` must be an array of strings."))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str().ok_or_else(|| {
            format!("Invalid tool arguments: `{key}` must be an array of strings.")
        })?;
        out.push(text.to_owned());
    }
    Ok(out)
}

// --- path helpers ---

#[derive(Clone)]
pub(crate) struct Workspace {
    root: PathBuf,
    allow_symlinks: bool,
}

impl Workspace {
    pub(crate) fn new(workspace: &Path, allow_symlinks: bool) -> Result<Self, String> {
        fs::create_dir_all(workspace)
            .map_err(|err| format!("Could not create the workspace: {err}"))?;
        let root = fs::canonicalize(workspace)
            .map_err(|err| format!("Could not resolve the workspace: {err}"))?;
        Ok(Self { root, allow_symlinks })
    }

    pub(crate) fn resolve_existing(&self, raw: &str) -> Result<PathBuf, String> {
        let relative = normalize_relative(raw)?;
        let target = self.root.join(relative);
        if self.allow_symlinks {
            fs::metadata(&target).map_err(|err| format!("Path `{raw}` not found: {err}"))?;
            return Ok(target);
        }
        let canonical =
            fs::canonicalize(&target).map_err(|err| format!("Path `{raw}` not found: {err}"))?;
        if !canonical.starts_with(&self.root) {
            return Err("Path may not leave the workspace.".to_owned());
        }
        Ok(canonical)
    }

    pub(crate) fn resolve_for_write(&self, raw: &str) -> Result<PathBuf, String> {
        let relative = normalize_relative(raw)?;
        let target = self.root.join(relative);
        if self.allow_symlinks {
            return Ok(target);
        }
        if target.exists() {
            return self.resolve_existing(raw);
        }
        let mut ancestor = target.parent();
        while let Some(path) = ancestor {
            if path.exists() {
                let canonical = fs::canonicalize(path)
                    .map_err(|err| format!("Could not resolve `{}`: {err}", path.display()))?;
                if !canonical.starts_with(&self.root) {
                    return Err("Path may not leave the workspace.".to_owned());
                }
                break;
            }
            ancestor = path.parent();
        }
        Ok(target)
    }

    pub(crate) fn entry_exists(&self, raw: &str) -> Result<bool, String> {
        let relative = normalize_relative(raw)?;
        let target = self.root.join(relative);
        if self.allow_symlinks {
            return Ok(target.exists());
        }
        match fs::canonicalize(&target) {
            Ok(canonical) => Ok(canonical.starts_with(&self.root)),
            Err(_) => Ok(false),
        }
    }

    pub(crate) fn relative_display(&self, path: &Path) -> String {
        relative_display(&self.root, path)
    }
}

fn normalize_relative(raw: &str) -> Result<PathBuf, String> {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        return Err("Paths must be relative to the workspace.".to_owned());
    }
    let mut normalized = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir => return Err("Paths may not contain `..`.".to_owned()),
            Component::RootDir | Component::Prefix(_) => {
                return Err("Paths must be relative to the workspace.".to_owned());
            }
        }
    }
    Ok(normalized)
}

fn relative_display(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let text = relative.to_string_lossy().replace('\\', "/");
    if text.is_empty() { ".".to_owned() } else { text }
}

// --- core operations (shared by the tool wrappers and the Lua extension) ---

pub(crate) struct ListEntry {
    pub(crate) path: String,
    pub(crate) is_dir: bool,
    pub(crate) is_symlink: bool,
    pub(crate) size: u64,
}

pub(crate) struct ListOutcome {
    pub(crate) entries: Vec<ListEntry>,
    pub(crate) truncated: bool,
}

pub(crate) struct GrepMatch {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) text: String,
}

/// Read a UTF-8 file. `Ok(None)` means the file is empty.
pub(crate) fn read_text(
    ws: &Workspace,
    raw: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<Option<String>, String> {
    let target = ws.resolve_existing(raw)?;
    if target.is_dir() {
        return Err(format!("`{raw}` is a directory."));
    }
    let text = fs::read_to_string(&target).map_err(|err| {
        format!(
            "Could not read `{raw}` as UTF-8 text: {err}. Binary files such as .docx can be \
             opened with the `lua` tool's docx API."
        )
    })?;
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(None);
    }
    let start = start_line.unwrap_or(1).max(1);
    let end = end_line.unwrap_or(lines.len()).min(lines.len());
    if start > lines.len() {
        return Err(format!(
            "start_line {start} is past the end of the file ({} lines).",
            lines.len()
        ));
    }
    if end < start {
        return Err(format!("end_line {end} is before start_line {start}."));
    }
    Ok(Some(lines[(start - 1)..end].join("\n")))
}

/// Read a file's raw bytes, optionally a 1-based inclusive byte range.
///
/// This is the read side of `write_bytes`: `read_text` normalizes line endings
/// and trims the final newline, so it cannot hand back the exact bytes that
/// `edit_text` matches against.
pub(crate) fn read_bytes(
    ws: &Workspace,
    raw: &str,
    start: Option<i64>,
    end: Option<i64>,
) -> Result<Vec<u8>, String> {
    let target = ws.resolve_existing(raw)?;
    if target.is_dir() {
        return Err(format!("`{raw}` is a directory."));
    }
    let bytes = fs::read(&target).map_err(|err| format!("Could not read `{raw}`: {err}"))?;
    let first = start.unwrap_or(1).max(1) as usize;
    if first > bytes.len() {
        return Err(format!(
            "start byte {first} is past the end of the file ({} bytes).",
            bytes.len()
        ));
    }
    let last = match end {
        Some(end) if end > 0 => (end as usize).min(bytes.len()),
        Some(end) => return Err(format!("end byte {end} is before start byte {first}.")),
        None => bytes.len(),
    };
    if last < first {
        return Err(format!("end byte {last} is before start byte {first}."));
    }
    Ok(bytes[first - 1..last].to_vec())
}

/// Write a UTF-8 file and return the number of bytes written.
pub(crate) fn write_text(ws: &Workspace, raw: &str, content: &str) -> Result<usize, String> {
    write_bytes(ws, raw, content.as_bytes())
}

/// Write raw bytes (images, extracted parts) and return the byte count.
pub(crate) fn write_bytes(ws: &Workspace, raw: &str, content: &[u8]) -> Result<usize, String> {
    let target = ws.resolve_for_write(raw)?;
    if target.exists() && target.is_dir() {
        return Err(format!("`{raw}` is a directory."));
    }
    if let Some(parent) = target.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return Err(format!("Could not create parent directories for `{raw}`: {err}"));
        }
    }
    if let Err(err) = fs::write(&target, content) {
        return Err(format!("Could not write `{raw}`: {err}"));
    }
    Ok(content.len())
}

/// Replace exact text in a UTF-8 file and return the number of replacements.
pub(crate) fn edit_text(
    ws: &Workspace,
    raw: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> Result<usize, String> {
    if old_text.is_empty() {
        return Err("`old_text` must not be empty.".to_owned());
    }
    let target = ws.resolve_existing(raw)?;
    if target.is_dir() {
        return Err(format!("`{raw}` is a directory."));
    }
    let text = fs::read_to_string(&target)
        .map_err(|err| format!("Could not read `{raw}` as UTF-8 text: {err}"))?;
    let count = text.matches(old_text).count();
    if count == 0 {
        return Err(format!("`old_text` was not found in `{raw}`."));
    }
    if count > 1 && !replace_all {
        return Err(format!(
            "`old_text` occurs {count} times in `{raw}`; include more context or set \
             `replace_all` to true."
        ));
    }
    let updated = if replace_all {
        text.replace(old_text, new_text)
    } else {
        text.replacen(old_text, new_text, 1)
    };
    if let Err(err) = fs::write(&target, updated.as_bytes()) {
        return Err(format!("Could not write `{raw}`: {err}"));
    }
    Ok(if replace_all { count } else { 1 })
}

/// List a workspace directory, with the same caps as the `list_directory` tool.
pub(crate) fn list_entries(
    ws: &Workspace,
    raw: &str,
    recursive: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<ListOutcome, String> {
    let target = ws.resolve_existing(raw)?;
    if !target.is_dir() {
        return Err(format!("`{raw}` is not a directory."));
    }
    let mut outcome = ListOutcome { entries: Vec::new(), truncated: false };
    collect_entries(ws, &target, recursive, &mut outcome, cancelled)?;
    Ok(outcome)
}

fn collect_entries(
    ws: &Workspace,
    dir: &Path,
    recursive: bool,
    out: &mut ListOutcome,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|err| format!("Could not read `{}`: {err}", ws.relative_display(dir)))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if cancelled() {
            return Err(STOPPED.to_owned());
        }
        if out.entries.len() >= MAX_LIST_ENTRIES {
            out.truncated = true;
            return Ok(());
        }
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|err| format!("Could not inspect `{}`: {err}", ws.relative_display(&path)))?;
        let display = ws.relative_display(&path);
        let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        if file_type.is_dir() {
            out.entries.push(ListEntry { path: display, is_dir: true, is_symlink: false, size });
            if recursive {
                collect_entries(ws, &path, true, out, cancelled)?;
                if out.truncated {
                    return Ok(());
                }
            }
        } else if file_type.is_symlink() {
            out.entries.push(ListEntry { path: display, is_dir: false, is_symlink: true, size: 0 });
        } else {
            out.entries.push(ListEntry { path: display, is_dir: false, is_symlink: false, size });
        }
    }
    Ok(())
}

/// Find literal `pattern` matches in workspace text files.
pub(crate) fn grep_matches(
    ws: &Workspace,
    pattern: &str,
    raw: Option<&str>,
    ignore_case: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<GrepMatch>, String> {
    if pattern.is_empty() {
        return Err("`pattern` must not be empty.".to_owned());
    }
    let raw = raw.unwrap_or(".");
    let target = ws.resolve_existing(raw)?;
    let needle = if ignore_case { pattern.to_lowercase() } else { pattern.to_owned() };
    let mut matches = Vec::new();
    if target.is_file() {
        grep_file(ws, &target, &needle, ignore_case, &mut matches, cancelled)?;
    } else {
        let mut files = Vec::new();
        walk_files(ws, &target, true, cancelled, &mut files)?;
        for file in files {
            if matches.len() >= MAX_GREP_MATCHES {
                break;
            }
            if cancelled() {
                return Err(STOPPED.to_owned());
            }
            grep_file(ws, &file, &needle, ignore_case, &mut matches, cancelled)?;
        }
    }
    if cancelled() {
        return Err(STOPPED.to_owned());
    }
    Ok(matches)
}

fn grep_file(
    ws: &Workspace,
    path: &Path,
    needle: &str,
    ignore_case: bool,
    matches: &mut Vec<GrepMatch>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return Ok(()),
    };
    if metadata.len() > MAX_GREP_FILE_BYTES {
        return Ok(());
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(()),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(());
    };
    let display = ws.relative_display(path);
    for (index, line) in text.lines().enumerate() {
        if cancelled() {
            return Err(STOPPED.to_owned());
        }
        let haystack = if ignore_case { line.to_lowercase() } else { line.to_owned() };
        if !haystack.contains(needle) {
            continue;
        }
        let trimmed = line.trim();
        let clipped: String = if trimmed.chars().count() > 200 {
            format!("{}…", trimmed.chars().take(200).collect::<String>())
        } else {
            trimmed.to_owned()
        };
        matches.push(GrepMatch { path: display.clone(), line: index + 1, text: clipped });
        if matches.len() >= MAX_GREP_MATCHES {
            return Ok(());
        }
    }
    Ok(())
}

fn walk_files(
    ws: &Workspace,
    dir: &Path,
    recursive: bool,
    cancelled: &dyn Fn() -> bool,
    out: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|err| format!("Could not read `{}`: {err}", ws.relative_display(dir)))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if cancelled() {
            return Err(STOPPED.to_owned());
        }
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|err| format!("Could not inspect `{}`: {err}", ws.relative_display(&path)))?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if recursive {
                walk_files(ws, &path, true, cancelled, out)?;
            }
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

pub(crate) fn delete_entry(ws: &Workspace, raw: &str, recursive: bool) -> Result<(), String> {
    let target = ws.resolve_existing(raw)?;
    if target == ws.root {
        return Err("Refusing to delete the workspace root.".to_owned());
    }
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(err) => return Err(format!("Could not inspect `{raw}`: {err}")),
    };
    if metadata.file_type().is_symlink() {
        if let Err(err) = fs::remove_file(&target) {
            return Err(format!("Could not delete `{raw}`: {err}"));
        }
    } else if metadata.is_dir() {
        if !recursive {
            return Err(format!("`{raw}` is a directory; set `recursive` to true."));
        }
        if let Err(err) = fs::remove_dir_all(&target) {
            return Err(format!("Could not delete `{raw}`: {err}"));
        }
    } else if let Err(err) = fs::remove_file(&target) {
        return Err(format!("Could not delete `{raw}`: {err}"));
    }
    Ok(())
}

pub(crate) fn move_entry(ws: &Workspace, from_raw: &str, to_raw: &str) -> Result<(), String> {
    let from = ws.resolve_existing(from_raw)?;
    if from == ws.root {
        return Err("Refusing to move the workspace root.".to_owned());
    }
    let to = ws.resolve_for_write(to_raw)?;
    if to == ws.root {
        return Err("Refusing to move onto the workspace root.".to_owned());
    }
    if to.exists() {
        return Err(format!("Destination `{to_raw}` already exists."));
    }
    if let Some(parent) = to.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return Err(format!("Could not create parent directories for `{to_raw}`: {err}"));
        }
    }
    if let Err(err) = fs::rename(&from, &to) {
        return Err(format!("Could not move `{from_raw}` to `{to_raw}`: {err}"));
    }
    Ok(())
}

pub(crate) fn present_path(ws: &Workspace, raw: &str) -> Result<String, String> {
    let target = ws.resolve_existing(raw)?;
    if target.is_dir() {
        return Err(format!("`{raw}` is a directory; only files can be presented."));
    }
    Ok(ws.relative_display(&target))
}

// --- tool wrappers ---

fn present_file(ws: &Workspace, arguments: &str) -> String {
    let result = (|| -> Result<String, String> {
        let args = parse_object(arguments)?;
        let raw = required_string(&args, "path")?;
        present_path(ws, &raw)
    })();
    match result {
        Ok(path) => path,
        Err(message) => format!("Error: {message}"),
    }
}

fn list_directory(ws: &Workspace, arguments: &str, cancelled: &dyn Fn() -> bool) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let raw = optional_string(&args, "path").unwrap_or_else(|| ".".to_owned());
    let recursive = optional_bool(&args, "recursive", false);
    let outcome = match list_entries(ws, &raw, recursive, cancelled) {
        Ok(outcome) => outcome,
        Err(message) => return message,
    };
    if outcome.entries.is_empty() && !outcome.truncated {
        return "[empty directory]".to_owned();
    }
    let mut lines = Vec::new();
    for entry in &outcome.entries {
        if entry.is_dir {
            lines.push(format!("{}/", entry.path));
        } else if entry.is_symlink {
            lines.push(format!("{}@", entry.path));
        } else {
            lines.push(format!("{} ({} bytes)", entry.path, entry.size));
        }
    }
    if outcome.truncated {
        lines.push("[... more entries omitted ...]".to_owned());
    }
    tools::cap_output(lines.join("\n"), OUTPUT_LIMIT)
}

fn read_file(ws: &Workspace, arguments: &str) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let raw = match required_string(&args, "path") {
        Ok(raw) => raw,
        Err(message) => return message,
    };
    let start = optional_usize(&args, "start_line");
    let end = optional_usize(&args, "end_line");
    match read_text(ws, &raw, start, end) {
        Ok(Some(text)) => tools::cap_output(text, OUTPUT_LIMIT),
        Ok(None) => "[empty file]".to_owned(),
        Err(message) => message,
    }
}

fn write_file(ws: &Workspace, arguments: &str) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let raw = match required_string(&args, "path") {
        Ok(raw) => raw,
        Err(message) => return message,
    };
    let content = match required_string(&args, "content") {
        Ok(content) => content,
        Err(message) => return message,
    };
    match write_text(ws, &raw, &content) {
        Ok(bytes) => format!("Wrote `{raw}` ({bytes} bytes)."),
        Err(message) => message,
    }
}

fn edit_file(ws: &Workspace, arguments: &str) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let raw = match required_string(&args, "path") {
        Ok(raw) => raw,
        Err(message) => return message,
    };
    let old_text = match required_string(&args, "old_text") {
        Ok(text) => text,
        Err(message) => return message,
    };
    let new_text = match required_string(&args, "new_text") {
        Ok(text) => text,
        Err(message) => return message,
    };
    let replace_all = optional_bool(&args, "replace_all", false);
    match edit_text(ws, &raw, &old_text, &new_text, replace_all) {
        Ok(replaced) => {
            format!(
                "Edited `{raw}` ({replaced} replacement{}).",
                if replaced == 1 { "" } else { "s" }
            )
        }
        Err(message) => message,
    }
}

fn delete_path(ws: &Workspace, arguments: &str) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let raw = match required_string(&args, "path") {
        Ok(raw) => raw,
        Err(message) => return message,
    };
    let recursive = optional_bool(&args, "recursive", false);
    match delete_entry(ws, &raw, recursive) {
        Ok(()) => format!("Deleted `{raw}`."),
        Err(message) => message,
    }
}

fn move_path(ws: &Workspace, arguments: &str) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let from_raw = match required_string(&args, "from") {
        Ok(raw) => raw,
        Err(message) => return message,
    };
    let to_raw = match required_string(&args, "to") {
        Ok(raw) => raw,
        Err(message) => return message,
    };
    match move_entry(ws, &from_raw, &to_raw) {
        Ok(()) => format!("Moved `{from_raw}` to `{to_raw}`."),
        Err(message) => message,
    }
}

fn grep(ws: &Workspace, arguments: &str, cancelled: &dyn Fn() -> bool) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let pattern = match required_string(&args, "pattern") {
        Ok(pattern) => pattern,
        Err(message) => return message,
    };
    let raw = optional_string(&args, "path");
    let ignore_case = optional_bool(&args, "ignore_case", false);
    let matches = match grep_matches(ws, &pattern, raw.as_deref(), ignore_case, cancelled) {
        Ok(matches) => matches,
        Err(message) => return message,
    };
    if matches.is_empty() {
        format!("No matches for `{pattern}`.")
    } else {
        let lines: Vec<String> = matches
            .iter()
            .map(|found| format!("{}:{}: {}", found.path, found.line, found.text))
            .collect();
        tools::cap_output(lines.join("\n"), OUTPUT_LIMIT)
    }
}

fn run_lua(
    ws: &Workspace,
    arguments: &str,
    cancelled: &dyn Fn() -> bool,
    browser: Option<&Arc<dyn BrowserHost>>,
) -> String {
    let args = match parse_object(arguments) {
        Ok(args) => args,
        Err(message) => return message,
    };
    let script_args = match optional_string_array(&args, "args") {
        Ok(script_args) => script_args,
        Err(message) => return message,
    };
    match (optional_string(&args, "path"), optional_string(&args, "source")) {
        (Some(path), None) => lua::run(ws, &path, &script_args, cancelled, browser),
        (None, Some(source)) => lua::run_inline(ws, &source, &script_args, cancelled, browser),
        (Some(_), Some(_)) => {
            "Invalid tool arguments: give either `path` or `source`, not both.".to_owned()
        }
        (None, None) => {
            "Invalid tool arguments: give `path` (a .lua file in the workspace) or `source` \
             (inline Lua text)."
                .to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("feline-workspace-{tag}-{stamp}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn call(name: &str, arguments: &str) -> ToolCall {
        ToolCall { id: "call".to_owned(), name: name.to_owned(), arguments: arguments.to_owned() }
    }

    fn run(dir: &Path, name: &str, arguments: &str) -> String {
        execute(dir, &call(name, arguments)).output
    }

    #[test]
    fn workspace_tools_are_native_and_include_lua() {
        for profile in [Profile::Automatic, Profile::Restricted] {
            for api in [ApiKind::Responses, ApiKind::ChatCompletions] {
                let defined = tool_definitions(api, profile, false);
                let names: Vec<&str> = defined
                    .iter()
                    .map(|tool| match api {
                        ApiKind::Responses => tool["name"].as_str().unwrap_or_default(),
                        ApiKind::ChatCompletions => {
                            tool["function"]["name"].as_str().unwrap_or_default()
                        }
                    })
                    .collect();
                for expected in [
                    LIST_DIRECTORY_TOOL,
                    READ_FILE_TOOL,
                    WRITE_FILE_TOOL,
                    EDIT_FILE_TOOL,
                    DELETE_PATH_TOOL,
                    MOVE_PATH_TOOL,
                    GREP_TOOL,
                    PRESENT_FILE_TOOL,
                    LUA_TOOL,
                    tools::FETCH_TOOL,
                    tools::SEARCH_TOOL,
                ] {
                    assert!(names.contains(&expected), "missing {expected}: {names:?}");
                }
                assert!(!names.contains(&"run_command"), "{names:?}");
            }
        }
        assert!(tool_definitions(ApiKind::Responses, Profile::Minimal, true).is_empty());
    }

    #[test]
    fn the_picture_inspector_is_only_offered_with_vision() {
        // Compare the offered names, not the raw JSON: the `lua` description names the inspector
        // too, and that mention is not an offer.
        let names = |tools: &[Value]| -> Vec<String> {
            tools
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        };
        let without = names(&tool_definitions(ApiKind::Responses, Profile::Automatic, false));
        assert!(!without.iter().any(|name| name == VIEW_PICTURE_TOOL), "{without:?}");
        let with = names(&tool_definitions(ApiKind::Responses, Profile::Automatic, true));
        assert!(with.iter().any(|name| name == VIEW_PICTURE_TOOL), "{with:?}");
    }

    #[test]
    fn write_read_edit_list_grep_move_delete_work() {
        let dir = temp_dir("files");
        let wrote = run(
            &dir,
            WRITE_FILE_TOOL,
            r#"{"path":"docs/a.txt","content":"hello world\nsecond line\n"}"#,
        );
        assert!(wrote.contains("Wrote"), "{wrote}");

        let read = run(&dir, READ_FILE_TOOL, r#"{"path":"docs/a.txt"}"#);
        assert_eq!(read, "hello world\nsecond line");

        let ranged =
            run(&dir, READ_FILE_TOOL, r#"{"path":"docs/a.txt","start_line":2,"end_line":2}"#);
        assert_eq!(ranged, "second line");

        let edited = run(
            &dir,
            EDIT_FILE_TOOL,
            r#"{"path":"docs/a.txt","old_text":"second","new_text":"next"}"#,
        );
        assert!(edited.contains("1 replacement"), "{edited}");
        let read = run(&dir, READ_FILE_TOOL, r#"{"path":"docs/a.txt"}"#);
        assert_eq!(read, "hello world\nnext line");

        let ambiguous =
            run(&dir, EDIT_FILE_TOOL, r#"{"path":"docs/a.txt","old_text":"l","new_text":"L"}"#);
        assert!(ambiguous.contains("occurs"), "{ambiguous}");

        let listed = run(&dir, LIST_DIRECTORY_TOOL, r#"{"path":".","recursive":true}"#);
        assert!(listed.contains("docs/"), "{listed}");
        assert!(listed.contains("docs/a.txt"), "{listed}");

        let found = run(&dir, GREP_TOOL, r#"{"pattern":"next","path":"docs"}"#);
        assert!(found.contains("docs/a.txt:2: next line"), "{found}");
        let none = run(&dir, GREP_TOOL, r#"{"pattern":"missing"}"#);
        assert!(none.contains("No matches"), "{none}");

        let moved = run(&dir, MOVE_PATH_TOOL, r#"{"from":"docs/a.txt","to":"docs/b.txt"}"#);
        assert!(moved.contains("Moved"), "{moved}");
        assert!(!dir.join("docs/a.txt").exists());
        assert!(dir.join("docs/b.txt").exists());

        let refused = run(&dir, DELETE_PATH_TOOL, r#"{"path":"docs"}"#);
        assert!(refused.contains("recursive"), "{refused}");
        let deleted = run(&dir, DELETE_PATH_TOOL, r#"{"path":"docs","recursive":true}"#);
        assert!(deleted.contains("Deleted"), "{deleted}");
        assert!(!dir.join("docs").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_cannot_escape_the_workspace() {
        let dir = temp_dir("escape");
        let parent = run(&dir, READ_FILE_TOOL, r#"{"path":"../secret"}"#);
        assert!(parent.contains("may not contain"), "{parent}");
        let absolute = run(&dir, WRITE_FILE_TOOL, r#"{"path":"/etc/passwd","content":"x"}"#);
        assert!(absolute.contains("relative"), "{absolute}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn present_file_returns_the_relative_path() {
        let dir = temp_dir("present");
        run(&dir, WRITE_FILE_TOOL, r#"{"path":"docs/a.txt","content":"x"}"#);
        let presented = run(&dir, PRESENT_FILE_TOOL, r#"{"path":"docs/a.txt"}"#);
        assert_eq!(presented, "docs/a.txt");
        let missing = run(&dir, PRESENT_FILE_TOOL, r#"{"path":"missing.txt"}"#);
        assert!(missing.starts_with("Error:"), "{missing}");
        let directory = run(&dir, PRESENT_FILE_TOOL, r#"{"path":"docs"}"#);
        assert!(directory.starts_with("Error:"), "{directory}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_fetch_refuses_other_schemes_and_bad_arguments() {
        let cases = [
            (r#"{"url":"file:///etc/passwd"}"#, "Unsupported URL scheme"),
            (r#"{"url":"not a url"}"#, "Invalid URL"),
            (r#"{}"#, "missing `url`"),
            ("nonsense", "Invalid tool arguments"),
        ];
        for (arguments, expected) in cases {
            let result = execute(Path::new("/tmp"), &call(tools::FETCH_TOOL, arguments));
            assert!(result.output.contains(expected), "{arguments} -> {}", result.output);
        }
    }
}
