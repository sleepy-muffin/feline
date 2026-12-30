//! Network transfers for the Lua sandbox.
//!
//! Scripts cannot open sockets of their own; this installs the one transfer they
//! get. `download` is deliberately wget-shaped rather than a body-returning
//! `fetch`: the reason a script reaches the network is usually to obtain bytes the
//! host tables then work on (a picture to look at, an archive to unpack, an API
//! response to parse), and a 60 MB file has no business sitting in a Lua string.
//! Everything lands inside the workspace, through the same path guard as `ws.write`.

use std::fs;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Lua, Result, Table};

use crate::utils::tools;
use crate::utils::workspace::Workspace;

use super::budget::Budget;
use super::host_error;

/// Below this a transfer is not worth starting.
const DOWNLOAD_SHORTEST_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn install(
    lua: &Lua,
    globals: &Table,
    ws: &Workspace,
    cancelled: &'static dyn Fn() -> bool,
    budget: &Rc<Budget>,
) -> Result<()> {
    let ws = Workspace::clone(ws);
    let budget = Rc::clone(budget);
    let download = lua
        .create_function(move |lua, arguments| transfer(lua, &ws, cancelled, &budget, arguments))?;
    globals.set("download", download)?;
    Ok(())
}

fn transfer(
    lua: &Lua,
    ws: &Workspace,
    cancelled: &'static dyn Fn() -> bool,
    budget: &Budget,
    (url, path, options): (String, Option<String>, Option<Table>),
) -> Result<Table> {
    let timeout = timeout_option(&options)?;
    let max_bytes = max_bytes_option(&options)?;
    let overwrite = overwrite_option(&options)?;
    let headers = headers_option(&options)?;
    let raw = path.unwrap_or_else(|| default_name(&url));
    let target = ws.resolve_for_write(&raw).map_err(host_error)?;
    if target.is_dir() {
        return Err(host_error(format!("`{raw}` is a directory.")));
    }
    if !overwrite && target.exists() {
        return Err(host_error(format!(
            "`{raw}` already exists; pass `overwrite = true` to replace it."
        )));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            host_error(format!("Could not create parent directories for `{raw}`: {err}"))
        })?;
    }

    let started = Instant::now();
    let downloaded =
        tools::download_with_headers(&url, &target, timeout, max_bytes, &headers, cancelled);
    // A transfer is not script time. A five-minute download is already paid for by
    // its own timeout, so the clock must not then kill the script that asked for it
    // the moment the file is on disk.
    budget.excused(started.elapsed());
    let downloaded = downloaded.map_err(host_error)?;
    let info = lua.create_table()?;
    info.set("path", raw)?;
    info.set("bytes", downloaded.bytes as i64)?;
    info.set("status", i64::from(downloaded.status))?;
    info.set("content_type", downloaded.content_type)?;
    info.set("resumed", downloaded.resumed)?;
    info.set("skipped", downloaded.skipped as i64)?;
    Ok(info)
}

fn timeout_option(options: &Option<Table>) -> Result<Duration> {
    let Some(table) = options else {
        return Ok(tools::DOWNLOAD_DEFAULT_TIMEOUT);
    };
    match table.get::<Option<f64>>("timeout")? {
        Some(seconds) if seconds.is_finite() && seconds > 0.0 => {
            Ok(Duration::from_secs_f64(seconds.clamp(
                DOWNLOAD_SHORTEST_TIMEOUT.as_secs() as f64,
                tools::DOWNLOAD_TIMEOUT_LIMIT.as_secs() as f64,
            )))
        }
        Some(_) => Err(mlua::Error::runtime("`timeout` must be a positive number of seconds.")),
        None => Ok(tools::DOWNLOAD_DEFAULT_TIMEOUT),
    }
}

fn max_bytes_option(options: &Option<Table>) -> Result<u64> {
    let Some(table) = options else {
        return Ok(tools::DOWNLOAD_DEFAULT_MAX_BYTES);
    };
    match table.get::<Option<i64>>("max_bytes")? {
        Some(bytes) if bytes > 0 => Ok((bytes as u64).min(tools::DOWNLOAD_MAX_BYTES_LIMIT)),
        Some(_) => Err(mlua::Error::runtime("`max_bytes` must be a positive byte count.")),
        None => Ok(tools::DOWNLOAD_DEFAULT_MAX_BYTES),
    }
}

fn overwrite_option(options: &Option<Table>) -> Result<bool> {
    let Some(table) = options else {
        return Ok(true);
    };
    Ok(table.get::<Option<bool>>("overwrite")?.unwrap_or(true))
}

/// `options.headers = { ["Referer"] = "https://example.com", Accept = "*/*" }`
fn headers_option(options: &Option<Table>) -> Result<Vec<(String, String)>> {
    let Some(table) = options else {
        return Ok(Vec::new());
    };
    let Some(headers) = table.get::<Option<Table>>("headers")? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for pair in headers.pairs::<String, String>() {
        let (name, value) = pair.map_err(|err| {
            mlua::Error::runtime(format!("`headers` keys and values must be strings: {err}"))
        })?;
        out.push((name, value));
    }
    Ok(out)
}

/// wget's naming rule: the URL's last path segment, without the query or fragment.
/// A URL with no path has nothing to name the file after, so it gets a placeholder
/// instead of the host name.
fn default_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let after_scheme = path.split_once("://").map_or(path, |(_, rest)| rest);
    let Some((_, tail)) = after_scheme.split_once('/') else {
        return "download.bin".to_owned();
    };
    let last = tail.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if last.is_empty() || last == "." || last == ".." {
        "download.bin".to_owned()
    } else {
        last.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_names_its_file_wget_style() {
        assert_eq!(default_name("https://example.com/files/app-arm64.apk"), "app-arm64.apk");
        assert_eq!(default_name("https://example.com/api/report?id=5"), "report");
        assert_eq!(default_name("https://example.com/download/"), "download");
        assert_eq!(default_name("https://example.com"), "download.bin");
        assert_eq!(default_name("https://example.com/.."), "download.bin");
    }
}
