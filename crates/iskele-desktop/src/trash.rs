//! Freedesktop Trash (`$XDG_DATA_HOME/Trash`) inspection, trashing, and emptying.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use iskele_core::{Result, TrashService, TrashState};

use crate::io_at;
use crate::scanner::xdg_data_home;

/// One file or directory currently sitting in a Freedesktop trash folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashItem {
    /// Display name, usually the original file name.
    pub name: String,
    /// Name of the entry inside `files/` (may include a collision suffix).
    pub trashed_name: String,
    /// Absolute path of the trashed payload.
    pub path: PathBuf,
    /// Original location recorded in `.trashinfo`, when present.
    pub original_path: Option<PathBuf>,
    /// Deletion time as a Unix timestamp, or `0` when unknown.
    pub deleted_epoch: i64,
    /// Payload size in bytes. Directories are summed recursively.
    pub size_bytes: u64,
    /// Whether the payload is a directory.
    pub is_dir: bool,
}

/// Home-directory Freedesktop trash (`~/.local/share/Trash` unless `XDG_DATA_HOME` is set).
///
/// Files on the same filesystem are renamed into `files/` and described by a
/// `.trashinfo` file. Files on another filesystem use that volume's `.Trash/$uid`
/// or `.Trash-$uid` directory, per the trash spec. The implementation does not
/// create a trash directory on `/`.
#[derive(Debug, Clone)]
pub struct FreedesktopTrash {
    home: PathBuf,
}

impl Default for FreedesktopTrash {
    fn default() -> Self {
        Self {
            home: default_trash_dir(),
        }
    }
}

impl FreedesktopTrash {
    /// Uses `home` as the trash root (`files/` and `info/` are created on demand).
    #[must_use]
    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    fn select_root(&self, path: &Path) -> Result<PathBuf> {
        let file_dev = device_of(path)?;
        if let Some(anchor) = deepest_existing(&self.home) {
            if device_of(&anchor).ok() == Some(file_dev) {
                return Ok(self.home.clone());
            }
        } else {
            return Ok(self.home.clone());
        }
        match mount_point(path) {
            Some(top) if is_usable_topdir(&top) => volume_trash_dir(&top, current_uid()),
            _ => Err(iskele_core::IskeleError::Platform(format!(
                "cannot create a trash directory for {}",
                path.display()
            ))),
        }
    }
}

impl TrashService for FreedesktopTrash {
    fn state(&self) -> Result<TrashState> {
        if !self.home.exists() {
            return Ok(empty_state());
        }
        let files = self.home.join("files");
        let info = self.home.join("info");
        let info_count = count_with_suffix(&info, ".trashinfo")?;
        let files_count = count_entries(&files)?;
        let item_count = info_count.max(files_count);
        let total_bytes = if files.exists() {
            sum_bytes(&files)?
        } else {
            0
        };
        Ok(TrashState {
            item_count,
            total_bytes,
            is_empty: item_count == 0,
        })
    }

    fn empty_trash(&self) -> Result<()> {
        clear_children(&self.home.join("files"))?;
        clear_children(&self.home.join("info"))?;
        Ok(())
    }

    fn move_to_trash(&self, path: &Path) -> Result<()> {
        if fs::symlink_metadata(path).is_err() {
            return Err(iskele_core::IskeleError::NotFound(
                path.display().to_string(),
            ));
        }
        let original = absolute_path(path)?;
        let trash_abs = absolute_path(&self.home).unwrap_or_else(|_| self.home.clone());
        if original.starts_with(&trash_abs) {
            return Err(iskele_core::IskeleError::Platform(format!(
                "{} is already inside the trash",
                path.display()
            )));
        }
        let root = self.select_root(path)?;
        place_in_trash(&root, path, &original)
    }
}

impl FreedesktopTrash {
    /// Lists trashed items, newest deletion first.
    ///
    /// A missing trash directory yields an empty list. Entries without a
    /// `.trashinfo` file are still returned, using filesystem metadata.
    pub fn list_items(&self) -> Result<Vec<TrashItem>> {
        let files = self.home.join("files");
        if !files.exists() {
            return Ok(Vec::new());
        }
        let info_dir = self.home.join("info");
        let mut items = Vec::new();
        for entry in fs::read_dir(&files).map_err(|source| io_at(&files, source))? {
            let entry = entry.map_err(|source| io_at(&files, source))?;
            let trashed_name = entry.file_name().to_string_lossy().into_owned();
            if trashed_name.is_empty() {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|source| io_at(&path, source))?;
            let is_dir = meta.is_dir() && !meta.file_type().is_symlink();
            let info = read_trashinfo(&info_dir.join(format!("{trashed_name}.trashinfo")));
            let original_path = info
                .as_ref()
                .and_then(|parsed| parsed.original_path.clone());
            let name = original_path
                .as_ref()
                .and_then(|original| original.file_name())
                .map(|value| value.to_string_lossy().into_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| trashed_name.clone());
            let deleted_epoch = info.as_ref().map_or_else(
                || modified_epoch(&meta),
                |parsed| {
                    if parsed.deleted_epoch > 0 {
                        parsed.deleted_epoch
                    } else {
                        modified_epoch(&meta)
                    }
                },
            );
            items.push(TrashItem {
                name,
                trashed_name,
                path,
                original_path,
                deleted_epoch,
                size_bytes: sum_bytes(&entry.path()).unwrap_or(0),
                is_dir,
            });
        }
        items.sort_by(|left, right| {
            right
                .deleted_epoch
                .cmp(&left.deleted_epoch)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        Ok(items)
    }

    /// Restores a trashed item to its original path, or a unique sibling if that path exists.
    pub fn restore_item(&self, trashed_name: &str) -> Result<PathBuf> {
        if trashed_name.is_empty()
            || trashed_name.contains('/')
            || trashed_name == "."
            || trashed_name == ".."
        {
            return Err(iskele_core::IskeleError::NotFound(trashed_name.to_owned()));
        }
        let source = self.home.join("files").join(trashed_name);
        if fs::symlink_metadata(&source).is_err() {
            return Err(iskele_core::IskeleError::NotFound(
                source.display().to_string(),
            ));
        }
        let info_path = self
            .home
            .join("info")
            .join(format!("{trashed_name}.trashinfo"));
        let original = read_trashinfo(&info_path)
            .and_then(|parsed| parsed.original_path)
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(trashed_name)
            });
        let destination = unique_restore_path(&original);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|source_err| io_at(parent, source_err))?;
        }
        fs::rename(&source, &destination).map_err(|source_err| io_at(&source, source_err))?;
        if info_path.exists() {
            let _ = fs::remove_file(&info_path);
        }
        Ok(destination)
    }
}

struct TrashInfo {
    original_path: Option<PathBuf>,
    deleted_epoch: i64,
}

fn read_trashinfo(path: &Path) -> Option<TrashInfo> {
    let text = fs::read_to_string(path).ok()?;
    let mut original_path = None;
    let mut deleted_epoch = 0;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Path=") {
            let decoded = percent_decode(value.trim());
            if !decoded.is_empty() {
                original_path = Some(PathBuf::from(decoded));
            }
        } else if let Some(value) = line.strip_prefix("DeletionDate=") {
            deleted_epoch = parse_deletion_epoch(value.trim());
        }
    }
    Some(TrashInfo {
        original_path,
        deleted_epoch,
    })
}

fn parse_deletion_epoch(value: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .and_then(|naive| naive.and_local_timezone(chrono::Local).single())
        .map_or(0, |stamp| stamp.timestamp())
}

fn modified_epoch(meta: &fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime()
}

fn unique_restore_path(original: &Path) -> PathBuf {
    if !original.exists() {
        return original.to_path_buf();
    }
    let parent = original.parent().unwrap_or_else(|| Path::new("."));
    let stem = original.file_stem().map_or_else(
        || "restored".to_owned(),
        |value| value.to_string_lossy().into_owned(),
    );
    let extension = original
        .extension()
        .map(|value| value.to_string_lossy().into_owned());
    for index in 1..10_000 {
        let file_name = match &extension {
            Some(ext) if !ext.is_empty() => format!("{stem} (restored {index}).{ext}"),
            _ => format!("{stem} (restored {index})"),
        };
        let candidate = parent.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem} (restored {})", std::process::id()))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[index + 1]), hex_val(bytes[index + 2])) {
                out.push((hi << 4) | lo);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[must_use]
pub fn default_trash_dir() -> PathBuf {
    xdg_data_home()
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("Trash")
}

fn empty_state() -> TrashState {
    TrashState {
        item_count: 0,
        total_bytes: 0,
        is_empty: true,
    }
}

fn place_in_trash(trash_root: &Path, original: &Path, original_abs: &Path) -> Result<()> {
    let files = trash_root.join("files");
    let info = trash_root.join("info");
    create_private_dir(trash_root)?;
    create_private_dir(&files)?;
    create_private_dir(&info)?;
    let base = original
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| name != "." && name != "..")
        .ok_or_else(|| iskele_core::IskeleError::NotFound(original.display().to_string()))?;
    let dest_name = unique_name(&files, &info, &base);
    let dest = files.join(&dest_name);
    if let Err(source) = fs::rename(original, &dest) {
        return Err(io_at(original, source));
    }
    if let Err(err) = write_trashinfo(&info, &dest_name, original_abs) {
        let _ = fs::rename(&dest, original);
        return Err(err);
    }
    Ok(())
}

fn write_trashinfo(info_dir: &Path, trashed_name: &str, original: &Path) -> Result<()> {
    let info_path = info_dir.join(format!("{trashed_name}.trashinfo"));
    let encoded = percent_encode(&original.to_string_lossy());
    let body = format!(
        "[Trash Info]\nPath={encoded}\nDeletionDate={}\n",
        deletion_stamp()
    );
    fs::write(&info_path, body).map_err(|source| io_at(&info_path, source))
}

fn deletion_stamp() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn unique_name(files_dir: &Path, info_dir: &Path, original: &str) -> String {
    if name_free(files_dir, info_dir, original) {
        return original.to_owned();
    }
    for index in 1..10_000 {
        let candidate = format!("{original}.{index}");
        if name_free(files_dir, info_dir, &candidate) {
            return candidate;
        }
    }
    format!("{original}.{}", std::process::id())
}

fn name_free(files_dir: &Path, info_dir: &Path, name: &str) -> bool {
    !files_dir.join(name).exists() && !info_dir.join(format!("{name}.trashinfo")).exists()
}

fn create_private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.recursive(true);
    builder.create(path).map_err(|source| io_at(path, source))?;
    let mut permissions = fs::metadata(path)
        .map_err(|source| io_at(path, source))?
        .permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(path, permissions).map_err(|source| io_at(path, source))?;
    Ok(())
}

pub(crate) fn volume_trash_dir(topdir: &Path, uid: u32) -> Result<PathBuf> {
    let shared = topdir.join(".Trash");
    if sticky_shared_trash(&shared)? {
        let dest = shared.join(uid.to_string());
        create_private_dir(&dest)?;
        return Ok(dest);
    }
    let dest = topdir.join(format!(".Trash-{uid}"));
    create_private_dir(&dest)?;
    Ok(dest)
}

fn sticky_shared_trash(path: &Path) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(io_at(path, err)),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(false);
    }
    Ok(meta.permissions().mode() & 0o1000 != 0)
}

fn count_with_suffix(dir: &Path, suffix: &str) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut count = 0;
    for entry in fs::read_dir(dir).map_err(|source| io_at(dir, source))? {
        let entry = entry.map_err(|source| io_at(dir, source))?;
        if entry.file_name().to_string_lossy().ends_with(suffix) {
            count += 1;
        }
    }
    Ok(count)
}

fn count_entries(dir: &Path) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut count = 0;
    for entry in fs::read_dir(dir).map_err(|source| io_at(dir, source))? {
        entry.map_err(|source| io_at(dir, source))?;
        count += 1;
    }
    Ok(count)
}

fn sum_bytes(path: &Path) -> Result<u64> {
    let meta = fs::symlink_metadata(path).map_err(|source| io_at(path, source))?;
    if meta.file_type().is_symlink() {
        return Ok(meta.len());
    }
    if meta.is_dir() {
        let mut total = 0_u64;
        for entry in fs::read_dir(path).map_err(|source| io_at(path, source))? {
            let entry = entry.map_err(|source| io_at(path, source))?;
            total = total.saturating_add(sum_bytes(&entry.path())?);
        }
        return Ok(total);
    }
    Ok(meta.len())
}

fn clear_children(dir: &Path) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(|source| io_at(dir, source))? {
        let entry = entry.map_err(|source| io_at(dir, source))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|source| io_at(&path, source))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            fs::remove_dir_all(&path).map_err(|source| io_at(&path, source))?;
        } else {
            fs::remove_file(&path).map_err(|source| io_at(&path, source))?;
        }
    }
    Ok(())
}

fn device_of(path: &Path) -> Result<u64> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|source| io_at(path, source))?;
    Ok(meta.dev())
}

fn deepest_existing(path: &Path) -> Option<PathBuf> {
    let mut current = path.to_path_buf();
    loop {
        if current.exists() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn mount_point(path: &Path) -> Option<PathBuf> {
    let dev = device_of(path).ok()?;
    let mut current = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    loop {
        let Some(parent) = current.parent() else {
            return Some(current);
        };
        if parent.as_os_str().is_empty() {
            return Some(current);
        }
        let parent_dev = device_of(parent).ok()?;
        if parent_dev != dev {
            return Some(current);
        }
        current = parent.to_path_buf();
    }
}

fn is_usable_topdir(path: &Path) -> bool {
    path.is_absolute() && path != Path::new("/")
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|source| io_at(path, source))
}

fn current_uid() -> u32 {
    let Ok(text) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    uid_from_status(&text).unwrap_or(0)
}

fn uid_from_status(text: &str) -> Option<u32> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse().ok());
        }
    }
    None
}

fn percent_encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        if is_unreserved(byte) || byte == b'/' {
            out.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

const fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use iskele_core::TrashService;

    use super::*;

    #[test]
    fn moves_files_and_directories_then_empties() {
        let root = tempfile::tempdir().expect("tempdir");
        let trash_root = root.path().join("Trash");
        let trash = FreedesktopTrash::with_home(&trash_root);
        assert!(trash.state().expect("state").is_empty);

        let file = root.path().join("My Notes.txt");
        fs::write(&file, b"hello").expect("file");
        trash.move_to_trash(&file).expect("trash file");
        assert!(!file.exists());
        let state = trash.state().expect("state");
        assert_eq!(state.item_count, 1);
        assert_eq!(state.total_bytes, 5);
        assert!(!state.is_empty);

        let info = fs::read_dir(trash_root.join("info"))
            .expect("info")
            .next()
            .expect("entry")
            .expect("dir entry");
        let body = fs::read_to_string(info.path()).expect("trashinfo");
        assert!(body.starts_with("[Trash Info]\n"));
        assert!(body.contains("My%20Notes.txt"));
        let date = body
            .lines()
            .find_map(|line| line.strip_prefix("DeletionDate="))
            .expect("date");
        assert!(is_deletion_date(date), "{date}");

        let mode = fs::metadata(&trash_root)
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);

        let folder = root.path().join("bundle");
        fs::create_dir(&folder).expect("dir");
        fs::write(folder.join("a.txt"), b"abcd").expect("a");
        fs::write(folder.join("b.txt"), b"abcdef").expect("b");
        trash.move_to_trash(&folder).expect("trash dir");
        let state = trash.state().expect("state");
        assert_eq!(state.item_count, 2);
        assert_eq!(state.total_bytes, 15);

        let again = root.path().join("elsewhere");
        fs::create_dir(&again).expect("elsewhere");
        let second = again.join("My Notes.txt");
        fs::write(&second, b"x").expect("second");
        trash.move_to_trash(&second).expect("collision");
        let names = trash_names(&trash_root.join("files"));
        assert!(names.iter().any(|name| name == "My Notes.txt"));
        assert!(names.iter().any(|name| name == "My Notes.txt.1"));

        trash.empty_trash().expect("empty");
        let state = trash.state().expect("empty state");
        assert_eq!(state.item_count, 0);
        assert_eq!(state.total_bytes, 0);
        assert!(state.is_empty);
        assert!(trash_root.join("files").is_dir());
        assert!(trash_root.join("info").is_dir());
    }

    #[test]
    fn lists_and_restores_trashed_items() {
        let root = tempfile::tempdir().expect("tempdir");
        let trash_root = root.path().join("Trash");
        let trash = FreedesktopTrash::with_home(&trash_root);
        assert_eq!(
            trash.list_items().expect("empty list"),
            Vec::<TrashItem>::new()
        );

        let file = root.path().join("Kora contract – signed.pdf");
        fs::write(&file, b"pdf-bytes").expect("file");
        trash.move_to_trash(&file).expect("trash file");

        let items = trash.list_items().expect("list");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Kora contract – signed.pdf");
        assert_eq!(items[0].size_bytes, 9);
        assert!(!items[0].is_dir);
        assert_eq!(items[0].original_path.as_deref(), Some(file.as_path()));
        assert!(items[0].deleted_epoch > 0);

        let restored = trash.restore_item(&items[0].trashed_name).expect("restore");
        assert_eq!(restored, file);
        assert!(file.exists());
        assert_eq!(
            trash.list_items().expect("after restore"),
            Vec::<TrashItem>::new()
        );
        assert!(trash.state().expect("state").is_empty);
    }

    #[test]
    fn missing_path_is_an_error() {
        let root = tempfile::tempdir().expect("tempdir");
        let trash = FreedesktopTrash::with_home(root.path().join("Trash"));
        let missing = root.path().join("nope.txt");
        assert!(trash.move_to_trash(&missing).is_err());
        trash.empty_trash().expect("empty missing trash");
    }

    #[test]
    fn volume_trash_prefers_sticky_directory() {
        let root = tempfile::tempdir().expect("tempdir");
        let top = root.path().join("volume");
        fs::create_dir(&top).expect("top");
        let shared = top.join(".Trash");
        fs::create_dir(&shared).expect("shared");
        let mut permissions = fs::metadata(&shared).expect("meta").permissions();
        permissions.set_mode(0o1777);
        fs::set_permissions(&shared, permissions).expect("chmod");
        let dest = volume_trash_dir(&top, 1000).expect("volume");
        assert_eq!(dest, shared.join("1000"));

        let plain = root.path().join("plain");
        fs::create_dir(&plain).expect("plain");
        let dest = volume_trash_dir(&plain, 1000).expect("fallback");
        assert_eq!(dest, plain.join(".Trash-1000"));

        let linked = root.path().join("linked");
        fs::create_dir(&linked).expect("linked");
        std::os::unix::fs::symlink(root.path().join("missing-target"), linked.join(".Trash"))
            .expect("symlink");
        let dest = volume_trash_dir(&linked, 42).expect("ignore symlink");
        assert_eq!(dest, linked.join(".Trash-42"));
    }

    #[test]
    fn parses_uid_line() {
        let text = "Name:\ttest\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\n";
        assert_eq!(uid_from_status(text), Some(1000));
        assert_eq!(uid_from_status("Name:\tnone\n"), None);
    }

    fn trash_names(dir: &Path) -> Vec<String> {
        let mut names = Vec::new();
        for entry in fs::read_dir(dir).expect("read") {
            names.push(
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        names
    }

    fn is_deletion_date(value: &str) -> bool {
        let bytes = value.as_bytes();
        bytes.len() == 19
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes[10] == b'T'
            && bytes[13] == b':'
            && bytes[16] == b':'
            && bytes
                .iter()
                .enumerate()
                .all(|(index, byte)| matches!(index, 4 | 7 | 10 | 13 | 16) || byte.is_ascii_digit())
    }
}
