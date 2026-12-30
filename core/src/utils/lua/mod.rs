//! Sandboxed Lua 5.4 extension for the workspace tools.
//!
//! Scripts are workspace files. They run on a fresh embedded Lua state with no
//! filesystem, process or module access of their own; everything they can touch
//! goes through the host tables (`ws` files, `docx`/`xlsx`/`pptx` documents and
//! `zip` archives), which reuse the guarded operations in `workspace.rs`. The
//! reference for those tables is available to scripts at runtime via `help()`.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use mlua::{
    HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Table, UserData, UserDataMethods, Value,
    VmState,
};

use crate::api::model::BrowserHost;
use crate::utils::tools;
use crate::utils::workspace::{self, OUTPUT_LIMIT, STOPPED, Workspace};

mod body;
mod browser;
mod budget;
mod clock;
mod container;
mod docx;
mod extract;
mod image;
mod markdown;
mod metrics;
mod net;
mod pixels;
mod presentation;
mod references;
mod spreadsheet;
mod xml;

#[cfg(not(test))]
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
#[cfg(test)]
const MEMORY_LIMIT: usize = 4 * 1024 * 1024;

#[cfg(not(test))]
const TIME_LIMIT: Duration = Duration::from_secs(20);
#[cfg(test)]
const TIME_LIMIT: Duration = Duration::from_millis(500);

/// How long a script may spend inside browser calls, which is separate from the
/// script's own time: a page load is slow, but a script cannot keep loading pages
/// forever.
#[cfg(not(test))]
const BROWSER_TIME_LIMIT: Duration = Duration::from_secs(90);
#[cfg(test)]
const BROWSER_TIME_LIMIT: Duration = Duration::from_millis(1500);

const INSTRUCTION_HOOK_INTERVAL: u32 = 10_000;
const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;

/// The chunk name inline source is compiled under, so `arg[0]` and tracebacks
/// still say where a line came from.
const INLINE_NAME: &str = "inline.lua";

pub(crate) fn run(
    ws: &Workspace,
    script_raw: &str,
    args: &[String],
    cancelled: &dyn Fn() -> bool,
    host: Option<&Arc<dyn BrowserHost>>,
) -> String {
    report(
        read_script(ws, script_raw)
            .and_then(|source| run_source(ws, script_raw, &source, args, cancelled, host)),
    )
}

/// Run Lua handed over as text instead of a workspace file. The chunk is named
/// `inline.lua`, which is also its `arg[0]`.
pub(crate) fn run_inline(
    ws: &Workspace,
    source: &str,
    args: &[String],
    cancelled: &dyn Fn() -> bool,
    host: Option<&Arc<dyn BrowserHost>>,
) -> String {
    let outcome = check_size(source.len() as u64, INLINE_NAME)
        .and_then(|()| run_source(ws, INLINE_NAME, source, args, cancelled, host));
    report(outcome)
}

/// A run that did not finish: the output already printed, then the reason.
struct Failure {
    output: String,
    message: String,
}

impl Failure {
    fn new(message: impl Into<String>) -> Self {
        Self { output: String::new(), message: message.into() }
    }

    fn after(output: &Output, message: impl Into<String>) -> Self {
        Self { output: output.buffer.clone(), message: message.into() }
    }
}

/// Turn a run into the tool's result text: output capped, a stop kept apart
/// from an error, and work that succeeded before a failure still reported.
fn report(outcome: Result<String, Failure>) -> String {
    match outcome {
        Ok(output) => {
            let output = output.trim_end_matches('\n').to_owned();
            if output.is_empty() {
                "[no output]".to_owned()
            } else {
                tools::cap_output(output, OUTPUT_LIMIT)
            }
        }
        Err(Failure { message, .. }) if message == STOPPED => STOPPED.to_owned(),
        Err(Failure { output, message }) => {
            let mut text = String::new();
            let printed = output.trim_end_matches('\n');
            if !printed.is_empty() {
                text.push_str(printed);
                text.push_str("\n\n");
            }
            text.push_str("Error: ");
            text.push_str(&message);
            tools::cap_output(text, OUTPUT_LIMIT)
        }
    }
}

/// Resolve a script path inside the workspace and read it as UTF-8 source.
fn read_script(ws: &Workspace, script_raw: &str) -> Result<String, Failure> {
    let target = ws.resolve_existing(script_raw).map_err(Failure::new)?;
    if target.is_dir() {
        return Err(Failure::new(format!("`{script_raw}` is a directory.")));
    }
    let metadata = fs::metadata(&target)
        .map_err(|err| Failure::new(format!("Could not inspect `{script_raw}`: {err}")))?;
    check_size(metadata.len(), script_raw)?;
    fs::read_to_string(&target).map_err(|err| {
        Failure::new(format!("Could not read `{script_raw}` as UTF-8 Lua source: {err}"))
    })
}

fn check_size(bytes: u64, name: &str) -> Result<(), Failure> {
    if bytes > MAX_SCRIPT_BYTES {
        return Err(Failure::new(format!("`{name}` is larger than {MAX_SCRIPT_BYTES} bytes.")));
    }
    Ok(())
}

fn run_source(
    ws: &Workspace,
    script_raw: &str,
    source: &str,
    args: &[String],
    cancelled: &dyn Fn() -> bool,
    host: Option<&Arc<dyn BrowserHost>>,
) -> Result<String, Failure> {
    // The Lua state, its host closures, userdata and hook are all created and
    // dropped inside this call, so none of them can outlive the borrow of
    // `cancelled` in the caller.
    // SAFETY: the lifetime-erased reference never escapes `run_source`.
    let cancelled: &'static dyn Fn() -> bool = unsafe { std::mem::transmute(cancelled) };

    let lua = Lua::new_with(
        StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8,
        LuaOptions::default(),
    )
    .map_err(|err| Failure::new(format!("Could not start Lua: {err}")))?;
    lua.set_memory_limit(MEMORY_LIMIT)
        .map_err(|err| Failure::new(format!("Could not set the Lua memory limit: {err}")))?;

    let output = Rc::new(RefCell::new(Output::default()));
    let abort: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let budget = Rc::new(budget::Budget::new(TIME_LIMIT, BROWSER_TIME_LIMIT));
    install_globals(&lua, ws, script_raw, args, cancelled, &abort, &output, host, &budget)
        .map_err(|err| Failure::new(format!("Could not prepare Lua: {err}")))?;

    let abort_for_hook = Rc::clone(&abort);
    let budget_for_hook = Rc::clone(&budget);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(INSTRUCTION_HOOK_INTERVAL),
        move |_lua, _debug| {
            if cancelled() {
                *abort_for_hook.borrow_mut() = Some("stopped".to_owned());
                return Err(mlua::Error::runtime("stopped"));
            }
            if budget_for_hook.expired() {
                *abort_for_hook.borrow_mut() =
                    Some("Lua script exceeded the time limit".to_owned());
                return Err(mlua::Error::runtime("Lua script exceeded the time limit"));
            }
            Ok(VmState::Continue)
        },
    )
    .map_err(|err| Failure::new(format!("Could not install the Lua hook: {err}")))?;

    let mut call_values = Vec::with_capacity(args.len());
    for argument in args {
        call_values.push(Value::String(lua.create_string(argument.as_str()).map_err(|err| {
            Failure::new(format!("Could not pass script arguments to Lua: {err}"))
        })?));
    }
    let values = match lua
        .load(source)
        .set_name(format!("@{script_raw}"))
        .call::<MultiValue>(MultiValue::from_vec(call_values))
    {
        Ok(values) => values,
        Err(err) => {
            if cancelled() {
                return Err(Failure::new(STOPPED));
            }
            return Err(Failure::after(&output.borrow(), err.to_string()));
        }
    };

    let mut text = output.borrow().buffer.clone();
    let mut dropped = output.borrow().dropped;
    for value in &values {
        if matches!(value, Value::Nil) {
            continue;
        }
        if !text.is_empty() {
            push_capped(&mut text, &mut dropped, "\n");
        }
        let rendered = format_value(value, 0);
        push_capped(&mut text, &mut dropped, &rendered);
    }
    if dropped > 0 {
        text = tools::cap_with_marker(&text, dropped, OUTPUT_LIMIT);
    }
    Ok(text)
}

fn install_globals(
    lua: &Lua,
    ws: &Workspace,
    script_raw: &str,
    args: &[String],
    cancelled: &'static dyn Fn() -> bool,
    abort: &Rc<RefCell<Option<String>>>,
    output: &Rc<RefCell<Output>>,
    host: Option<&Arc<dyn BrowserHost>>,
    budget: &Rc<budget::Budget>,
) -> mlua::Result<()> {
    let globals = lua.globals();

    install_pcall_wrappers(lua, &globals, abort)?;

    for name in ["load", "loadfile", "dofile"] {
        globals.set(name, Value::Nil)?;
    }
    globals.set(
        "require",
        lua.create_function(|_, _args: MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::runtime("`require` is not available in this sandbox."))
        })?,
    )?;
    for name in ["io", "os", "package", "debug"] {
        globals.set(name, sandbox_stub(lua, name)?)?;
    }

    let print = {
        let output = Rc::clone(output);
        lua.create_function(move |_, args: MultiValue| -> mlua::Result<()> {
            let mut output = output.borrow_mut();
            for (index, value) in args.iter().enumerate() {
                if index > 0 {
                    output.push("\t");
                }
                output.push_value(value);
            }
            output.push("\n");
            Ok(())
        })?
    };
    globals.set("print", print)?;

    globals.set(
        "help",
        lua.create_function(|_, section: Option<String>| -> mlua::Result<String> {
            references::help_text(section.as_deref()).map_err(host_error)
        })?,
    )?;

    install_clock(lua, &globals)?;

    net::install(lua, &globals, ws, cancelled, budget)?;
    browser::install(lua, &globals, ws, host, cancelled, budget)?;

    let arg_table = lua.create_table()?;
    arg_table.set(0, script_raw)?;
    for (index, value) in args.iter().enumerate() {
        arg_table.set((index + 1) as i64, value.as_str())?;
    }
    globals.set("arg", arg_table)?;

    let ws_table = lua.create_table()?;

    let ws_read = Workspace::clone(ws);
    ws_table.set(
        "read",
        lua.create_function(
            move |_,
                  (path, start_line, end_line): (String, Option<usize>, Option<usize>)|
                  -> mlua::Result<String> {
                workspace::read_text(&ws_read, &path, start_line, end_line)
                    .map(|text| text.unwrap_or_default())
                    .map_err(host_error)
            },
        )?,
    )?;

    let ws_read_bytes = Workspace::clone(ws);
    ws_table.set(
        "read_bytes",
        lua.create_function(move |lua, (path, start, end): (String, Option<i64>, Option<i64>)| {
            let bytes =
                workspace::read_bytes(&ws_read_bytes, &path, start, end).map_err(host_error)?;
            lua.create_string(bytes)
        })?,
    )?;

    let ws_write = Workspace::clone(ws);
    ws_table.set(
        "write",
        lua.create_function(move |_, (path, content): (String, String)| -> mlua::Result<bool> {
            workspace::write_text(&ws_write, &path, &content).map_err(host_error)?;
            Ok(true)
        })?,
    )?;

    let ws_write_bytes = Workspace::clone(ws);
    ws_table.set(
        "write_bytes",
        lua.create_function(
            move |_, (path, content): (String, mlua::LuaString)| -> mlua::Result<usize> {
                workspace::write_bytes(&ws_write_bytes, &path, &content.as_bytes())
                    .map_err(host_error)
            },
        )?,
    )?;

    let ws_edit = Workspace::clone(ws);
    ws_table.set(
        "edit",
        lua.create_function(
            move |_,
                  (path, old_text, new_text, replace_all): (
                String,
                String,
                String,
                Option<bool>,
            )|
                  -> mlua::Result<usize> {
                workspace::edit_text(
                    &ws_edit,
                    &path,
                    &old_text,
                    &new_text,
                    replace_all.unwrap_or(false),
                )
                .map_err(host_error)
            },
        )?,
    )?;

    let ws_list = Workspace::clone(ws);
    ws_table.set(
        "list",
        lua.create_function(
            move |lua,
                  (path, recursive): (Option<String>, Option<bool>)|
                  -> mlua::Result<(Table, bool)> {
                let raw = path.as_deref().unwrap_or(".");
                let outcome =
                    workspace::list_entries(&ws_list, raw, recursive.unwrap_or(false), cancelled)
                        .map_err(host_error)?;
                let table = lua.create_table()?;
                for (index, entry) in outcome.entries.iter().enumerate() {
                    let item = lua.create_table()?;
                    item.set("path", entry.path.as_str())?;
                    item.set("dir", entry.is_dir)?;
                    item.set("symlink", entry.is_symlink)?;
                    item.set("size", entry.size)?;
                    table.set((index + 1) as i64, item)?;
                }
                Ok((table, outcome.truncated))
            },
        )?,
    )?;

    let ws_grep = Workspace::clone(ws);
    ws_table.set(
        "grep",
        lua.create_function(
            move |lua,
                  (pattern, path, ignore_case): (String, Option<String>, Option<bool>)|
                  -> mlua::Result<Table> {
                let matches = workspace::grep_matches(
                    &ws_grep,
                    &pattern,
                    path.as_deref(),
                    ignore_case.unwrap_or(false),
                    cancelled,
                )
                .map_err(host_error)?;
                let table = lua.create_table()?;
                for (index, found) in matches.iter().enumerate() {
                    let item = lua.create_table()?;
                    item.set("path", found.path.as_str())?;
                    item.set("line", found.line)?;
                    item.set("text", found.text.as_str())?;
                    table.set((index + 1) as i64, item)?;
                }
                Ok(table)
            },
        )?,
    )?;

    let ws_delete = Workspace::clone(ws);
    ws_table.set(
        "delete",
        lua.create_function(
            move |_, (path, recursive): (String, Option<bool>)| -> mlua::Result<bool> {
                workspace::delete_entry(&ws_delete, &path, recursive.unwrap_or(false))
                    .map_err(host_error)?;
                Ok(true)
            },
        )?,
    )?;

    let ws_move = Workspace::clone(ws);
    ws_table.set(
        "move",
        lua.create_function(move |_, (from, to): (String, String)| -> mlua::Result<bool> {
            workspace::move_entry(&ws_move, &from, &to).map_err(host_error)?;
            Ok(true)
        })?,
    )?;

    let ws_exists = Workspace::clone(ws);
    ws_table.set(
        "exists",
        lua.create_function(move |_, path: String| -> mlua::Result<bool> {
            ws_exists.entry_exists(&path).map_err(host_error)
        })?,
    )?;

    globals.set("ws", ws_table)?;

    pixels::install(lua, &globals, ws)?;

    let docx_table = lua.create_table()?;
    docx_table.set(
        "measure",
        lua.create_function(
            |_,
             (text, size, width): (String, f64, Option<f64>)|
             -> mlua::Result<(f64, Option<u32>)> {
                let points = metrics::width_points(&text, size);
                let lines = width.map(|width| metrics::wrap_lines(&text, width, size));
                Ok((points, lines))
            },
        )?,
    )?;
    let ws_docx = Workspace::clone(ws);
    docx_table.set(
        "open",
        lua.create_function(move |_, path: String| -> mlua::Result<DocxHandle> {
            let document = docx::Docx::open(&ws_docx, &path).map_err(host_error)?;
            Ok(DocxHandle { document: RefCell::new(document) })
        })?,
    )?;
    let ws_docx_create = Workspace::clone(ws);
    docx_table.set(
        "create",
        lua.create_function(
            move |_, (path, text): (String, Option<String>)| -> mlua::Result<DocxHandle> {
                let document = docx::Docx::create(&ws_docx_create, &path, text.as_deref())
                    .map_err(host_error)?;
                Ok(DocxHandle { document: RefCell::new(document) })
            },
        )?,
    )?;
    let ws_docx_markdown = Workspace::clone(ws);
    docx_table.set(
        "from_markdown",
        lua.create_function(
            move |_, (path, markdown_text): (String, String)| -> mlua::Result<DocxHandle> {
                let document = docx::Docx::from_markdown(&ws_docx_markdown, &path, &markdown_text)
                    .map_err(host_error)?;
                Ok(DocxHandle { document: RefCell::new(document) })
            },
        )?,
    )?;
    let ws_docx_to_markdown = Workspace::clone(ws);
    docx_table.set(
        "to_markdown",
        lua.create_function(move |_, path: String| -> mlua::Result<String> {
            let document = docx::Docx::open(&ws_docx_to_markdown, &path).map_err(host_error)?;
            document.to_markdown().map_err(host_error)
        })?,
    )?;
    globals.set("docx", docx_table)?;

    let zip_table = lua.create_table()?;
    let ws_zip_open = Workspace::clone(ws);
    zip_table.set(
        "open",
        lua.create_function(move |_, path: String| -> mlua::Result<PackageHandle> {
            let package = container::Container::open(&ws_zip_open, &path).map_err(host_error)?;
            Ok(PackageHandle { package: RefCell::new(package) })
        })?,
    )?;
    let ws_zip_create = Workspace::clone(ws);
    zip_table.set(
        "create",
        lua.create_function(move |_, path: String| -> mlua::Result<PackageHandle> {
            let package = container::Container::from_entries(&ws_zip_create, &path, Vec::new())
                .map_err(host_error)?;
            Ok(PackageHandle { package: RefCell::new(package) })
        })?,
    )?;
    let ws_zip_pack = Workspace::clone(ws);
    zip_table.set(
        "pack",
        lua.create_function(
            move |_, (directory, path): (String, String)| -> mlua::Result<PackageHandle> {
                let package = container::Container::pack(&ws_zip_pack, &directory, &path)
                    .map_err(host_error)?;
                Ok(PackageHandle { package: RefCell::new(package) })
            },
        )?,
    )?;
    globals.set("zip", zip_table)?;

    let xlsx_table = lua.create_table()?;
    let ws_xlsx_open = Workspace::clone(ws);
    xlsx_table.set(
        "open",
        lua.create_function(move |_, path: String| -> mlua::Result<PackageHandle> {
            let package = container::Container::open(&ws_xlsx_open, &path).map_err(host_error)?;
            Ok(PackageHandle { package: RefCell::new(package) })
        })?,
    )?;
    let ws_xlsx = Workspace::clone(ws);
    xlsx_table.set(
        "create",
        lua.create_function(
            move |_,
                  (path, rows, options): (String, Option<Table>, Option<Table>)|
                  -> mlua::Result<PackageHandle> {
                let cells = match rows {
                    Some(rows) => lua_cells(&rows)?,
                    None => Vec::new(),
                };
                let options = lua_sheet_options(options, None)?;
                let package =
                    spreadsheet::create(&ws_xlsx, &path, &cells, &options).map_err(host_error)?;
                Ok(PackageHandle { package: RefCell::new(package) })
            },
        )?,
    )?;
    globals.set("xlsx", xlsx_table)?;

    let pptx_table = lua.create_table()?;
    pptx_table.set(
        "inches",
        lua.create_function(|_, value: f64| Ok((value * 914_400.0).round() as i64))?,
    )?;
    pptx_table.set(
        "points",
        lua.create_function(|_, value: f64| Ok((value * 12_700.0).round() as i64))?,
    )?;
    pptx_table
        .set("cm", lua.create_function(|_, value: f64| Ok((value * 360_000.0).round() as i64))?)?;
    pptx_table.set(
        "slide_size",
        lua.create_function(|lua, ()| {
            let size = lua.create_table()?;
            size.set("width", presentation::SLIDE_WIDTH)?;
            size.set("height", presentation::SLIDE_HEIGHT)?;
            Ok(size)
        })?,
    )?;
    let ws_pptx_open = Workspace::clone(ws);
    pptx_table.set(
        "open",
        lua.create_function(move |_, path: String| -> mlua::Result<PackageHandle> {
            let package = container::Container::open(&ws_pptx_open, &path).map_err(host_error)?;
            Ok(PackageHandle { package: RefCell::new(package) })
        })?,
    )?;
    let ws_pptx = Workspace::clone(ws);
    pptx_table.set(
        "create",
        lua.create_function(
            move |_, (path, spec): (String, Option<Value>)| -> mlua::Result<PackageHandle> {
                let mut package = presentation::create(&ws_pptx, &path).map_err(host_error)?;
                if let Some(spec) = spec.filter(|spec| !matches!(spec, Value::Nil)) {
                    let spec = slide_spec(spec, None, &ws_pptx)?;
                    presentation::add_slide(&mut package, &spec).map_err(host_error)?;
                }
                Ok(PackageHandle { package: RefCell::new(package) })
            },
        )?,
    )?;
    globals.set("pptx", pptx_table)?;

    Ok(())
}

fn install_pcall_wrappers(
    lua: &Lua,
    globals: &Table,
    abort: &Rc<RefCell<Option<String>>>,
) -> mlua::Result<()> {
    let original_pcall: mlua::Function = globals.get("pcall")?;
    let abort_for_pcall = Rc::clone(abort);
    globals.set(
        "pcall",
        lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
            let values = original_pcall.call::<MultiValue>(args)?;
            if let Some(reason) = abort_for_pcall.borrow().clone() {
                return Err(mlua::Error::runtime(reason));
            }
            Ok(values)
        })?,
    )?;
    let original_xpcall: mlua::Function = globals.get("xpcall")?;
    let abort_for_xpcall = Rc::clone(abort);
    globals.set(
        "xpcall",
        lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
            let values = original_xpcall.call::<MultiValue>(args)?;
            if let Some(reason) = abort_for_xpcall.borrow().clone() {
                return Err(mlua::Error::runtime(reason));
            }
            Ok(values)
        })?,
    )?;
    Ok(())
}

fn sandbox_stub(lua: &Lua, name: &str) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let meta = lua.create_table()?;
    let name = name.to_owned();
    meta.set(
        "__index",
        lua.create_function(move |_, (_table, key): (Table, Value)| -> mlua::Result<Value> {
            Err(mlua::Error::runtime(format!(
                "`{name}.{}` is not available in this sandbox; use the `ws`, `image`, `docx`, `xlsx`, `pptx`, `zip` or `browser` tables.",
                format_value(&key, 0)
            )))
        })?,
    )?;
    table.set_metatable(Some(meta))?;
    Ok(table)
}

fn host_error(message: String) -> mlua::Error {
    mlua::Error::runtime(message)
}

/// Returned `.docx` parts, editable in memory and saved back to a `.docx` file.
struct DocxHandle {
    document: RefCell<docx::Docx>,
}

impl UserData for DocxHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("parts", |lua, this, ()| -> mlua::Result<Table> {
            let table = lua.create_table()?;
            for (index, name) in this.document.borrow().parts().into_iter().enumerate() {
                table.set((index + 1) as i64, name)?;
            }
            Ok(table)
        });
        methods.add_method(
            "read",
            |lua, this, (name, start, end): (String, Option<i64>, Option<i64>)| {
                let data = this.document.borrow().read(&name).map_err(host_error)?;
                lua.create_string(read_range(&data, start, end))
            },
        );
        methods.add_method(
            "write",
            |_, this, (name, content): (String, mlua::LuaString)| -> mlua::Result<bool> {
                let bytes = content.as_bytes();
                this.document.borrow_mut().write(&name, &bytes).map_err(host_error)?;
                Ok(true)
            },
        );
        methods.add_method("remove", |_, this, name: String| -> mlua::Result<bool> {
            this.document.borrow_mut().remove(&name).map_err(host_error)?;
            Ok(true)
        });
        methods.add_method("save", |_, this, path: Option<String>| -> mlua::Result<String> {
            this.document.borrow().save(path.as_deref()).map_err(host_error)
        });
        methods.add_method("blocks", |lua, this, ()| -> mlua::Result<Table> {
            let blocks = this.document.borrow().blocks().map_err(host_error)?;
            let table = lua.create_table()?;
            for (index, block) in blocks.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("kind", block.kind)?;
                entry.set("text", block.text)?;
                table.set((index + 1) as i64, entry)?;
            }
            Ok(table)
        });
        methods.add_method("to_markdown", |_, this, ()| -> mlua::Result<String> {
            this.document.borrow().to_markdown().map_err(host_error)
        });
        methods.add_method(
            "add_toc",
            |_,
             this,
             (depth, title, before): (Option<u32>, Option<String>, Option<Value>)|
             -> mlua::Result<bool> {
                let before = lua_anchor(before)?;
                this.document
                    .borrow_mut()
                    .add_toc(depth.unwrap_or(3), title.as_deref(), before.as_ref())
                    .map_err(host_error)?;
                Ok(true)
            },
        );
        methods.add_method(
            "add_page_break",
            |_, this, before: Option<Value>| -> mlua::Result<bool> {
                let before = lua_anchor(before)?;
                this.document.borrow_mut().add_page_break(before.as_ref()).map_err(host_error)?;
                Ok(true)
            },
        );
        methods.add_method("set_header", |_, this, lines: Value| -> mlua::Result<bool> {
            let lines = lua_lines(Some(lines))?;
            this.document.borrow_mut().set_header(&lines).map_err(host_error)?;
            Ok(true)
        });
        methods.add_method(
            "set_footer",
            |_, this, (lines, page_numbers): (Value, Option<bool>)| -> mlua::Result<bool> {
                let lines = lua_lines(Some(lines))?;
                this.document
                    .borrow_mut()
                    .set_footer(&lines, page_numbers.unwrap_or(false))
                    .map_err(host_error)?;
                Ok(true)
            },
        );
        methods.add_method(
            "add_picture",
            |_, this, (path, options): (String, Option<Table>)| -> mlua::Result<bool> {
                let workspace = this.document.borrow().workspace().clone();
                let image = image::load(&workspace, &path).map_err(host_error)?;
                let options = picture_options(options)?;
                this.document.borrow_mut().add_picture(&image, &options).map_err(host_error)?;
                Ok(true)
            },
        );
    }
}

/// Returned archive parts (`.zip`, `.xlsx`, `.pptx`) with a few builders.
struct PackageHandle {
    package: RefCell<container::Container>,
}

impl UserData for PackageHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("parts", |lua, this, ()| -> mlua::Result<Table> {
            let table = lua.create_table()?;
            for (index, name) in this.package.borrow().parts().into_iter().enumerate() {
                table.set((index + 1) as i64, name)?;
            }
            Ok(table)
        });
        methods.add_method(
            "read",
            |lua, this, (name, start, end): (String, Option<i64>, Option<i64>)| {
                let data = this.package.borrow().read(&name).map_err(host_error)?;
                lua.create_string(read_range(&data, start, end))
            },
        );
        methods.add_method(
            "write",
            |_, this, (name, content): (String, mlua::LuaString)| -> mlua::Result<bool> {
                let bytes = content.as_bytes();
                this.package.borrow_mut().write(&name, &bytes).map_err(host_error)?;
                Ok(true)
            },
        );
        methods.add_method("remove", |_, this, name: String| -> mlua::Result<bool> {
            this.package.borrow_mut().remove(&name).map_err(host_error)?;
            Ok(true)
        });
        methods.add_method("save", |_, this, path: Option<String>| -> mlua::Result<String> {
            this.package.borrow().save(path.as_deref()).map_err(host_error)
        });
        methods.add_method(
            "extract",
            |_, this, directory: Option<String>| -> mlua::Result<usize> {
                let raw = directory.as_deref().unwrap_or(".");
                this.package.borrow().extract(raw).map_err(host_error)
            },
        );
        methods.add_method("entries", |lua, this, ()| -> mlua::Result<Table> {
            let table = lua.create_table()?;
            for (index, (name, size)) in this.package.borrow().entries().into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("name", name)?;
                entry.set("size", size as i64)?;
                table.set((index + 1) as i64, entry)?;
            }
            Ok(table)
        });
        methods.add_method(
            "add_file",
            |_, this, (path, name): (String, Option<String>)| -> mlua::Result<String> {
                let workspace = this.package.borrow().workspace().clone();
                let target = workspace.resolve_existing(&path).map_err(host_error)?;
                if target.is_dir() {
                    return Err(host_error(format!("`{path}` is a directory.")));
                }
                let data = fs::read(&target)
                    .map_err(|err| host_error(format!("Could not read `{path}`: {err}")))?;
                let name = name
                    .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned());
                this.package.borrow_mut().write(&name, &data).map_err(host_error)?;
                Ok(name)
            },
        );
        methods.add_method("sheets", |lua, this, ()| -> mlua::Result<Table> {
            let names = spreadsheet::sheet_names(&this.package.borrow()).map_err(host_error)?;
            let table = lua.create_table()?;
            for (index, name) in names.into_iter().enumerate() {
                table.set((index + 1) as i64, name)?;
            }
            Ok(table)
        });
        methods.add_method("rows", |lua, this, sheet: Option<String>| -> mlua::Result<Table> {
            let rows = spreadsheet::read_rows(&this.package.borrow(), sheet.as_deref())
                .map_err(host_error)?;
            let table = lua.create_table()?;
            for (row_index, row) in rows.iter().enumerate() {
                let entries = lua.create_table()?;
                for (cell_index, cell) in row.iter().enumerate() {
                    match cell {
                        spreadsheet::Cell::Empty => {}
                        spreadsheet::Cell::Text(text) => {
                            entries.set(cell_index + 1, lua.create_string(text)?)?;
                        }
                        spreadsheet::Cell::Number(number) => {
                            if let Ok(value) = number.parse::<f64>()
                                && value.is_finite()
                            {
                                entries.set(cell_index + 1, value)?;
                            } else {
                                entries.set(cell_index + 1, lua.create_string(number)?)?;
                            }
                        }
                        spreadsheet::Cell::Boolean(boolean) => {
                            entries.set(cell_index + 1, *boolean)?;
                        }
                        spreadsheet::Cell::Formula { expression, .. } => {
                            entries.set(cell_index + 1, format!("={expression}"))?;
                        }
                    }
                }
                table.set((row_index + 1) as i64, entries)?;
            }
            Ok(table)
        });
        methods.add_method("to_csv", |_, this, sheet: Option<String>| -> mlua::Result<String> {
            spreadsheet::to_csv(&this.package.borrow(), sheet.as_deref()).map_err(host_error)
        });
        methods.add_method("slides", |lua, this, ()| -> mlua::Result<Table> {
            let slides = presentation::read_slides(&this.package.borrow()).map_err(host_error)?;
            let table = lua.create_table()?;
            for (index, slide) in slides.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("number", (index + 1) as i64)?;
                entry.set("title", slide.title)?;
                entry.set("body", slide.paragraphs.join("\n"))?;
                entry.set("shapes", slide.shapes as i64)?;
                entry.set("has_picture", slide.has_picture)?;
                table.set((index + 1) as i64, entry)?;
            }
            Ok(table)
        });
        methods.add_method("to_text", |_, this, ()| -> mlua::Result<String> {
            let slides = presentation::read_slides(&this.package.borrow()).map_err(host_error)?;
            let mut out = String::new();
            for (index, slide) in slides.iter().enumerate() {
                if index > 0 {
                    out.push('\n');
                }
                let title =
                    if slide.title.is_empty() { "(untitled)" } else { slide.title.as_str() };
                out.push_str(&format!("# Slide {}: {title}\n", index + 1));
                for paragraph in &slide.paragraphs {
                    out.push_str(paragraph);
                    out.push('\n');
                }
                if slide.has_picture {
                    out.push_str("[picture]\n");
                }
            }
            Ok(out.trim_end().to_owned())
        });
        methods.add_method("slide_size", |lua, _, ()| -> mlua::Result<Table> {
            let size = lua.create_table()?;
            size.set("width", presentation::SLIDE_WIDTH)?;
            size.set("height", presentation::SLIDE_HEIGHT)?;
            Ok(size)
        });
        methods.add_method(
            "add_sheet",
            |_,
             this,
             (name, rows, header, options): (String, Table, Option<bool>, Option<Table>)|
             -> mlua::Result<String> {
                let cells = lua_cells(&rows)?;
                let options = lua_sheet_options(options, header)?;
                spreadsheet::add_sheet(&mut this.package.borrow_mut(), &name, &cells, &options)
                    .map_err(host_error)
            },
        );
        methods.add_method(
            "add_slide",
            |_, this, (first, second): (Value, Option<Value>)| -> mlua::Result<u32> {
                let workspace = this.package.borrow().workspace().clone();
                let spec = slide_spec(first, second, &workspace)?;
                presentation::add_slide(&mut this.package.borrow_mut(), &spec).map_err(host_error)
            },
        );
    }
}

fn lua_cells(rows: &Table) -> mlua::Result<Vec<Vec<spreadsheet::Cell>>> {
    let mut table_rows = Vec::new();
    for row_index in 1..=rows.raw_len() {
        let row: Table = rows.get(row_index)?;
        let mut cells = Vec::new();
        for cell_index in 1..=row.raw_len() {
            let value: Value = row.get(cell_index)?;
            cells.push(lua_cell(value)?);
        }
        table_rows.push(cells);
    }
    Ok(table_rows)
}

fn lua_cell(value: Value) -> mlua::Result<spreadsheet::Cell> {
    Ok(match value {
        Value::Nil => spreadsheet::Cell::Empty,
        Value::Table(table) => {
            let expression: Option<String> = table.get("f")?;
            let expression = match expression {
                Some(expression) => expression,
                None => table.get::<Option<String>>("formula")?.ok_or_else(|| {
                    mlua::Error::runtime("A table cell must hold `f = \"SUM(A1:A3)\"` (a formula).")
                })?,
            };
            if expression.trim().is_empty() {
                return Err(mlua::Error::runtime("A formula cell needs a non-empty `f`."));
            }
            if expression.starts_with('=') {
                return Err(mlua::Error::runtime(
                    "Write a formula without the leading `=`; for example `f = \"SUM(A1:A3)\"`.",
                ));
            }
            let value: Option<Value> = table.get("v")?;
            let value = match value {
                None | Some(Value::Nil) => None,
                Some(Value::String(text)) => {
                    Some(String::from_utf8_lossy(&text.as_bytes()).into_owned())
                }
                Some(Value::Integer(integer)) => Some(integer.to_string()),
                Some(Value::Number(number)) if number.is_finite() => Some(number.to_string()),
                Some(other) => {
                    return Err(mlua::Error::runtime(format!(
                        "A formula's cached `v` must be a string or number, not {}.",
                        other.type_name()
                    )));
                }
            };
            spreadsheet::Cell::Formula { expression, value }
        }
        Value::Boolean(boolean) => spreadsheet::Cell::Boolean(boolean),
        Value::Integer(integer) => spreadsheet::Cell::Number(integer.to_string()),
        Value::Number(number) if number.is_finite() => {
            spreadsheet::Cell::Number(number.to_string())
        }
        Value::String(string) => {
            spreadsheet::Cell::Text(String::from_utf8_lossy(&string.as_bytes()).into_owned())
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "A spreadsheet cell must be a string, number, boolean or nil, not {}.",
                other.type_name()
            )));
        }
    })
}

fn lua_lines(body: Option<Value>) -> mlua::Result<Vec<String>> {
    match body {
        None | Some(Value::Nil) => Ok(Vec::new()),
        Some(Value::String(string)) => {
            let text = String::from_utf8_lossy(&string.as_bytes()).into_owned();
            Ok(text.split('\n').map(|line| line.trim_end_matches('\r').to_owned()).collect())
        }
        Some(Value::Table(table)) => {
            let mut lines = Vec::new();
            for value in table.sequence_values::<Value>() {
                lines.push(match value? {
                    Value::Nil => String::new(),
                    Value::String(string) => {
                        String::from_utf8_lossy(&string.as_bytes()).into_owned()
                    }
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "A slide line must be a string, not {}.",
                            other.type_name()
                        )));
                    }
                });
            }
            Ok(lines)
        }
        Some(other) => Err(mlua::Error::runtime(format!(
            "A slide body must be a string or an array of strings, not {}.",
            other.type_name()
        ))),
    }
}

#[derive(Default)]
struct Output {
    buffer: String,
    /// Characters that did not fit under `OUTPUT_LIMIT`, so the caller can say how
    /// much was lost instead of silently ending mid-sentence.
    dropped: usize,
}

impl Output {
    fn push(&mut self, text: &str) {
        push_capped(&mut self.buffer, &mut self.dropped, text);
    }

    /// Append a printable value. Strings go in as they are, so the cap below
    /// counts what really did not fit instead of clipping the argument first.
    fn push_value(&mut self, value: &Value) {
        match value {
            Value::String(string) => {
                let bytes = string.as_bytes();
                let text = String::from_utf8_lossy(&bytes);
                self.push(text.as_ref());
            }
            other => {
                let text = format_value(other, 0);
                self.push(&text);
            }
        }
    }
}

/// Append under `OUTPUT_LIMIT`, counting every character that does not fit.
fn push_capped(buffer: &mut String, dropped: &mut usize, text: &str) {
    let used = buffer.chars().count();
    if used >= OUTPUT_LIMIT {
        *dropped += text.chars().count();
        return;
    }
    let room = OUTPUT_LIMIT - used;
    let mut taken = 0;
    for ch in text.chars() {
        if taken >= room {
            break;
        }
        buffer.push(ch);
        taken += 1;
    }
    *dropped += text.chars().count() - taken;
}

fn clip_text(bytes: &[u8], limit: usize) -> String {
    String::from_utf8_lossy(bytes).chars().take(limit).collect()
}

fn format_value(value: &Value, depth: usize) -> String {
    match value {
        Value::Nil => "nil".to_owned(),
        Value::Boolean(boolean) => boolean.to_string(),
        Value::Integer(integer) => integer.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(string) => String::from_utf8_lossy(&string.as_bytes()).into_owned(),
        Value::Table(table) => format_table(table, depth),
        Value::Function(_) => "<function>".to_owned(),
        Value::Thread(_) => "<thread>".to_owned(),
        Value::UserData(_) => "<userdata>".to_owned(),
        Value::Error(error) => error.to_string(),
        other => format!("<{}>", other.type_name()),
    }
}

fn format_table(table: &Table, depth: usize) -> String {
    if depth >= 3 {
        return "{...}".to_owned();
    }
    let mut entries: Vec<(String, String)> = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        if entries.len() >= 100 {
            break;
        }
        let Ok((key, value)) = pair else {
            break;
        };
        entries.push((format_key(&key), format_value(&value, depth + 1)));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut text = String::from("{");
    for (index, (key, value)) in entries.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        text.push_str(key);
        if !value.is_empty() {
            text.push_str(" = ");
            text.push_str(value);
        }
        if text.len() > OUTPUT_LIMIT * 2 {
            text.push_str(", ...");
            break;
        }
    }
    text.push('}');
    text
}

fn format_key(key: &Value) -> String {
    match key {
        Value::String(string) => {
            let text = clip_text(&string.as_bytes(), 40);
            if !text.is_empty() && text.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
                text
            } else {
                format!("[{text:?}]")
            }
        }
        Value::Integer(integer) => format!("[{integer}]"),
        other => format!("[{}]", format_value(other, 2)),
    }
}

/// A 1-based inclusive byte range of a part; `end` defaults to the last byte.
fn read_range(data: &[u8], start: Option<i64>, end: Option<i64>) -> Vec<u8> {
    let first = start.unwrap_or(1).max(1) as usize;
    if first > data.len() {
        return Vec::new();
    }
    let last = match end {
        Some(end) if end > 0 => (end as usize).min(data.len()),
        Some(_) => return Vec::new(),
        None => data.len(),
    };
    if last < first { Vec::new() } else { data[first - 1..last].to_vec() }
}

fn install_clock(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    let table = lua.create_table()?;
    table.set("now", lua.create_function(|_, ()| Ok(clock::now()))?)?;
    table.set(
        "iso",
        lua.create_function(|_, epoch: Option<i64>| {
            Ok(clock::DateTime::from_epoch(epoch.unwrap_or_else(clock::now)).iso8601())
        })?,
    )?;
    table.set(
        "date",
        lua.create_function(|lua, epoch: Option<i64>| {
            let moment = clock::DateTime::from_epoch(epoch.unwrap_or_else(clock::now));
            let parts = lua.create_table()?;
            parts.set("year", moment.year)?;
            parts.set("month", moment.month)?;
            parts.set("day", moment.day)?;
            parts.set("hour", moment.hour)?;
            parts.set("minute", moment.minute)?;
            parts.set("second", moment.second)?;
            parts.set("weekday", moment.weekday)?;
            parts.set("yearday", moment.yearday)?;
            Ok(parts)
        })?,
    )?;
    globals.set("time", table)?;
    Ok(())
}

fn slide_spec(
    first: Value,
    second: Option<Value>,
    workspace: &Workspace,
) -> mlua::Result<presentation::SlideSpec> {
    let body = second.filter(|value| !matches!(value, Value::Nil));
    match first {
        Value::Table(table) => {
            if body.is_some() {
                return Err(mlua::Error::runtime(
                    "A table slide spec carries its own title and body; do not pass a second argument.",
                ));
            }
            slide_spec_from_table(&table, workspace)
        }
        other => {
            let title = lua_text(other)?;
            Ok(presentation::SlideSpec::legacy(title, lua_lines(body)?))
        }
    }
}

fn lua_text(value: Value) -> mlua::Result<Option<String>> {
    match value {
        Value::Nil => Ok(None),
        Value::String(text) => Ok(Some(String::from_utf8_lossy(&text.as_bytes()).into_owned())),
        other => {
            Err(mlua::Error::runtime(format!("Expected a string, not {}.", other.type_name())))
        }
    }
}

fn slide_spec_from_table(
    table: &Table,
    workspace: &Workspace,
) -> mlua::Result<presentation::SlideSpec> {
    let title: Option<String> = table.get("title")?;
    let body = match table.get::<Option<Value>>("body")? {
        Some(value) => lua_lines(Some(value))?,
        None => Vec::new(),
    };
    let background =
        table.get::<Option<String>>("background")?.map(|color| hex_color(&color)).transpose()?;
    let shapes = match table.get::<Option<Table>>("shapes")? {
        Some(shapes) => {
            let mut parsed = Vec::new();
            for value in shapes.sequence_values::<Value>() {
                parsed.push(lua_shape(value?, workspace)?);
            }
            parsed
        }
        None => Vec::new(),
    };
    // A shapes spec owns the layout: the automatic title and body boxes are not
    // drawn beside it. Accepting `title`/`body` and then discarding them is
    // worse than saying so, so the combination is refused.
    if !shapes.is_empty() {
        let title_set = title.as_deref().is_some_and(|title| !title.trim().is_empty());
        if title_set || !body.is_empty() {
            return Err(mlua::Error::runtime(
                "A slide spec with `shapes` draws its own layout; put the title and text in shapes, \
                 or drop `shapes` and use `title`/`body` instead.",
            ));
        }
    }
    Ok(presentation::SlideSpec { title, body, background, shapes })
}

fn lua_shape(value: Value, workspace: &Workspace) -> mlua::Result<presentation::Shape> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime("A slide shape must be a table."));
    };
    let kind: Option<String> = table.get("kind")?;
    if matches!(kind.as_deref(), Some("picture") | Some("image")) {
        let path: String = table.get("path")?;
        let image = image::load(workspace, &path).map_err(host_error)?;
        return Ok(presentation::Shape::Picture(presentation::PictureBox {
            x: optional_emu(&table, "x", 0)?,
            y: optional_emu(&table, "y", 0)?,
            cx: optional_emu(&table, "cx", 0)?,
            cy: optional_emu(&table, "cy", 0)?,
            image,
        }));
    }
    let x = required_emu(&table, "x")?;
    let y = required_emu(&table, "y")?;
    let cx = required_emu(&table, "cx")?;
    let cy = required_emu(&table, "cy")?;
    match kind.as_deref().unwrap_or("text") {
        "text" | "box" => {
            let paragraphs = match table.get::<Option<Table>>("paragraphs")? {
                Some(paragraphs) => {
                    let mut parsed = Vec::new();
                    for value in paragraphs.sequence_values::<Value>() {
                        parsed.push(lua_paragraph(value?)?);
                    }
                    parsed
                }
                None => {
                    let text = match table.get::<Option<Value>>("text")? {
                        Some(value) => lua_lines(Some(value))?,
                        None => Vec::new(),
                    };
                    let size =
                        lua_size(table.get::<Option<f64>>("size")?, 18.0)?.map(|size| size as u32);
                    let bold: Option<bool> = table.get("bold")?;
                    let color = table
                        .get::<Option<String>>("color")?
                        .map(|color| hex_color(&color))
                        .transpose()?;
                    let align = table
                        .get::<Option<String>>("align")?
                        .map(|align| lua_align(&align))
                        .transpose()?;
                    text.into_iter()
                        .map(|line| presentation::Paragraph {
                            runs: vec![presentation::Run {
                                text: line,
                                size,
                                bold: bold.unwrap_or(false),
                                color: color.clone(),
                                ..presentation::Run::default()
                            }],
                            align,
                            ..presentation::Paragraph::default()
                        })
                        .collect()
                }
            };
            let anchor = match table.get::<Option<String>>("anchor")?.as_deref() {
                None | Some("t") | Some("top") => presentation::Anchor::Top,
                Some("ctr") | Some("middle") | Some("center") => presentation::Anchor::Middle,
                Some("b") | Some("bottom") => presentation::Anchor::Bottom,
                Some(other) => {
                    return Err(mlua::Error::runtime(format!(
                        "Anchor must be \"t\", \"ctr\" or \"b\", not \"{other}\"."
                    )));
                }
            };
            let fill =
                table.get::<Option<String>>("fill")?.map(|color| hex_color(&color)).transpose()?;
            Ok(presentation::Shape::Text(presentation::TextBox {
                x,
                y,
                cx,
                cy,
                paragraphs,
                anchor,
                fill,
            }))
        }
        "rect" | "roundRect" | "ellipse" | "shape" => {
            let preset = match kind.as_deref() {
                Some("roundRect") => "roundRect",
                Some("ellipse") => "ellipse",
                _ => "rect",
            }
            .to_owned();
            let fill =
                table.get::<Option<String>>("fill")?.map(|color| hex_color(&color)).transpose()?;
            let line =
                table.get::<Option<String>>("line")?.map(|color| hex_color(&color)).transpose()?;
            let line_width =
                table.get::<Option<f64>>("line_width")?.map(|value| value.round() as i64);
            let radius = table.get::<Option<f64>>("radius")?.map(|value| value.round() as i64);
            Ok(presentation::Shape::Preset(presentation::ShapeBox {
                x,
                y,
                cx,
                cy,
                fill,
                line,
                line_width,
                radius,
                prst: Some(preset),
            }))
        }
        other => Err(mlua::Error::runtime(format!(
            "Unknown shape kind \"{other}\"; use text, rect, roundRect, ellipse or picture."
        ))),
    }
}

fn lua_paragraph(value: Value) -> mlua::Result<presentation::Paragraph> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime("A slide paragraph must be a table."));
    };
    let runs = match table.get::<Option<Table>>("runs")? {
        Some(runs) => {
            let mut parsed = Vec::new();
            for value in runs.sequence_values::<Value>() {
                parsed.push(lua_run(value?)?);
            }
            parsed
        }
        None => {
            let text = table.get::<Option<Value>>("t")?.or(table.get::<Option<Value>>("text")?);
            match text {
                Some(Value::String(text)) => {
                    let text = String::from_utf8_lossy(&text.as_bytes()).into_owned();
                    let size =
                        lua_size(table.get::<Option<f64>>("size")?, 18.0)?.map(|size| size as u32);
                    let bold: Option<bool> = table.get("bold")?;
                    let italic: Option<bool> = table.get("italic")?;
                    let color = table
                        .get::<Option<String>>("color")?
                        .map(|color| hex_color(&color))
                        .transpose()?;
                    vec![presentation::Run {
                        text,
                        size,
                        bold: bold.unwrap_or(false),
                        italic: italic.unwrap_or(false),
                        color,
                        ..presentation::Run::default()
                    }]
                }
                Some(other) if !matches!(other, Value::Nil) => {
                    return Err(mlua::Error::runtime(format!(
                        "A slide paragraph's `text` must be a string, not {}.",
                        other.type_name()
                    )));
                }
                _ => Vec::new(),
            }
        }
    };
    let align = table.get::<Option<String>>("align")?.map(|align| lua_align(&align)).transpose()?;
    let line = table.get::<Option<f64>>("line")?;
    let before = table.get::<Option<f64>>("before")?;
    let after = table.get::<Option<f64>>("after")?;
    let bullet: Option<String> = table.get("bullet")?;
    let indent = table.get::<Option<f64>>("indent")?.map(|value| value.round() as i64);
    Ok(presentation::Paragraph { runs, align, line, before, after, bullet, indent })
}

fn lua_run(value: Value) -> mlua::Result<presentation::Run> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime("A slide run must be a table."));
    };
    let text: Option<String> = table.get("t")?;
    let text = match text {
        Some(text) => text,
        None => table.get::<Option<String>>("text")?.unwrap_or_default(),
    };
    let size = lua_size(table.get::<Option<f64>>("size")?, 18.0)?.map(|size| size as u32);
    let bold: Option<bool> = table.get("bold")?;
    let italic: Option<bool> = table.get("italic")?;
    let color = table.get::<Option<String>>("color")?.map(|color| hex_color(&color)).transpose()?;
    let font: Option<String> = table.get("font")?;
    Ok(presentation::Run {
        text,
        size,
        bold: bold.unwrap_or(false),
        italic: italic.unwrap_or(false),
        color,
        font,
    })
}

fn lua_align(raw: &str) -> mlua::Result<presentation::Align> {
    match raw {
        "l" | "left" => Ok(presentation::Align::Left),
        "ctr" | "center" | "centre" | "middle" => Ok(presentation::Align::Center),
        "r" | "right" => Ok(presentation::Align::Right),
        other => Err(mlua::Error::runtime(format!(
            "Alignment must be \"l\", \"ctr\" or \"r\", not \"{other}\"."
        ))),
    }
}

/// Font size in hundredths of a point, from points.
fn lua_size(points: Option<f64>, fallback: f64) -> mlua::Result<Option<u32>> {
    let points = points.unwrap_or(fallback);
    if !(1.0..=400.0).contains(&points) {
        return Err(mlua::Error::runtime("Font size must be between 1 and 400 points."));
    }
    Ok(Some((points * 100.0).round() as u32))
}

fn required_emu(table: &Table, key: &str) -> mlua::Result<i64> {
    let Some(value) = table.get::<Option<f64>>(key)? else {
        return Err(mlua::Error::runtime(format!(
            "A slide shape needs `{key}` (coordinates in EMU; use pptx.inches or pptx.points)."
        )));
    };
    Ok(value.round() as i64)
}

fn optional_emu(table: &Table, key: &str, default: i64) -> mlua::Result<i64> {
    Ok(table.get::<Option<f64>>(key)?.map(|value| value.round() as i64).unwrap_or(default))
}

fn picture_options(table: Option<Table>) -> mlua::Result<docx::PictureOptions> {
    let Some(table) = table else {
        return Ok(docx::PictureOptions::new(None, None, None));
    };
    let width = picture_extent(&table, "width")?;
    let height = picture_extent(&table, "height")?;
    let dpi = table.get::<Option<f64>>("dpi")?;
    let mut options = docx::PictureOptions::new(width, height, dpi);
    options.before = lua_anchor(table.get::<Option<Value>>("before")?)?;
    Ok(options)
}

/// `before` accepts a 1-based body block index or a raw `document.xml` substring.
fn lua_anchor(value: Option<Value>) -> mlua::Result<Option<docx::Anchor>> {
    match value {
        None | Some(Value::Nil) => Ok(None),
        Some(Value::Integer(position)) => block_anchor(position),
        Some(Value::Number(number)) if number.fract() == 0.0 => block_anchor(number as i64),
        Some(Value::String(marker)) => {
            let marker = marker.to_str()?.trim().to_owned();
            if marker.is_empty() { Ok(None) } else { Ok(Some(docx::Anchor::Marker(marker))) }
        }
        Some(other) => Err(mlua::Error::runtime(format!(
            "`before` must be a body block index or a word/document.xml substring, not {}",
            other.type_name()
        ))),
    }
}

fn block_anchor(position: i64) -> mlua::Result<Option<docx::Anchor>> {
    if position < 1 {
        return Err(mlua::Error::runtime(
            "`before` block indices start at 1; pass nil to append at the end.",
        ));
    }
    Ok(Some(docx::Anchor::Block(position as usize)))
}

/// Read `width_cm` / `width_in` / `width_pt` / `width_emu` (and the `height` peers).
fn picture_extent(table: &Table, prefix: &str) -> mlua::Result<Option<i64>> {
    for (suffix, per_unit) in
        [("emu", 1.0_f64), ("pt", 12_700.0), ("cm", 360_000.0), ("in", 914_400.0)]
    {
        if let Some(value) = table.get::<Option<f64>>(format!("{prefix}_{suffix}"))? {
            return Ok(Some((value * per_unit).round() as i64));
        }
    }
    Ok(None)
}

fn hex_color(raw: &str) -> mlua::Result<String> {
    let trimmed = raw.trim();
    let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if trimmed.len() != 6 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(mlua::Error::runtime(format!(
            "\"{raw}\" is not a colour; use a six-digit hex value such as \"1F3864\"."
        )));
    }
    Ok(trimmed.to_ascii_uppercase())
}

fn lua_sheet_options(
    options: Option<Table>,
    header: Option<bool>,
) -> mlua::Result<spreadsheet::SheetOptions> {
    let mut parsed = spreadsheet::SheetOptions::default();
    if let Some(header) = header {
        parsed.header = header;
    }
    let Some(options) = options else {
        return Ok(parsed);
    };
    if let Some(header) = options.get::<Option<bool>>("header")? {
        parsed.header = header;
    }
    if let Some(widths) = options.get::<Option<Table>>("widths")? {
        parsed.widths = lua_columns::<f64>(&widths, "width")?;
    }
    if let Some(formats) = options.get::<Option<Table>>("formats")? {
        parsed.formats = lua_columns::<String>(&formats, "number format")?;
    }
    for (column, code) in &parsed.formats {
        if code.trim().is_empty() || code.chars().count() > 100 {
            return Err(mlua::Error::runtime(format!(
                "Column {} has an invalid number format; expected a format code such as \"0.00\".",
                column_letter(*column)
            )));
        }
    }
    if let Some(merges) = options.get::<Option<Table>>("merges")? {
        for value in merges.sequence_values::<String>() {
            parsed.merges.push(value?);
        }
    }
    if let Some(freeze) = options.get::<Option<f64>>("freeze")? {
        if freeze < 0.0 {
            return Err(mlua::Error::runtime("`freeze` must be a row count."));
        }
        parsed.freeze_rows = freeze.round() as usize;
    }
    Ok(parsed)
}

fn lua_columns<T>(table: &Table, label: &str) -> mlua::Result<Vec<(usize, T)>>
where
    T: mlua::FromLua,
{
    let mut columns = Vec::new();
    for pair in table.pairs::<Value, T>() {
        let (key, value) = pair?;
        let column = match key {
            Value::Integer(index) if index > 0 => index as usize,
            Value::String(text) => column_index(&String::from_utf8_lossy(&text.as_bytes()))?,
            other => {
                return Err(mlua::Error::runtime(format!(
                    "A {label} key must be a column letter like \"B\" or a 1-based number, not {}.",
                    other.type_name()
                )));
            }
        };
        columns.push((column, value));
    }
    Ok(columns)
}

fn column_index(raw: &str) -> mlua::Result<usize> {
    let trimmed = raw.trim().to_ascii_uppercase();
    if trimmed.is_empty()
        || trimmed.len() > 3
        || !trimmed.bytes().all(|byte| byte.is_ascii_alphabetic())
    {
        return Err(mlua::Error::runtime(format!(
            "\"{raw}\" is not a column; use letters such as \"A\" or \"AB\"."
        )));
    }
    let mut index = 0usize;
    for byte in trimmed.bytes() {
        index = index * 26 + (byte - b'A' + 1) as usize;
    }
    Ok(index)
}

fn column_letter(index: usize) -> String {
    let mut index = index;
    let mut name = String::new();
    while index > 0 {
        let remainder = (index - 1) % 26;
        name.insert(0, (b'A' + remainder as u8) as char);
        index = (index - 1) / 26;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::api::model::ToolCall;

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("feline-lua-{tag}-{stamp}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn run(dir: &Path, name: &str, arguments: &str) -> String {
        let call = ToolCall {
            id: "call".to_owned(),
            name: name.to_owned(),
            arguments: arguments.to_owned(),
        };
        workspace::execute(dir, &call).output
    }

    fn run_script(dir: &Path, source: &str) -> String {
        fs::write(dir.join("script.lua"), source).expect("write script");
        run(dir, workspace::LUA_TOOL, r#"{"path":"script.lua"}"#)
    }

    fn read_docx_part(path: &Path, name: &str) -> String {
        let file = fs::File::open(path).expect("open docx");
        let mut archive = zip::ZipArchive::new(file).expect("open zip");
        let mut entry = archive.by_name(name).expect("part exists");
        let mut text = String::new();
        entry.read_to_string(&mut text).expect("read part");
        text
    }

    fn write_docx(path: &Path, parts: &[(&str, &str)]) {
        let file = fs::File::create(path).expect("create docx");
        let mut writer = zip::ZipWriter::new(file);
        let options =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in parts {
            writer.start_file(*name, options).expect("start part");
            writer.write_all(content.as_bytes()).expect("write part");
        }
        writer.finish().expect("finish docx");
    }

    #[test]
    fn lua_download_refuses_what_it_cannot_safely_fetch() {
        let dir = temp_dir("download");
        let source = r#"
local ok, err = pcall(download, "file:///etc/passwd")
print(ok, err)
local _, escape = pcall(download, "https://example.com/x.bin", "../escape.bin")
print(escape)
local _, cap = pcall(download, "https://example.com/x.bin", "x.bin", { max_bytes = -1 })
print(cap)
print(type(download))
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("Unsupported URL scheme"), "{output}");
        assert!(output.contains("may not contain"), "{output}");
        assert!(output.contains("max_bytes"), "{output}");
        assert!(output.contains("function"), "{output}");
        assert!(!dir.join("x.bin").exists(), "nothing is written: {output}");
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_png(path: &Path, width: u32, height: u32) {
        let picture =
            ::image::RgbaImage::from_pixel(width, height, ::image::Rgba([10, 120, 200, 255]));
        picture.save(path).expect("write png");
    }

    #[test]
    fn lua_resizes_and_exports_pictures() {
        let dir = temp_dir("image");
        write_png(&dir.join("in.png"), 32, 16);
        let source = r#"
local h = image.open('in.png')
local s = h:size()
print(s.width, s.height, s.format)
print(h:resize(8, 4, { filter = 'bilinear' }):save('small.png'))
print(h:resize(64, 16):save('wide.png'))
print(h:resize(nil, 32, { filter = 'nearest' }):save('tall.jpg', { quality = 90 }))
local cut = h:crop(4, 2, 8, nil)
print(cut:size().width, cut:size().height)
print(cut:save('cut.png'))
local small = image.size('small.png')
print(small.width, small.height, small.format)
local _, escape = pcall(image.open, '../../escape.png')
print(escape)
local _, outside = pcall(function()
  h:crop(32, 0)
end)
print(outside)
local _, filter = pcall(function()
  h:resize(8, nil, { filter = 'cubic' })
end)
print(filter)
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("32\t16\tpng"), "{output}");
        assert!(output.contains("small.png"), "{output}");
        assert!(output.contains("8\t4\tpng"), "{output}");
        assert!(output.contains("Unknown filter"), "{output}");
        assert!(output.contains("may not contain"), "{output}");
        assert!(output.contains("8\t14"), "the crop is 8 wide and runs to the bottom: {output}");
        assert!(output.contains("only 32 px wide"), "{output}");

        assert_eq!(::image::image_dimensions(dir.join("small.png")).expect("small dims"), (8, 4));
        assert_eq!(::image::image_dimensions(dir.join("cut.png")).expect("cut dims"), (8, 14));
        assert_eq!(::image::image_dimensions(dir.join("wide.png")).expect("wide dims"), (64, 16));
        assert_eq!(::image::image_dimensions(dir.join("tall.jpg")).expect("tall dims"), (64, 32));
        let tall = fs::read(dir.join("tall.jpg")).expect("read jpg");
        assert!(tall.starts_with(&[0xFF, 0xD8]), "the .jpg path yields a real JPEG");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_builds_a_docx_with_the_full_baseline() {
        let dir = temp_dir("docx-baseline");
        let source = r##"
local d = docx.from_markdown("baseline.docx", "# 标题\n\n正文段落。")
print(table.concat(d:parts(), " "))
print(d:save())
"##;
        let output = run_script(&dir, source);
        assert!(output.contains("docProps/core.xml"), "{output}");
        assert!(output.contains("word/settings.xml"), "{output}");
        let styles = read_docx_part(&dir.join("baseline.docx"), "word/styles.xml");
        assert!(styles.contains("<w:sz w:val=\"24\"/>"), "{styles}");
        assert!(styles.contains("<w:sz w:val=\"21\"/>"), "{styles}");
        assert!(styles.contains("w:line=\"360\""), "{styles}");
        assert!(styles.contains("w:eastAsia=\"zh-CN\""), "{styles}");
        let document = read_docx_part(&dir.join("baseline.docx"), "word/document.xml");
        assert!(document.contains("<w:pgSz w:w=\"11906\" w:h=\"16838\"/>"), "{document}");
        assert!(document.contains("w:left=\"1800\""), "{document}");
        let core = read_docx_part(&dir.join("baseline.docx"), "docProps/core.xml");
        assert!(core.contains("<dc:title>标题</dc:title>"), "{core}");
        let settings = read_docx_part(&dir.join("baseline.docx"), "word/settings.xml");
        assert!(settings.contains("w:updateFields"), "{settings}");
        let rels = read_docx_part(&dir.join("baseline.docx"), "word/_rels/document.xml.rels");
        assert!(rels.contains("relationships/settings"), "{rels}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_builds_spreadsheets_with_typed_cells() {
        let dir = temp_dir("xlsx");
        let source = r#"
local book = xlsx.create("scores.xlsx", {{"Name", "Score"}, {"Ada", 42}, {"Linus", 37.5}, {"Empty", nil, true}})
local second = book:add_sheet("Notes", {{"Item", "Done"}, {"Write", true}}, false)
print(book:save(), second)
print(table.concat(book:parts(), " "))
local reopened = xlsx.open("scores.xlsx")
print(reopened:read("xl/workbook.xml"):find("Notes", 1, true) ~= nil)
print(reopened:add_sheet("Third", {{"A"}}, true))
print(reopened:save())
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("scores.xlsx\tNotes"), "{output}");
        assert!(output.contains("xl/worksheets/sheet2.xml"), "{output}");
        assert!(output.contains("true"), "{output}");
        assert!(output.contains("Third"), "{output}");
        let workbook = read_docx_part(&dir.join("scores.xlsx"), "xl/workbook.xml");
        assert!(workbook.contains("name=\"Sheet1\""), "{workbook}");
        assert!(workbook.contains("name=\"Notes\""), "{workbook}");
        assert!(workbook.contains("r:id=\"rIdSheet2\""), "{workbook}");
        let first = read_docx_part(&dir.join("scores.xlsx"), "xl/worksheets/sheet1.xml");
        assert!(first.contains("<c r=\"B2\"><v>42</v></c>"), "{first}");
        assert!(first.contains("<c r=\"B3\"><v>37.5</v></c>"), "{first}");
        assert!(first.contains("t=\"inlineStr\"><is><t>Name</t>"), "{first}");
        let second_sheet = read_docx_part(&dir.join("scores.xlsx"), "xl/worksheets/sheet2.xml");
        assert!(second_sheet.contains("<c r=\"B2\" t=\"b\"><v>1</v></c>"), "{second_sheet}");
        assert!(!second_sheet.contains("s=\"1\""), "{second_sheet}");
        let rels = read_docx_part(&dir.join("scores.xlsx"), "xl/_rels/workbook.xml.rels");
        assert!(rels.contains("Target=\"worksheets/sheet2.xml\""), "{rels}");
        assert!(rels.contains("rIdStyles"), "{rels}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_formats_spreadsheet_sheets() {
        let dir = temp_dir("xlsx-formats");
        let source = r##"
local book = xlsx.create("budget.xlsx",
  { {"Item", "Cost"}, {"Rent", 1200}, {"Food", 345.5} },
  { widths = { A = 22, B = 14 }, formats = { B = "0.00" }, freeze = 1 })
print(book:save())
print(book:add_sheet("Totals",
  { {"Sum"}, { { f = "SUM(Sheet1!B2:B3)", v = 1545.5 } } },
  true, { widths = { 1, 10 }, merges = { "A1:B1" }, formats = { A = "0.00" } }))
print(book:save())
local ok, err = pcall(function()
  book:add_sheet("Bad", { {"x"} }, true, { merges = { "A1:B" } })
end)
print(ok, err)
"##;
        let output = run_script(&dir, source);
        assert!(output.contains("budget.xlsx"), "{output}");
        assert!(output.contains("Totals"), "{output}");
        assert!(output.contains("false"), "{output}");
        assert!(output.contains("cell range"), "{output}");

        let first = read_docx_part(&dir.join("budget.xlsx"), "xl/worksheets/sheet1.xml");
        for expected in [
            "<pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/>",
            "<cols><col min=\"1\" max=\"1\" width=\"22\" customWidth=\"1\"/>",
            "<col min=\"2\" max=\"2\" width=\"14\" customWidth=\"1\"/>",
            "<c r=\"B2\" s=\"2\"><v>1200</v></c>",
        ] {
            assert!(first.contains(expected), "missing {expected}: {first}");
        }
        let second = read_docx_part(&dir.join("budget.xlsx"), "xl/worksheets/sheet2.xml");
        for expected in [
            "<mergeCells count=\"1\"><mergeCell ref=\"A1:B1\"/></mergeCells>",
            "<c r=\"A2\" s=\"2\"><f>SUM(Sheet1!B2:B3)</f><v>1545.5</v></c>",
        ] {
            assert!(second.contains(expected), "missing {expected}: {second}");
        }
        let styles = read_docx_part(&dir.join("budget.xlsx"), "xl/styles.xml");
        assert!(styles.contains("<numFmt numFmtId=\"164\" formatCode=\"0.00\"/>"), "{styles}");
        assert!(styles.contains("<cellXfs count=\"3\">"), "{styles}");
        assert!(styles.contains("<xf numFmtId=\"164\""), "{styles}");
        assert!(styles.contains("fontId=\"1\""), "{styles}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_exposes_clock_metrics_and_ranged_reads() {
        let dir = temp_dir("runtime-helpers");
        let source = r#"
print(time.iso(0))
local d = time.date(1700000000)
print(d.year, d.month, d.day, d.weekday, d.yearday)
print(type(time.now()))
print(docx.measure("一二三四五六七八九十", 12))
local points, lines = docx.measure("一二三四五六七八九十", 12, 60)
print(points, lines)
local doc = docx.create("probe.docx", "hello")
print("head", #doc:read("word/document.xml", 1, 20))
print("past", #doc:read("word/document.xml", 1 + #doc:read("word/document.xml"), nil))
print(doc:save())
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("1970-01-01T00:00:00Z"), "{output}");
        assert!(output.contains("2023\t11\t14\t2\t318"), "{output}");
        assert!(output.contains("number"), "{output}");
        assert!(output.contains("120\tnil"), "{output}");
        assert!(output.contains("120\t2"), "{output}");
        assert!(output.contains("head\t20"), "{output}");
        assert!(output.contains("past\t0"), "{output}");
        assert!(output.contains("probe.docx"), "{output}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_adds_fields_and_pictures() {
        let dir = temp_dir("fields");
        // A 640x480 PNG header is enough; the writer never decodes pixels.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        fs::write(dir.join("logo.png"), &png).expect("write png");

        let source = r##"
local d = docx.from_markdown("fields.docx", "# Title\n\nBody")
print(d:add_toc(2, "Contents"))
print(d:set_header("Quarterly report"))
print(d:set_footer("Acme", true))
print(d:add_page_break())
print(d:add_picture("logo.png", { width_cm = 5 }))
print(d:save())
local ordered = docx.create("ordered.docx", "BODY\nTAIL")
print(ordered:add_page_break("<w:p><w:r><w:t xml:space=\"preserve\">TAIL</w:t></w:r></w:p>"))
print(ordered:save())
print(table.concat(d:parts(), " "))
local deck = pptx.create("pic.pptx")
print(deck:add_slide({ shapes = { { kind = "picture", path = "logo.png", cx = pptx.inches(2) } } }))
print(deck:save())
print(table.concat(deck:parts(), " "))
"##;
        let output = run_script(&dir, source);
        assert!(output.contains("fields.docx"), "{output}");
        assert!(output.contains("word/media/image1.png"), "{output}");
        assert!(output.contains("pic.pptx"), "{output}");

        let document = read_docx_part(&dir.join("fields.docx"), "word/document.xml");
        assert!(document.contains("TOC \\o \"1-2\""), "{document}");
        assert!(
            document.contains("<w:headerReference w:type=\"default\" r:id=\"rIdHeader\"/>"),
            "{document}"
        );
        assert!(
            document.contains("<w:footerReference w:type=\"default\" r:id=\"rIdFooter\"/>"),
            "{document}"
        );
        assert!(document.contains("<w:br w:type=\"page\"/>"), "{document}");
        assert!(document.contains("<wp:extent cx=\"1800000\" cy=\"1350000\"/>"), "{document}");
        assert!(document.contains("<pic:blipFill>"), "{document}");

        let header = read_docx_part(&dir.join("fields.docx"), "word/header1.xml");
        assert!(header.contains("Quarterly report"), "{header}");
        let footer = read_docx_part(&dir.join("fields.docx"), "word/footer1.xml");
        assert!(footer.contains("Acme") && footer.contains("NUMPAGES"), "{footer}");

        let slide = read_docx_part(&dir.join("pic.pptx"), "ppt/slides/slide1.xml");
        assert!(slide.contains("<p:pic>"), "{slide}");
        assert!(slide.contains("<a:blip r:embed=\"rIdImage1\"/>"), "{slide}");
        let types = read_docx_part(&dir.join("pic.pptx"), "[Content_Types].xml");
        assert!(types.contains("Extension=\"png\""), "{types}");

        let ordered = read_docx_part(&dir.join("ordered.docx"), "word/document.xml");
        let body = ordered.find(">BODY<").expect("body");
        let page = ordered.find("<w:br w:type=\"page\"/>").expect("page break");
        let tail = ordered.find(">TAIL<").expect("tail");
        assert!(body < page && page < tail, "the break must sit before its marker: {ordered}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_places_blocks_by_index() {
        let dir = temp_dir("anchors");
        let source = r#"
local d = docx.create("anchors.docx", "ALPHA\nBETA\nGAMMA")
local blocks = d:blocks()
print(#blocks, blocks[1].kind, blocks[1].text, blocks[4].kind)
print(d:add_page_break(3))
print(d:add_toc(2, nil, 2))
print(d:save())
local ok, err = pcall(function() return d:add_page_break(0) end)
print(ok, err)
local ok2, err2 = pcall(function() return d:add_page_break(9) end)
print(ok2, err2)
local table_doc = docx.from_markdown("blocks.docx", '# H\n\nText\n\n| a | b |\n|---|---|\n| 1 | 2 |\n')
for i, block in ipairs(table_doc:blocks()) do print(i, block.kind, block.text) end
print(table_doc:save())
"#;
        let output = run_script(&dir, source);
        // Three paragraphs and the trailing section properties.
        assert!(output.contains("4\tparagraph\tALPHA\tsection"), "{output}");
        assert!(output.contains("start at 1"), "{output}");
        assert!(output.contains("out of range"), "{output}");
        assert!(output.contains("table\ta | b"), "{output}");

        let document = read_docx_part(&dir.join("anchors.docx"), "word/document.xml");
        let beta = document.find(">BETA<").expect("beta");
        let gamma = document.find(">GAMMA<").expect("gamma");
        let toc = document.find("TOC \\o \"1-2\"").expect("toc");
        let page = document.find("<w:br w:type=\"page\"/>").expect("page break");
        assert!(toc < beta, "the toc must precede block 2: {document}");
        assert!(beta < page && page < gamma, "the break must precede block 3: {document}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_writes_raw_bytes() {
        let dir = temp_dir("bytes");
        let source = r#"
ws.write_bytes("raw.bin", string.char(0, 255, 10))
print(ws.exists("raw.bin"))
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("true"), "{output}");
        assert_eq!(fs::read(dir.join("raw.bin")).expect("raw.bin"), vec![0, 255, 10]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_builds_decks_with_escaped_slide_text() {
        let dir = temp_dir("pptx");
        let source = r#"
local deck = pptx.create("talk.pptx")
print(deck:add_slide("Feline & <Friends>", "Local-first\nRust core"))
print(deck:add_slide(nil, {"only body"}))
print(deck:save())
print(table.concat(deck:parts(), " "))
local reopened = pptx.open("talk.pptx")
print(reopened:read("ppt/presentation.xml"):find("rIdSlide2", 1, true) ~= nil)
print(reopened:add_slide("Added later", "through open"))
print(reopened:save())
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("1"), "{output}");
        assert!(output.contains("talk.pptx"), "{output}");
        assert!(output.contains("ppt/theme/theme1.xml"), "{output}");
        let added = read_docx_part(&dir.join("talk.pptx"), "ppt/slides/slide3.xml");
        assert!(added.contains("Added later"), "{added}");
        let presentation = read_docx_part(&dir.join("talk.pptx"), "ppt/presentation.xml");
        assert_eq!(presentation.matches("<p:sldId ").count(), 3, "{presentation}");
        assert!(presentation.contains("r:id=\"rIdSlide2\""), "{presentation}");
        let first = read_docx_part(&dir.join("talk.pptx"), "ppt/slides/slide1.xml");
        assert!(first.contains("Feline &amp; &lt;Friends&gt;"), "{first}");
        assert_eq!(first.matches("<a:p>").count(), 3, "{first}");
        let rels = read_docx_part(&dir.join("talk.pptx"), "ppt/slides/_rels/slide1.xml.rels");
        assert!(rels.contains("slideLayout"), "{rels}");
        let second = read_docx_part(&dir.join("talk.pptx"), "ppt/slides/slide2.xml");
        assert!(second.contains("only body"), "{second}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_builds_slides_from_a_shape_spec() {
        let dir = temp_dir("pptx-spec");
        let source = r##"
local deck = pptx.create("shapes.pptx")
local number = deck:add_slide({
  background = "#1F3864",
  shapes = {
    { kind = "rect", x = 0, y = 0, cx = pptx.inches(1), cy = pptx.points(6), fill = "E9B44C" },
    { kind = "roundRect", x = pptx.inches(1), y = pptx.inches(1),
      cx = pptx.inches(2), cy = pptx.inches(1),
      fill = "#4472C4", line = "DFE5EE", line_width = 12700, radius = 4000 },
    { kind = "text", x = pptx.inches(1), y = pptx.inches(3),
      cx = pptx.inches(4), cy = pptx.inches(1), anchor = "ctr",
      paragraphs = {
        { runs = { { t = "01", size = 26, bold = true, color = "E9B44C" },
                   { t = " Three formats", size = 22, bold = true, color = "1F3864" } },
          align = "ctr", line = 1.2, before = 6, after = 8 },
        { t = "Body copy", size = 14, bullet = "-", indent = 240000 },
      } },
  },
})
print(deck:save(), number, pptx.slide_size().width)
"##;
        let output = run_script(&dir, source);
        assert!(output.contains("1\t12192000"), "{output}");
        let slide = read_docx_part(&dir.join("shapes.pptx"), "ppt/slides/slide1.xml");
        for expected in [
            "<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"1F3864\"/></a:solidFill>",
            "<a:prstGeom prst=\"roundRect\">",
            "<a:gd name=\"adj\" fmla=\"val 4000\"/>",
            "<a:srgbClr val=\"4472C4\"/>",
            "<a:ln w=\"12700\">",
            "anchor=\"ctr\"",
            "algn=\"ctr\"",
            "<a:spcPct val=\"120000\"/>",
            "<a:spcBef><a:spcPts val=\"600\"/></a:spcBef>",
            "<a:spcAft><a:spcPts val=\"800\"/></a:spcAft>",
            "marL=\"240000\" indent=\"-240000\"",
            "<a:buChar char=\"-\"/>",
            "<a:t>01</a:t>",
            "<a:t> Three formats</a:t>",
            "<a:t>Body copy</a:t>",
            "<a:off x=\"0\" y=\"0\"/><a:ext cx=\"914400\" cy=\"76200\"/>",
        ] {
            assert!(slide.contains(expected), "missing {expected}: {slide}");
        }
        assert_eq!(slide.matches("<p:sp>").count(), 3, "{slide}");
        assert!(
            !slide.contains("name=\"Title\""),
            "a shapes spec must not add an automatic title: {slide}"
        );
        let invalid = run_script(
            &dir,
            r##"
local deck = pptx.create("bad.pptx")
local ok, err = pcall(function()
  deck:add_slide({ shapes = { { kind = "text", x = 0, y = 0, cx = 1, cy = 1, color = "red" } } })
end)
print(ok, err)
local ok2, err2 = pcall(function()
  deck:add_slide({ title = "Beside shapes", shapes = { { kind = "rect", x = 0, y = 0, cx = 1, cy = 1 } } })
end)
print(ok2, err2)
"##,
        );
        assert!(invalid.contains("false"), "{invalid}");
        assert!(invalid.contains("six-digit hex"), "{invalid}");
        assert!(invalid.contains("draws its own layout"), "{invalid}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_packs_and_unpacks_archives() {
        let dir = temp_dir("zip");
        let source = r#"
ws.write("Documents/a.txt", "alpha")
ws.write("Documents/nested/b.txt", "beta")
local z = zip.pack("Documents", "backup.zip")
print(z:extract("Trash/backup"))
local built = zip.create("bundle.zip")
built:write("hello.txt", "hi")
print(built:save())
"#;
        let output = run_script(&dir, source);
        assert_eq!(output, "2\nbundle.zip");
        assert_eq!(fs::read_to_string(dir.join("Trash/backup/a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(dir.join("Trash/backup/nested/b.txt")).unwrap(), "beta");
        assert_eq!(read_docx_part(&dir.join("bundle.zip"), "hello.txt"), "hi");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_reads_spreadsheets_and_decks_back() {
        let dir = temp_dir("office-read");
        write_png(&dir.join("logo.png"), 8, 8);
        let source = r#"
local book = xlsx.create("scores.xlsx", {{"Name", "Score"}, {"Ada", 42}, {"Linus", 37.5}, {"Done", true}})
book:save()
local opened = xlsx.open("scores.xlsx")
print(opened:add_sheet("Totals", {{"Sum"}, {{ f = "SUM(Sheet1!B2:B3)", v = 79.5 }}}, true))
opened:save()

local h = xlsx.open("scores.xlsx")
local names = h:sheets()
print(#names, names[1], names[2])
local rows = h:rows()
print(#rows, rows[1][1], rows[2][2], rows[3][2], rows[4][2])
local totals = h:rows("Totals")
print(totals[2][1])
print(h:to_csv("Totals"))

local deck = pptx.create("talk.pptx")
deck:add_slide("Feline", "Local-first chat\nRust core")
deck:add_slide("Next", "Picture below")
deck:add_slide({ shapes = { { kind = "picture", path = "logo.png", x = 0, y = 0 } } })
deck:save()

local d = pptx.open("talk.pptx")
local slides = d:slides()
print(#slides, slides[1].title, slides[1].shapes, slides[2].title)
print(slides[3].has_picture, slides[3].title == "")
print(d:slide_size().width)
print(d:to_text())
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("Totals"), "{output}");
        assert!(output.contains("2\tSheet1\tTotals"), "{output}");
        assert!(output.contains("4\tName\t42\t37.5\ttrue"), "{output}");
        assert!(output.contains("=SUM(Sheet1!B2:B3)"), "{output}");
        assert!(output.contains("Sum\n79.5"), "{output}");
        assert!(output.contains("3\tFeline\t2\tNext"), "{output}");
        assert!(output.contains("true\ttrue"), "{output}");
        assert!(output.contains("12192000"), "{output}");
        assert!(output.contains("# Slide 1: Feline"), "{output}");
        assert!(output.contains("Local-first chat"), "{output}");
        assert!(output.contains("[picture]"), "{output}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_lists_archive_entries_and_adds_files() {
        let dir = temp_dir("zip-entries");
        let source = r#"
ws.write("Documents/a.txt", "alpha")
local built = zip.create("bundle.zip")
print(built:add_file("Documents/a.txt", "docs/a.txt"))
built:save()
local opened = zip.open("bundle.zip")
local entries = opened:entries()
print(#entries, entries[1].name, entries[1].size)
"#;
        let output = run_script(&dir, source);
        assert_eq!(output, "docs/a.txt\n1\tdocs/a.txt\t5");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_examples_run_cleanly() {
        // The Android raw resources are the source of truth for the seeds copied into Scripts/.
        // Running them here keeps the examples honest as the API evolves.
        const MD2DOCX: &str =
            include_str!("../../../../ui-android/app/src/main/res/raw/example_md2docx.lua");
        const TABLE_TO_XLSX: &str =
            include_str!("../../../../ui-android/app/src/main/res/raw/example_table_to_xlsx.lua");
        const SLIDES_TO_PPTX: &str =
            include_str!("../../../../ui-android/app/src/main/res/raw/example_slides_to_pptx.lua");
        const ARCHIVE_ROUNDTRIP: &str = include_str!(
            "../../../../ui-android/app/src/main/res/raw/example_archive_roundtrip.lua"
        );
        const IMAGE_RESIZE: &str =
            include_str!("../../../../ui-android/app/src/main/res/raw/example_image_resize.lua");

        let dir = temp_dir("examples");
        for folder in ["Scripts", "Documents", "Trash"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        fs::write(dir.join("Scripts/md2docx.lua"), MD2DOCX).unwrap();
        fs::write(dir.join("Scripts/table_to_xlsx.lua"), TABLE_TO_XLSX).unwrap();
        fs::write(dir.join("Scripts/slides_to_pptx.lua"), SLIDES_TO_PPTX).unwrap();
        fs::write(dir.join("Scripts/archive_roundtrip.lua"), ARCHIVE_ROUNDTRIP).unwrap();
        fs::write(dir.join("Scripts/image_resize.lua"), IMAGE_RESIZE).unwrap();
        fs::write(
            dir.join("Documents/report.md"),
            "# Quarterly Report\n\nBody paragraph with **bold** text.\n",
        )
        .unwrap();
        fs::write(dir.join("Documents/table.csv"), "Name,Score\nAda,42\nLinus,37.5\n").unwrap();
        fs::write(
            dir.join("Documents/talk.md"),
            "# Feline\nLocal-first chat\nRust core + Compose UI\n\n# Next\nSpreadsheets\nPresentations\n",
        )
        .unwrap();
        write_png(&dir.join("Documents/photo.png"), 32, 16);

        let docx = run(
            &dir,
            workspace::LUA_TOOL,
            r#"{"path":"Scripts/md2docx.lua","args":["Documents/report.md","Documents/report.docx"]}"#,
        );
        assert!(docx.contains("Documents/report.docx"), "{docx}");
        assert!(!docx.contains("FAIL"), "{docx}");

        let xlsx = run(
            &dir,
            workspace::LUA_TOOL,
            r#"{"path":"Scripts/table_to_xlsx.lua","args":["Documents/table.csv","Documents/table.xlsx"]}"#,
        );
        assert!(xlsx.contains("Documents/table.xlsx"), "{xlsx}");

        let pptx = run(
            &dir,
            workspace::LUA_TOOL,
            r#"{"path":"Scripts/slides_to_pptx.lua","args":["Documents/talk.md","Documents/talk.pptx"]}"#,
        );
        assert!(pptx.contains("2 slides"), "{pptx}");

        let zip = run(
            &dir,
            workspace::LUA_TOOL,
            r#"{"path":"Scripts/archive_roundtrip.lua","args":["Documents","Documents/backup.zip","Trash/backup"]}"#,
        );
        assert!(zip.contains("packed:"), "{zip}");
        assert!(zip.contains("Trash/backup"), "{zip}");
        assert!(dir.join("Trash/backup/report.md").exists(), "extracted report");

        let image = run(
            &dir,
            workspace::LUA_TOOL,
            r#"{"path":"Scripts/image_resize.lua","args":["Documents/photo.png","64","Documents/photo-small.jpg"]}"#,
        );
        assert!(image.contains("source:"), "{image}");
        assert!(image.contains("saved:\tDocuments/photo-small.jpg"), "{image}");
        assert_eq!(
            ::image::image_dimensions(dir.join("Documents/photo-small.jpg")).expect("thumb"),
            (64, 32)
        );
        assert_eq!(
            ::image::image_dimensions(dir.join("Documents/photo-square.png")).expect("square"),
            (160, 160)
        );
        assert_eq!(
            ::image::image_dimensions(dir.join("Documents/photo-cut.png")).expect("cut"),
            (16, 12)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_prints_and_returns_values() {
        let dir = temp_dir("print");
        let printed = run_script(&dir, r#"print("hello", 1 + 1)"#);
        assert_eq!(printed, "hello\t2");

        let returned = run_script(&dir, "return 1 + 2");
        assert_eq!(returned, "3");

        let table = run_script(&dir, r#"return { a = 1, b = 2 }"#);
        assert!(table.contains("a = 1"), "{table}");
        assert!(table.contains("b = 2"), "{table}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_runs_inline_source_without_a_file() {
        let dir = temp_dir("inline");
        fs::write(dir.join("a.txt"), "alpha").unwrap();

        let inline = run(
            &dir,
            workspace::LUA_TOOL,
            r#"{"source":"print(arg[0], ws.read('a.txt'), arg[1], ...)","args":["one","two"]}"#,
        );
        assert_eq!(inline, "inline.lua\talpha\tone\tone\ttwo");
        assert!(!dir.join("inline.lua").exists(), "no script file is written");

        let both = run(&dir, workspace::LUA_TOOL, r#"{"path":"a.lua","source":"print(1)"}"#);
        assert!(both.contains("not both"), "{both}");

        let neither = run(&dir, workspace::LUA_TOOL, "{}");
        assert!(neither.contains("inline Lua text"), "{neither}");

        let broken = run(&dir, workspace::LUA_TOOL, r#"{"source":"local x = "}"#);
        assert!(broken.contains("inline.lua"), "an inline error names its chunk: {broken}");
        assert!(broken.contains("Error"), "{broken}");

        let call = ToolCall {
            id: "call".to_owned(),
            name: workspace::LUA_TOOL.to_owned(),
            arguments: r#"{"source":"while true do end"}"#.to_owned(),
        };
        let stopped = workspace::execute_until(&dir, &call, &|| true).output;
        assert_eq!(stopped, "[stopped]");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_receives_script_arguments() {
        let dir = temp_dir("args");
        fs::write(dir.join("script.lua"), "print(arg[0], arg[1], arg[2], ...)").unwrap();
        let passed =
            run(&dir, workspace::LUA_TOOL, r#"{"path":"script.lua","args":["first","second"]}"#);
        assert_eq!(passed, "script.lua\tfirst\tsecond\tfirst\tsecond");

        let missing = run(&dir, workspace::LUA_TOOL, r#"{"path":"script.lua"}"#);
        assert_eq!(missing, "script.lua\tnil\tnil");

        let invalid = run(&dir, workspace::LUA_TOOL, r#"{"path":"script.lua","args":"nope"}"#);
        assert!(invalid.contains("array of strings"), "{invalid}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_workspace_files_round_trip() {
        let dir = temp_dir("ws");
        let source = r#"
ws.write("docs/a.txt", "hello world\nsecond line\n")
print(ws.read("docs/a.txt"))
print(ws.edit("docs/a.txt", "second", "next"))
print(ws.exists("docs/a.txt"), ws.exists("docs/missing.txt"))
print(ws.read("docs/a.txt"))
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("hello world\nsecond line"), "{output}");
        assert!(output.contains("\n1\n"), "{output}");
        assert!(output.contains("true\tfalse"), "{output}");
        assert!(output.contains("hello world\nnext line"), "{output}");
        assert_eq!(fs::read_to_string(dir.join("docs/a.txt")).unwrap(), "hello world\nnext line\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_lists_and_greps_workspace_files() {
        let dir = temp_dir("list-grep");
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(dir.join("docs/a.txt"), "alpha\nneedle here\n").unwrap();
        let source = r#"
local entries, truncated = ws.list(".", true)
for _, entry in ipairs(entries) do
	print(entry.path, entry.dir, entry.symlink, entry.size)
end
print(truncated)
local matches = ws.grep("needle", "docs")
print(#matches)
print(matches[1].path, matches[1].line, matches[1].text)
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("docs/a.txt\tfalse\tfalse\t18"), "{output}");
        assert!(output.contains("\nfalse\n"), "{output}");
        assert!(output.contains("docs/a.txt\t2\tneedle here"), "{output}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_creates_docx_from_scratch() {
        let dir = temp_dir("docx-create");
        let source = r#"
local d = docx.create("fresh.docx", "Hello & <world>\nsecond line")
local xml = d:read("word/document.xml")
d:write("word/document.xml", xml:gsub("second line", "edited"))
print(d:save())
local box = docx.create("box.docx")
print(box:save())
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("fresh.docx"), "{output}");
        assert!(output.contains("box.docx"), "{output}");
        let xml = read_docx_part(&dir.join("fresh.docx"), "word/document.xml");
        assert!(xml.contains("Hello &amp; &lt;world&gt;"), "{xml}");
        assert!(xml.contains("edited"), "{xml}");
        assert!(!xml.contains("second line"), "{xml}");
        let content_types = read_docx_part(&dir.join("fresh.docx"), "[Content_Types].xml");
        assert!(content_types.contains("wordprocessingml.document.main+xml"), "{content_types}");
        assert!(content_types.contains("/word/styles.xml"), "{content_types}");
        let styles = read_docx_part(&dir.join("fresh.docx"), "word/styles.xml");
        assert!(styles.contains("w:styleId=\"Normal\""), "{styles}");
        let doc_rels = read_docx_part(&dir.join("fresh.docx"), "word/_rels/document.xml.rels");
        assert!(doc_rels.contains("relationships/styles"), "{doc_rels}");
        let rels = read_docx_part(&dir.join("fresh.docx"), "_rels/.rels");
        assert!(rels.contains("officeDocument"), "{rels}");
        let box_xml = read_docx_part(&dir.join("box.docx"), "word/document.xml");
        assert!(box_xml.contains("<w:p/>"), "{box_xml}");
        assert!(box_xml.contains("<w:sectPr>"), "{box_xml}");

        fs::write(dir.join("dup.lua"), r#"docx.create("fresh.docx")"#).unwrap();
        let duplicate = run(&dir, workspace::LUA_TOOL, r#"{"path":"dup.lua"}"#);
        assert!(duplicate.starts_with("Error:"), "{duplicate}");
        assert!(duplicate.contains("already exists"), "{duplicate}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_converts_markdown_to_docx() {
        let dir = temp_dir("markdown");
        let source = r#"
local md = [==[
# Guide

Intro with **bold**, *italic*, ~~gone~~, `inline` and a [link](https://example.com/a?b=1&c=2).
Literal <tag> & text.

- first
- second
  - nested

1. one
2. two

- [ ] todo
- [x] done

> quoted text

---

```rust
let x = 1 < 2;
```

| Name | Value |
| :--- | ---: |
| A & B | 1 |
]==]
local d = docx.from_markdown("guide.docx", md)
print(d:save())
"#;
        let output = run_script(&dir, source);
        assert_eq!(output, "guide.docx");
        let xml = read_docx_part(&dir.join("guide.docx"), "word/document.xml");
        for expected in [
            "<w:outlineLvl w:val=\"0\"/>",
            ">Guide<",
            "<w:b/>",
            "Intro with ",
            "<w:i/>",
            "<w:strike/>",
            "<w:rFonts w:ascii=\"Consolas\"",
            ">inline<",
            "<w:hyperlink r:id=\"rId2\">",
            ">link<",
            ">Literal <",
            ">&lt;tag&gt;<",
            "> &amp; text.<",
            "<w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"1\"/>",
            "<w:ind w:left=\"1080\" w:hanging=\"360\"/>",
            "<w:numId w:val=\"1\"/>",
            "☐ ",
            "☒ ",
            "w:val=\"single\" w:sz=\"18\"",
            "<w:bottom w:val=\"single\" w:sz=\"6\"",
            "let x = 1 &lt; 2;",
            "<w:tbl>",
            "<w:tblHeader/>",
            "<w:jc w:val=\"right\"/>",
            "A &amp; B",
            "<w:gridCol",
        ] {
            assert!(xml.contains(expected), "missing {expected}: {xml}");
        }
        assert!(xml.contains("<w:pStyle w:val=\"Heading1\"/>"));
        assert!(xml.contains("<w:rStyle w:val=\"Hyperlink\"/>"));
        let rels = read_docx_part(&dir.join("guide.docx"), "word/_rels/document.xml.rels");
        assert!(rels.contains("relationships/styles"), "{rels}");
        assert!(rels.contains("relationships/hyperlink"), "{rels}");
        assert!(rels.contains("Target=\"https://example.com/a?b=1&amp;c=2\""), "{rels}");
        assert!(rels.contains("TargetMode=\"External\""), "{rels}");
        assert!(rels.contains("relationships/numbering"), "{rels}");
        let numbering = read_docx_part(&dir.join("guide.docx"), "word/numbering.xml");
        for expected in [
            "<w:num w:numId=\"1\">",
            "<w:num w:numId=\"2\">",
            "<w:numFmt w:val=\"bullet\"/>",
            "<w:numFmt w:val=\"decimal\"/>",
            "<w:lvlText w:val=\"%1.\"/>",
        ] {
            assert!(numbering.contains(expected), "missing {expected}: {numbering}");
        }
        let styles = read_docx_part(&dir.join("guide.docx"), "word/styles.xml");
        assert!(styles.contains("w:eastAsia=\"Microsoft YaHei\""), "{styles}");
        assert!(styles.contains("w:styleId=\"Heading1\""), "{styles}");

        fs::write(dir.join("dup.lua"), r#"docx.from_markdown("guide.docx", "nope")"#).unwrap();
        let duplicate = run(&dir, workspace::LUA_TOOL, r#"{"path":"dup.lua"}"#);
        assert!(duplicate.starts_with("Error:"), "{duplicate}");
        assert!(duplicate.contains("already exists"), "{duplicate}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_generates_docx_with_cjk_styles() {
        let dir = temp_dir("docx-cjk");
        let source = r##"
local d = docx.from_markdown("cjk.docx", "# 标题\n\n中文正文。\n日本語のテキスト。")
print(d:save())
"##;
        let output = run_script(&dir, source);
        assert_eq!(output, "cjk.docx");
        let styles = read_docx_part(&dir.join("cjk.docx"), "word/styles.xml");
        assert!(styles.contains("w:eastAsia=\"Microsoft YaHei\""), "{styles}");
        assert!(styles.contains("w:styleId=\"Normal\""), "{styles}");
        assert!(styles.contains("w:styleId=\"Heading1\""), "{styles}");
        let xml = read_docx_part(&dir.join("cjk.docx"), "word/document.xml");
        assert!(xml.contains("<w:pStyle w:val=\"Heading1\"/>"), "{xml}");
        assert!(xml.contains("标题"), "{xml}");
        assert!(xml.contains("中文正文。"), "{xml}");
        assert!(xml.contains("日本語のテキスト。"), "{xml}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_converts_docx_to_markdown() {
        let dir = temp_dir("extract-markdown");
        let source = r#"
local md = [==[
# Guide

Intro with **bold**, *italic*, ~~gone~~, `inline` and a [link](https://example.com/a?b=1&c=2).

- first
- second
  - nested

1. one

- [ ] todo
- [x] done

> quoted text

---

```rust
let x = 1 < 2;
```

| Name | Value |
| :--- | ---: |
| A & B | 1 |
]==]
docx.from_markdown("guide.docx", md):save()
ws.write("converted.md", docx.to_markdown("guide.docx"))
local d = docx.open("guide.docx")
local xml = d:read("word/document.xml")
d:write("word/document.xml", (xml:gsub("Guide", "Handbook")))
print(d:to_markdown())
"#;
        let output = run_script(&dir, source);
        let converted = fs::read_to_string(dir.join("converted.md")).expect("converted markdown");
        for expected in [
            "# Guide",
            "Intro with **bold**, *italic*, ~~gone~~, `inline` and a [link](https://example.com/a?b=1&c=2).",
            "- first",
            "- second",
            "  - nested",
            "1. one",
            "- [ ] todo",
            "- [x] done",
            "> quoted text",
            "\n\n---\n\n",
            "```rust\nlet x = 1 < 2;\n```",
            "| Name | Value |\n| --- | --- |\n| A & B | 1 |",
        ] {
            assert!(converted.contains(expected), "missing {expected}: {converted}");
        }
        assert!(output.contains("# Handbook"), "{output}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_fences_keep_their_language_and_stay_separate() {
        let dir = temp_dir("fence-language");
        let source = r##"
local md = "# Fences\n\n```lua\nalpha()\n```\n\n```python\nbeta()\n```\n\n```\ngamma()\n```\n"
docx.from_markdown("fences.docx", md):save()
local out = docx.to_markdown("fences.docx")
print(out)
ws.write("again.md", out)
docx.from_markdown("again.docx", out):save()
print(docx.to_markdown("again.docx") == out)
"##;
        let output = run_script(&dir, source);
        for expected in ["```lua\nalpha()\n```", "```python\nbeta()\n```", "```\ngamma()\n```"] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        assert!(output.contains("true"), "not idempotent: {output}");
        let xml = read_docx_part(&dir.join("fences.docx"), "word/document.xml");
        assert!(xml.contains("<w:pStyle w:val=\"FelineCode-6c7561\"/>"));
        assert!(xml.contains("<w:pStyle w:val=\"FelineCode-707974686f6e\"/>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_read_bytes_returns_the_stored_text() {
        let dir = temp_dir("read-bytes");
        let source = r#"
ws.write("crlf.txt", "ada,36\r\ngrace,45\r\n")
local exact = ws.read_bytes("crlf.txt")
print(#exact, exact:find("\r\n", 1, true) ~= nil)
print(#ws.read("crlf.txt"), ws.read("crlf.txt"))
print(#ws.read_bytes("crlf.txt", 4, 6))
print(ws.edit("crlf.txt", exact, "done"))
print(ws.read_bytes("crlf.txt"))
"#;
        let output = run_script(&dir, source);
        assert_eq!(output, "18\ttrue\n15\tada,36\ngrace,45\n3\n1\ndone");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_list_round_trip_keeps_formatting_and_ordering() {
        let dir = temp_dir("list-round-trip");
        let source = r#"
local md = "- **From:** agent\n- plain item\n1. **Step one**\n2. step two\n"
docx.from_markdown("lists.docx", md):save()
print(docx.to_markdown("lists.docx"))
"#;
        let output = run_script(&dir, source);
        for expected in ["- **From:** agent", "- plain item", "1. **Step one**", "2. step two"] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_extracts_markdown_from_word_styles() {
        let dir = temp_dir("extract-styles");
        write_docx(
            &dir.join("styled.docx"),
            &[
                (
                    "word/document.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Subtitle</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>item</w:t></w:r></w:p><w:p><w:r><w:t>plain &amp; safe</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#,
                ),
                (
                    "word/_rels/document.xml.rels",
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"></Relationships>"#,
                ),
            ],
        );
        let output = run_script(&dir, r#"print(docx.to_markdown("styled.docx"))"#);
        for expected in ["## Subtitle", "  - item", "plain & safe"] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_edits_docx_directly() {
        let dir = temp_dir("docx");
        write_docx(
            &dir.join("report.docx"),
            &[
                ("word/document.xml", "<w:document><w:body>hello</w:body></w:document>"),
                ("[Content_Types].xml", "<Types/>"),
            ],
        );
        let source = r#"
local d = docx.open("report.docx")
local parts = d:parts()
print(#parts, parts[1])
local xml = d:read("word/document.xml")
print(xml)
local updated = xml:gsub("hello", "goodbye")
d:write("word/document.xml", updated)
print(d:save())
if not pcall(function() return d:read("missing.xml") end) then
	print("missing part is an error")
end
d:write("word/extra.xml", "<x/>")
print(d:save("copy.docx"))
local copy = docx.open("copy.docx")
print(copy:read("word/extra.xml"))
"#;
        let output = run_script(&dir, source);
        assert!(output.contains("2\tword/document.xml"), "{output}");
        assert!(output.contains("word/document.xml"), "{output}");
        assert!(output.contains("report.docx"), "{output}");
        assert!(output.contains("copy.docx"), "{output}");
        assert!(output.contains("missing part is an error"), "{output}");
        assert!(output.contains("<x/>"), "{output}");
        assert!(read_docx_part(&dir.join("report.docx"), "word/document.xml").contains("goodbye"));
        assert!(read_docx_part(&dir.join("copy.docx"), "word/document.xml").contains("goodbye"));
        assert_eq!(read_docx_part(&dir.join("copy.docx"), "word/extra.xml"), "<x/>");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_sandbox_blocks_host_access_and_escapes() {
        let dir = temp_dir("sandbox");
        let os = run_script(&dir, r#"print(os.time)"#);
        assert!(os.starts_with("Error:"), "{os}");
        assert!(os.contains("not available in this sandbox"), "{os}");
        let io = run_script(&dir, r#"print(io.open("x"))"#);
        assert!(io.contains("not available in this sandbox"), "{io}");
        let require = run_script(&dir, r#"require("x")"#);
        assert!(require.contains("not available in this sandbox"), "{require}");
        let loadfile = run_script(&dir, r#"loadfile("x")"#);
        assert!(loadfile.starts_with("Error:"), "{loadfile}");

        let parent = run_script(&dir, r#"ws.read("../secret")"#);
        assert!(parent.starts_with("Error:"), "{parent}");
        assert!(parent.contains("may not contain"), "{parent}");
        let absolute = run_script(&dir, r#"ws.write("/etc/passwd", "x")"#);
        assert!(absolute.contains("relative"), "{absolute}");
        let caught = run_script(
            &dir,
            r#"
local ok, err = pcall(function() return ws.read("../secret") end)
print(ok, err)
"#,
        );
        assert!(caught.contains("false\t"), "{caught}");
        assert!(caught.contains("may not contain"), "{caught}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_limits_stop_runaway_scripts() {
        let dir = temp_dir("limits");
        let timed = run_script(&dir, "while true do end");
        assert!(timed.contains("time limit"), "{timed}");

        let memory = run_script(
            &dir,
            r#"local t = {} local i = 0 while true do i = i + 1 t[i] = string.rep("x", 1024) end"#,
        );
        assert!(memory.to_lowercase().contains("memory"), "{memory}");

        fs::write(dir.join("script.lua"), "while true do end").unwrap();
        let call = ToolCall {
            id: "call".to_owned(),
            name: workspace::LUA_TOOL.to_owned(),
            arguments: r#"{"path":"script.lua"}"#.to_owned(),
        };
        let stopped = workspace::execute_until(&dir, &call, &|| true).output;
        assert_eq!(stopped, "[stopped]");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_abort_cannot_be_caught_by_pcall() {
        let dir = temp_dir("pcall-abort");
        let output = run_script(
            &dir,
            r#"
while true do
	pcall(function() while true do end end)
end
"#,
        );
        assert!(output.contains("time limit"), "{output}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_help_lists_the_extensions_api() {
        let dir = temp_dir("help");
        let index = run_script(
            &dir,
            r#"
print(help())
local ok, err = pcall(help, "slides")
print(ok, err)
"#,
        );
        assert!(
            !index.contains("output truncated"),
            "the index must fit the output cap: {} chars",
            index.chars().count()
        );
        for expected in ["general", "ws", "download", "docx", "zip", "xlsx", "pptx", "arg[1]"] {
            assert!(index.contains(expected), "missing {expected}: {index}");
        }
        assert!(index.contains("Unknown help section"), "{index}");

        let sections: [(&str, &[&str]); 7] = [
            ("general", &["arg[1]", "time table", "Limits"]),
            (
                "ws",
                &[
                    "ws.read",
                    "ws.write",
                    "ws.write_bytes",
                    "ws.edit",
                    "ws.list",
                    "ws.grep",
                    "ws.delete",
                    "ws.move",
                    "ws.exists",
                ],
            ),
            ("download", &["download(url", "max_bytes", "overwrite"]),
            (
                "docx",
                &[
                    "docx.open",
                    "docx.from_markdown",
                    "docx.to_markdown",
                    "h:parts",
                    "h:blocks",
                    "h:save",
                    "h:to_markdown",
                    "Examples:",
                ],
            ),
            ("zip", &["zip.pack", "h:extract"]),
            ("xlsx", &["xlsx.create", "h:add_sheet"]),
            ("pptx", &["pptx.create", "h:add_slide"]),
        ];
        for (name, expected) in sections {
            let output = run_script(&dir, &format!("print(help(\"{name}\"))"));
            assert!(
                !output.contains("output truncated"),
                "help({name}) must fit the output cap: {} chars",
                output.chars().count()
            );
            for token in expected {
                assert!(output.contains(token), "missing {token} in help({name}): {output}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_errors_report_the_script_and_output_is_capped() {
        let dir = temp_dir("errors");
        fs::write(dir.join("broken.lua"), "local =").unwrap();
        let broken = run(&dir, workspace::LUA_TOOL, r#"{"path":"broken.lua"}"#);
        assert!(broken.starts_with("Error:"), "{broken}");
        assert!(broken.contains("broken.lua"), "{broken}");

        let missing = run(&dir, workspace::LUA_TOOL, r#"{"path":"missing.lua"}"#);
        assert!(missing.starts_with("Error:"), "{missing}");

        let long = run_script(&dir, r#"print(string.rep("x", 9000))"#);
        assert!(long.contains("more characters"), "{}", &long[..long.len().min(80)]);
        assert!(long.chars().count() <= 8000, "{}", long.chars().count());

        // The marker accounts for everything print() produced but could not show:
        // shown characters plus the reported remainder must equal the payload
        // (plus the newline print adds), and the whole result stays within the cap.
        for size in [16_400usize, 19_000, 20_500] {
            let capped = run_script(&dir, &format!(r#"print(string.rep("x", {size}))"#));
            assert_eq!(capped.chars().count(), 8000, "size {size}");
            let (shown, marker) =
                capped.split_once("\n… (").unwrap_or_else(|| panic!("no marker: {capped}"));
            let reported: usize = marker
                .trim_end_matches(" more characters)")
                .parse()
                .unwrap_or_else(|_| panic!("bad marker: {marker}"));
            assert_eq!(shown.chars().count() + reported, size + 1, "size {size}");
        }

        let partial = run_script(&dir, "print('first')\nprint('second')\nerror('boom')");
        assert!(partial.starts_with("first\nsecond"), "{partial}");
        assert!(partial.contains("Error:"), "{partial}");

        let empty = run_script(&dir, "local x = 1");
        assert_eq!(empty, "[no output]");

        let _ = fs::remove_dir_all(&dir);
    }
}
