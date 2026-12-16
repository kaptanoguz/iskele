//! Folder Stack directory listing and sorting.

use std::cmp::Ordering;
use std::fs;
use std::path::Path;

use iskele_core::{Result, StackEntry};

use crate::io_at;

/// Sort key for a Folder Stack popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StackSort {
    /// Case-insensitive name, ascending.
    #[default]
    Name,
    /// Modification time, newest first.
    Modified,
}

/// Options for [`list_folder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackOptions {
    /// Include names that start with `.`.
    pub include_hidden: bool,
    /// List directories before files.
    pub directories_first: bool,
    /// Secondary ordering after the directory grouping.
    pub sort: StackSort,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            include_hidden: false,
            directories_first: true,
            sort: StackSort::Name,
        }
    }
}

impl StackOptions {
    /// Builds stack listing options.
    #[must_use]
    pub const fn new(include_hidden: bool, directories_first: bool, sort: StackSort) -> Self {
        Self {
            include_hidden,
            directories_first,
            sort,
        }
    }
}

/// Lists the immediate children of `path`.
///
/// Hidden names are skipped unless [`StackOptions::include_hidden`] is set.
/// Directories are grouped first when requested, then entries are ordered by name
/// or by modification time (newest first).
pub fn list_folder(path: &Path, options: StackOptions) -> Result<Vec<StackEntry>> {
    let meta = fs::metadata(path).map_err(|source| io_at(path, source))?;
    if !meta.is_dir() {
        return Err(iskele_core::IskeleError::Platform(format!(
            "{} is not a directory",
            path.display()
        )));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(path).map_err(|source| io_at(path, source))? {
        let entry = entry.map_err(|source| io_at(path, source))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !options.include_hidden && name.starts_with('.') {
            continue;
        }
        let child = entry.path();
        let Some(child_meta) = fs::metadata(&child)
            .ok()
            .or_else(|| fs::symlink_metadata(&child).ok())
        else {
            continue;
        };
        let is_dir = child_meta.is_dir();
        let icon = icon_name(&name, is_dir);
        entries.push(StackEntry {
            name,
            path: child,
            is_dir,
            size_bytes: if is_dir { 0 } else { child_meta.len() },
            modified_epoch: modified_epoch(&child_meta),
            icon_name: Some(icon),
        });
    }
    entries.sort_by(|left, right| compare_entries(left, right, options));
    Ok(entries)
}

fn compare_entries(left: &StackEntry, right: &StackEntry, options: StackOptions) -> Ordering {
    let directory_order = if options.directories_first {
        right.is_dir.cmp(&left.is_dir)
    } else {
        Ordering::Equal
    };
    let key_order = match options.sort {
        StackSort::Name => cmp_name(left, right),
        StackSort::Modified => right
            .modified_epoch
            .cmp(&left.modified_epoch)
            .then_with(|| cmp_name(left, right)),
    };
    directory_order
        .then(key_order)
        .then_with(|| left.path.cmp(&right.path))
}

fn cmp_name(left: &StackEntry, right: &StackEntry) -> Ordering {
    left.name
        .to_lowercase()
        .cmp(&right.name.to_lowercase())
        .then_with(|| left.name.cmp(&right.name))
}

fn modified_epoch(meta: &fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime()
}

fn icon_name(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "folder".to_owned();
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let icon = match ext.as_deref() {
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp") => "image-x-generic",
        Some("pdf") => "application-pdf",
        Some("desktop") => "application-x-desktop",
        Some("zip" | "tar" | "gz" | "tgz" | "7z" | "xz") => "package-x-generic",
        Some("mp3" | "ogg" | "wav" | "flac") => "audio-x-generic",
        Some("mp4" | "mkv" | "webm") => "video-x-generic",
        _ => "text-x-generic",
    };
    icon.to_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn stamp(path: &std::path::Path, secs: i64) {
        let modified = UNIX_EPOCH + Duration::from_secs(secs.unsigned_abs());
        fs::File::open(path)
            .expect("open")
            .set_modified(modified)
            .expect("mtime");
    }

    #[test]
    fn sorts_names_directories_first_and_hides_dotfiles() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("Downloads");
        fs::create_dir(&dir).expect("dir");
        fs::write(dir.join("b.txt"), b"hello").expect("b");
        fs::write(dir.join("A.PNG"), b"img").expect("a");
        fs::create_dir(dir.join("z_dir")).expect("z");
        fs::write(dir.join(".secret"), b"hidden").expect("secret");

        let listed = list_folder(&dir, StackOptions::default()).expect("list");
        let names: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["z_dir", "A.PNG", "b.txt"]);
        assert!(listed[0].is_dir);
        assert_eq!(listed[0].icon_name.as_deref(), Some("folder"));
        assert_eq!(listed[0].size_bytes, 0);
        assert_eq!(listed[1].icon_name.as_deref(), Some("image-x-generic"));
        assert_eq!(listed[2].size_bytes, 5);
        assert_eq!(listed[2].icon_name.as_deref(), Some("text-x-generic"));

        let with_hidden =
            list_folder(&dir, StackOptions::new(true, true, StackSort::Name)).expect("hidden");
        assert!(with_hidden.iter().any(|entry| entry.name == ".secret"));
    }

    #[test]
    fn modified_sort_keeps_directories_first_when_requested() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("stack");
        fs::create_dir(&dir).expect("dir");
        let older = dir.join("old.txt");
        let newer = dir.join("new.txt");
        let folder = dir.join("folder");
        fs::write(&older, b"old").expect("old");
        fs::write(&newer, b"new").expect("new");
        fs::create_dir(&folder).expect("folder");
        stamp(&older, 1_700_000_000);
        stamp(&newer, 1_700_000_100);
        stamp(&folder, 1_600_000_000);

        let grouped = list_folder(&dir, StackOptions::new(false, true, StackSort::Modified))
            .expect("grouped");
        let names: Vec<&str> = grouped.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["folder", "new.txt", "old.txt"]);
        assert_eq!(grouped[1].modified_epoch, 1_700_000_100);

        let flat =
            list_folder(&dir, StackOptions::new(false, false, StackSort::Modified)).expect("flat");
        let names: Vec<&str> = flat.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["new.txt", "old.txt", "folder"]);
    }

    #[test]
    fn rejects_files_and_missing_paths() {
        let root = tempfile::tempdir().expect("tempdir");
        let file = root.path().join("note.txt");
        fs::write(&file, b"x").expect("file");
        assert!(list_folder(&file, StackOptions::default()).is_err());
        assert!(list_folder(&root.path().join("missing"), StackOptions::default()).is_err());
    }
}
