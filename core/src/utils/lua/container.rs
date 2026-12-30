//! Generic ZIP/OPC container access for the Lua extension.
//!
//! A `.docx`, `.xlsx` and `.pptx` are all ZIP archives of XML and media parts,
//! and a plain `.zip` is the same shape. This module loads the parts of any
//! archive into memory, lets a script inspect, rewrite or remove them, writes
//! them back out, and can unpack an archive into the workspace.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use super::extract::{self, Element, Node};
use crate::utils::workspace::Workspace;

const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PACKAGE_ENTRIES: usize = 2000;

pub(crate) struct Container {
    workspace: Workspace,
    path: String,
    entries: Vec<(String, Vec<u8>)>,
}

impl Container {
    pub(crate) fn open(workspace: &Workspace, raw: &str) -> Result<Self, String> {
        let target = workspace.resolve_existing(raw)?;
        if target.is_dir() {
            return Err(format!("`{raw}` is a directory."));
        }
        let file =
            fs::File::open(&target).map_err(|err| format!("Could not open `{raw}`: {err}"))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|err| format!("Could not open `{raw}` as a ZIP archive: {err}"))?;
        let mut entries = Vec::new();
        let mut total = 0u64;
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|err| format!("Could not read ZIP entry: {err}"))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_owned();
            let remaining = MAX_PACKAGE_BYTES - total + 1;
            let mut data = Vec::new();
            (&mut entry)
                .take(remaining)
                .read_to_end(&mut data)
                .map_err(|err| format!("Could not read `{name}`: {err}"))?;
            if data.len() as u64 > MAX_PACKAGE_BYTES - total {
                return Err(format!("`{raw}` expands beyond {MAX_PACKAGE_BYTES} bytes."));
            }
            total += data.len() as u64;
            entries.push((name, data));
        }
        Ok(Self { workspace: workspace.clone(), path: raw.to_owned(), entries })
    }

    /// Write a new archive from the given parts and return its handle.
    pub(crate) fn from_entries(
        workspace: &Workspace,
        raw: &str,
        entries: Vec<(String, Vec<u8>)>,
    ) -> Result<Self, String> {
        let target = workspace.resolve_for_write(raw)?;
        if target.is_dir() {
            return Err(format!("`{raw}` is a directory."));
        }
        if target.exists() {
            return Err(format!("`{raw}` already exists; open it instead."));
        }
        if entries.len() > MAX_PACKAGE_ENTRIES {
            return Err(format!("`{raw}` would hold more than {MAX_PACKAGE_ENTRIES} parts."));
        }
        let container = Self { workspace: workspace.clone(), path: raw.to_owned(), entries };
        container.save(None)?;
        Ok(container)
    }

    /// Create an archive from every file under a workspace directory.
    pub(crate) fn pack(workspace: &Workspace, directory: &str, raw: &str) -> Result<Self, String> {
        let base = workspace.resolve_existing(directory)?;
        if !base.is_dir() {
            return Err(format!("`{directory}` is not a directory."));
        }
        let mut entries = Vec::new();
        let mut total = 0u64;
        collect_files(&base, &base, &mut entries, &mut total)?;
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        Self::from_entries(workspace, raw, entries)
    }

    pub(crate) fn parts(&self) -> Vec<String> {
        self.entries.iter().map(|(name, _)| name.clone()).collect()
    }

    /// Every part with its stored size, for scripts that want more than names.
    pub(crate) fn entries(&self) -> Vec<(String, u64)> {
        self.entries.iter().map(|(name, data)| (name.clone(), data.len() as u64)).collect()
    }

    pub(crate) fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub(crate) fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, data)| data.clone())
            .ok_or_else(|| format!("`{name}` is not a part of `{}`.", self.path))
    }

    pub(crate) fn write(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        validate_name(name)?;
        if let Some((_, existing)) = self.entries.iter_mut().find(|(key, _)| key == name) {
            *existing = data.to_vec();
        } else {
            self.entries.push((name.to_owned(), data.to_vec()));
        }
        Ok(())
    }

    pub(crate) fn remove(&mut self, name: &str) -> Result<(), String> {
        let index = self
            .entries
            .iter()
            .position(|(key, _)| key == name)
            .ok_or_else(|| format!("`{name}` is not a part of `{}`.", self.path))?;
        self.entries.remove(index);
        Ok(())
    }

    pub(crate) fn save(&self, dest: Option<&str>) -> Result<String, String> {
        let raw = dest.unwrap_or(&self.path);
        let target = self.workspace.resolve_for_write(raw)?;
        if target.is_dir() {
            return Err(format!("`{raw}` is a directory."));
        }
        if let Some(parent) = target.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                return Err(format!("Could not create parent directories for `{raw}`: {err}"));
            }
        }
        let file =
            fs::File::create(&target).map_err(|err| format!("Could not create `{raw}`: {err}"))?;
        let mut writer = zip::ZipWriter::new(file);
        let options =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &self.entries {
            writer
                .start_file(name.clone(), options)
                .map_err(|err| format!("Could not add `{name}` to archive: {err}"))?;
            writer
                .write_all(data)
                .map_err(|err| format!("Could not write `{name}` to archive: {err}"))?;
        }
        writer.finish().map_err(|err| format!("Could not finish archive: {err}"))?;
        Ok(self.workspace.relative_display(&target))
    }

    /// Unpack every part into a workspace directory, returning the file count.
    pub(crate) fn extract(&self, directory: &str) -> Result<usize, String> {
        let base = self.workspace.resolve_for_write(directory)?;
        if base.exists() && !base.is_dir() {
            return Err(format!("`{directory}` is not a directory."));
        }
        fs::create_dir_all(&base)
            .map_err(|err| format!("Could not create `{directory}`: {err}"))?;
        let mut count = 0usize;
        for (name, data) in &self.entries {
            validate_name(name)?;
            let target = base.join(name);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("Could not create `{name}`'s folder: {err}"))?;
            }
            fs::write(&target, data).map_err(|err| format!("Could not write `{name}`: {err}"))?;
            count += 1;
        }
        Ok(count)
    }
}

fn collect_files(
    root: &Path,
    directory: &Path,
    entries: &mut Vec<(String, Vec<u8>)>,
    total: &mut u64,
) -> Result<(), String> {
    let items = fs::read_dir(directory)
        .map_err(|err| format!("Could not read `{}`: {err}", directory.display()))?;
    for item in items {
        let item = item.map_err(|err| format!("Could not read a directory entry: {err}"))?;
        let path = item.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|err| format!("Could not inspect `{}`: {err}", path.display()))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_files(root, &path, entries, total)?;
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        if entries.len() >= MAX_PACKAGE_ENTRIES {
            return Err(format!("The folder holds more than {MAX_PACKAGE_ENTRIES} files."));
        }
        let name = path
            .strip_prefix(root)
            .map_err(|_| format!("`{}` left the folder.", path.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        validate_name(&name)?;
        let mut data =
            fs::read(&path).map_err(|err| format!("Could not read `{}`: {err}", path.display()))?;
        if *total + data.len() as u64 > MAX_PACKAGE_BYTES {
            data.clear();
            return Err(format!("The folder is larger than {MAX_PACKAGE_BYTES} bytes."));
        }
        *total += data.len() as u64;
        entries.push((name, data));
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') {
        return Err(format!("Invalid part name `{name}`."));
    }
    if name.split('/').any(|part| part.is_empty() || part == ".." || part == ".") {
        return Err(format!("Invalid part name `{name}`."));
    }
    Ok(())
}

/// The relationships part that belongs to `part`, e.g. `xl/_rels/workbook.xml.rels`.
pub(crate) fn relationship_part(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((folder, name)) => format!("{folder}/_rels/{name}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

/// Resolve an OPC relationship target against the folder of the part that owns it.
pub(crate) fn resolve_target(part: &str, target: &str) -> String {
    let target = target.trim();
    if target.is_empty() {
        return String::new();
    }
    let joined = if target.starts_with('/') {
        target.trim_start_matches('/').to_owned()
    } else {
        match part.rsplit_once('/') {
            Some((folder, _)) if !folder.is_empty() => format!("{folder}/{target}"),
            _ => target.to_owned(),
        }
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    segments.join("/")
}

/// The `Id -> Target` map of a part's relationships; empty when the part has no
/// relationships part or it cannot be parsed.
pub(crate) fn read_relationships(package: &Container, part: &str) -> HashMap<String, String> {
    let mut relationships = HashMap::new();
    let rels = relationship_part(part);
    let Ok(data) = package.read(&rels) else { return relationships };
    let Ok(source) = String::from_utf8(data) else { return relationships };
    let Ok(root) = extract::parse_xml(&source) else { return relationships };
    collect_relationships(&root, &mut relationships);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("feline-container-{tag}-{stamp}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn archives_round_trip_through_pack_and_extract() {
        let dir = temp_dir("round-trip");
        let workspace = Workspace::new(&dir, false).expect("workspace");
        fs::create_dir_all(dir.join("docs/nested")).unwrap();
        fs::write(dir.join("docs/a.txt"), "alpha").unwrap();
        fs::write(dir.join("docs/nested/b.txt"), "beta").unwrap();
        let packed = Container::pack(&workspace, "docs", "bundle.zip").expect("pack");
        assert_eq!(packed.parts(), vec!["a.txt", "nested/b.txt"]);

        let opened = Container::open(&workspace, "bundle.zip").expect("open");
        let extracted = opened.extract("out").expect("extract");
        assert_eq!(extracted, 2);
        assert_eq!(fs::read_to_string(dir.join("out/a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(dir.join("out/nested/b.txt")).unwrap(), "beta");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extraction_refuses_to_escape_the_workspace() {
        let dir = temp_dir("escape");
        let workspace = Workspace::new(&dir, false).expect("workspace");
        let file = fs::File::create(dir.join("evil.zip")).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::FileOptions::default();
        writer.start_file("../escape.txt", options).unwrap();
        writer.write_all(b"nope").unwrap();
        writer.finish().unwrap();

        // The archive cannot even be loaded: part names are validated on extract,
        // so a hostile name is rejected before a byte leaves the workspace.
        let opened = Container::open(&workspace, "evil.zip").expect("open");
        let error = opened.extract("out").expect_err("escaping name");
        assert!(error.contains("Invalid part name"), "{error}");
        assert!(!dir.join("escape.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relationship_targets_resolve_against_their_part() {
        assert_eq!(
            resolve_target("xl/workbook.xml", "worksheets/sheet1.xml"),
            "xl/worksheets/sheet1.xml"
        );
        assert_eq!(
            resolve_target("ppt/presentation.xml", "slides/slide2.xml"),
            "ppt/slides/slide2.xml"
        );
        assert_eq!(
            resolve_target("ppt/slides/slide1.xml", "../media/image1.png"),
            "ppt/media/image1.png"
        );
        assert_eq!(resolve_target("xl/workbook.xml", "/xl/styles.xml"), "xl/styles.xml");
        assert_eq!(resolve_target("a.xml", "b.xml"), "b.xml");
        assert_eq!(resolve_target("a.xml", ""), "");
        assert_eq!(relationship_part("xl/workbook.xml"), "xl/_rels/workbook.xml.rels");
    }
}
