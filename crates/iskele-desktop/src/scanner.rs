//! XDG `.desktop` file scanner and parser.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use iskele_core::{DesktopAction, DesktopApp, Result};

use crate::io_at;

/// Parsed Freedesktop desktop-entry / icon-theme key file.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyFile {
    groups: Vec<KeyGroup>,
}

#[derive(Debug, Clone)]
struct KeyGroup {
    name: String,
    entries: Vec<(String, String)>,
}

impl KeyFile {
    pub(crate) fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut groups = Vec::new();
        let mut current: Option<KeyGroup> = None;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
                if let Some(group) = current.take() {
                    groups.push(group);
                }
                let name = line[1..line.len() - 1].trim().to_owned();
                current = Some(KeyGroup {
                    name,
                    entries: Vec::new(),
                });
                continue;
            }
            let Some(group) = current.as_mut() else {
                continue;
            };
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || group.entries.iter().any(|(existing, _)| existing == key) {
                continue;
            }
            group
                .entries
                .push((key.to_owned(), unescape_value(value.trim())));
        }
        if let Some(group) = current {
            groups.push(group);
        }
        Self { groups }
    }

    pub(crate) fn group_entries(&self, name: &str) -> Option<&[(String, String)]> {
        self.groups
            .iter()
            .find(|group| group.name == name)
            .map(|group| group.entries.as_slice())
    }

    pub(crate) fn get(&self, group: &str, key: &str) -> Option<&str> {
        self.group_entries(group)?
            .iter()
            .find(|(entry_key, _)| entry_key == key)
            .map(|(_, value)| value.as_str())
    }
}

pub(crate) fn unescape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') | None => out.push('\\'),
            Some(other) => out.push(other),
        }
    }
    out
}

/// Application directories in Freedesktop search order.
///
/// Includes `$XDG_DATA_HOME/applications`, `~/.local/share/applications`, each
/// `$XDG_DATA_DIRS/applications` entry (defaulting to `/usr/local/share` and `/usr/share`),
/// and Flatpak export directories. Earlier entries override later ones.
#[must_use]
pub fn default_application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home_local = dirs::home_dir().map(|home| home.join(".local/share"));
    let data_home = xdg_data_home();
    if let Some(dir) = &data_home {
        push_user_app_dirs(&mut dirs, dir);
    }
    if let Some(dir) = home_local {
        if data_home.as_ref() != Some(&dir) {
            push_user_app_dirs(&mut dirs, &dir);
        }
    }
    for dir in xdg_data_dirs() {
        dirs.push(dir.join("applications"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));
    dedup_paths(dirs)
}

fn push_user_app_dirs(dirs: &mut Vec<PathBuf>, data_home: &Path) {
    dirs.push(data_home.join("applications"));
    dirs.push(data_home.join("flatpak/exports/share/applications"));
}

pub(crate) fn xdg_data_home() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(&value);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    dirs::home_dir().map(|home| home.join(".local/share"))
}

pub(crate) fn xdg_data_dirs() -> Vec<PathBuf> {
    if let Some(value) = std::env::var_os("XDG_DATA_DIRS") {
        let text = value.to_string_lossy();
        let dirs: Vec<PathBuf> = text
            .split(':')
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .collect();
        if !dirs.is_empty() {
            return dirs;
        }
    }
    vec![
        PathBuf::from("/usr/local/share"),
        PathBuf::from("/usr/share"),
    ]
}

/// Path of the Freedesktop recently-used bookmarks file.
#[must_use]
pub fn default_recent_file() -> PathBuf {
    xdg_data_home()
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("recently-used.xbel")
}

pub(crate) fn dedup_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        if seen.insert(normalize_path(&path)) {
            out.push(path);
        }
    }
    out
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        if matches!(component, Component::CurDir) {
            continue;
        }
        out.push(component);
    }
    out
}

pub(crate) fn current_desktop_envs() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .map(|raw| {
            raw.split(':')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn current_locale() -> String {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(var) {
            let normalized = normalize_locale(&value);
            if !normalized.is_empty() {
                return normalized;
            }
        }
    }
    String::new()
}

pub(crate) fn normalize_locale(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let no_modifier = trimmed.split('@').next().unwrap_or(trimmed);
    let no_encoding = no_modifier.split('.').next().unwrap_or(no_modifier).trim();
    if no_encoding.is_empty() || no_encoding == "C" || no_encoding == "POSIX" {
        String::new()
    } else {
        no_encoding.to_owned()
    }
}

/// Scans `dirs` for application desktop entries.
///
/// Missing directories are skipped. The first occurrence of a desktop-file id wins.
/// Entries that are hidden or not shown in `desktop_envs` stay in the result with
/// `no_display` set, so pinned and running lookups still resolve them.
pub(crate) fn scan_applications(
    dirs: &[PathBuf],
    locale: &str,
    desktop_envs: &[String],
) -> Result<Vec<DesktopApp>> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        let mut files = Vec::new();
        collect_desktop_files(dir, &mut files)?;
        for file in files {
            let Some(id) = desktop_id(dir, &file) else {
                continue;
            };
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            if let Some(app) = parse_desktop_entry(&text, id, file, locale, desktop_envs) {
                apps.push(app);
            }
        }
    }
    Ok(apps)
}

fn collect_desktop_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    let mut children = Vec::new();
    let entries = fs::read_dir(dir).map_err(|source| io_at(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| io_at(dir, source))?;
        children.push(entry.path());
    }
    children.sort_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
    for path in children {
        let meta = fs::symlink_metadata(&path).map_err(|source| io_at(&path, source))?;
        if meta.file_type().is_symlink() {
            if is_desktop_file(&path) {
                files.push(path);
            }
            continue;
        }
        if meta.is_dir() {
            collect_desktop_files(&path, files)?;
        } else if is_desktop_file(&path) {
            files.push(path);
        }
    }
    Ok(())
}

fn is_desktop_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
}

fn desktop_id(root: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(root).ok()?;
    let mut id = String::new();
    for (index, component) in relative.components().enumerate() {
        if index > 0 {
            id.push('-');
        }
        id.push_str(&component.as_os_str().to_string_lossy());
    }
    is_desktop_file(Path::new(&id)).then_some(id)
}

pub(crate) fn parse_desktop_entry(
    text: &str,
    desktop_id: String,
    path: PathBuf,
    locale: &str,
    desktop_envs: &[String],
) -> Option<DesktopApp> {
    let file = KeyFile::parse(text);
    let entries = file.group_entries("Desktop Entry")?;
    let entry_type = entry_value(entries, "Type").unwrap_or_default();
    if !entry_type.eq_ignore_ascii_case("Application") {
        return None;
    }
    let name = localized_value(entries, "Name", locale)?;
    let exec = entry_value(entries, "Exec")?;
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    let only_show_in = list_value(&entry_value(entries, "OnlyShowIn").unwrap_or_default());
    let not_show_in = list_value(&entry_value(entries, "NotShowIn").unwrap_or_default());
    let hidden = bool_value(&entry_value(entries, "Hidden").unwrap_or_default());
    let key_no_display = bool_value(&entry_value(entries, "NoDisplay").unwrap_or_default());
    let shown = shown_in_desktop(&only_show_in, &not_show_in, desktop_envs);
    let no_display = key_no_display || hidden || !shown;
    let actions = parse_actions(&file, entries, locale);
    Some(DesktopApp {
        desktop_id,
        name,
        generic_name: localized_value(entries, "GenericName", locale).filter(|v| !v.is_empty()),
        comment: localized_value(entries, "Comment", locale).filter(|v| !v.is_empty()),
        exec,
        icon: entry_value(entries, "Icon").filter(|v| !v.is_empty()),
        startup_wm_class: entry_value(entries, "StartupWMClass").filter(|v| !v.is_empty()),
        categories: list_value(&entry_value(entries, "Categories").unwrap_or_default()),
        actions,
        terminal: bool_value(&entry_value(entries, "Terminal").unwrap_or_default()),
        no_display,
        path,
    })
}

fn parse_actions(file: &KeyFile, entries: &[(String, String)], locale: &str) -> Vec<DesktopAction> {
    let mut actions = Vec::new();
    for id in list_value(&entry_value(entries, "Actions").unwrap_or_default()) {
        let group_name = format!("Desktop Action {id}");
        let Some(group) = file.group_entries(&group_name) else {
            continue;
        };
        let Some(name) = localized_value(group, "Name", locale).filter(|v| !v.is_empty()) else {
            continue;
        };
        let Some(exec) = entry_value(group, "Exec").filter(|v| !v.is_empty()) else {
            continue;
        };
        actions.push(DesktopAction {
            id,
            name,
            exec,
            icon: entry_value(group, "Icon").filter(|v| !v.is_empty()),
        });
    }
    actions
}

fn entry_value(entries: &[(String, String)], key: &str) -> Option<String> {
    entries
        .iter()
        .find(|(entry_key, _)| entry_key == key)
        .map(|(_, value)| value.clone())
}

fn localized_value(entries: &[(String, String)], key: &str, locale: &str) -> Option<String> {
    if !locale.is_empty() {
        let exact = format!("{key}[{locale}]");
        if let Some(value) = entry_value(entries, &exact) {
            return Some(value);
        }
        if let Some((lang, _)) = locale.split_once('_') {
            let lang_key = format!("{key}[{lang}]");
            if let Some(value) = entry_value(entries, &lang_key) {
                return Some(value);
            }
        }
    }
    entry_value(entries, key)
}

fn bool_value(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

fn list_value(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn shown_in_desktop(
    only_show_in: &[String],
    not_show_in: &[String],
    current: &[String],
) -> bool {
    if current.is_empty() {
        return true;
    }
    let listed = |name: &str| current.iter().any(|env| desktop_names_match(env, name));
    if !only_show_in.is_empty() && !only_show_in.iter().any(|name| listed(name)) {
        return false;
    }
    !not_show_in.iter().any(|name| listed(name))
}

fn desktop_names_match(env_name: &str, entry_name: &str) -> bool {
    normalize_desktop_name(env_name) == normalize_desktop_name(entry_name)
}

fn normalize_desktop_name(name: &str) -> String {
    name.trim().trim_start_matches("X-").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_desktop(dir: &Path, relative: &str, body: &str) {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, body).expect("write");
    }

    #[test]
    fn parses_entry_actions_escapes_and_visibility() {
        let body = "\
[Desktop Entry]
Type=Application
Name=Hello\\sWorld
Name[tr]=Merhaba
GenericName=Browser
Comment=Line\\nBreak
Exec=firefox %u
Icon=firefox
StartupWMClass=Firefox
Categories=Network;WebBrowser;
Terminal=true
NoDisplay=false
Actions=new-window;missing;
OnlyShowIn=KDE;

[Desktop Action new-window]
Name=New Window
Exec=firefox --new-window
Icon=window-new

[Desktop Action ignored]
Name=Ignored
Exec=true
";
        let app = parse_desktop_entry(
            body,
            "firefox.desktop".to_owned(),
            PathBuf::from("firefox.desktop"),
            "tr",
            &["X-Cinnamon".to_owned()],
        )
        .expect("app");
        assert_eq!(app.name, "Merhaba");
        assert_eq!(app.generic_name.as_deref(), Some("Browser"));
        assert_eq!(app.comment.as_deref(), Some("Line\nBreak"));
        assert!(app.terminal);
        assert!(app.no_display);
        assert_eq!(
            app.categories,
            vec!["Network".to_owned(), "WebBrowser".to_owned()]
        );
        assert_eq!(app.actions.len(), 1);
        assert_eq!(app.actions[0].id, "new-window");
        assert_eq!(app.actions[0].exec, "firefox --new-window");
        assert_eq!(app.actions[0].icon.as_deref(), Some("window-new"));

        let english = parse_desktop_entry(
            body,
            "firefox.desktop".to_owned(),
            PathBuf::from("firefox.desktop"),
            "en_US",
            &[],
        )
        .expect("english");
        assert_eq!(english.name, "Hello World");
        assert!(!english.no_display);
    }

    #[test]
    fn hidden_and_not_show_in_stay_lookupable() {
        let hidden = "\
[Desktop Entry]
Type=Application
Name=Hidden
Exec=hidden
Hidden=true
";
        let app = parse_desktop_entry(
            hidden,
            "hidden.desktop".to_owned(),
            PathBuf::from("hidden.desktop"),
            "",
            &["X-Cinnamon".to_owned()],
        )
        .expect("hidden");
        assert!(app.no_display);
        assert_eq!(app.exec, "hidden");

        let cinnamon = "\
[Desktop Entry]
Type=Application
Name=Files
Exec=nemo
OnlyShowIn=Cinnamon;
NotShowIn=KDE;
";
        let shown = parse_desktop_entry(
            cinnamon,
            "nemo.desktop".to_owned(),
            PathBuf::from("nemo.desktop"),
            "",
            &["X-Cinnamon".to_owned()],
        )
        .expect("shown");
        assert!(!shown.no_display);

        let blocked = parse_desktop_entry(
            "\
[Desktop Entry]
Type=Application
Name=Files
Exec=nemo
NotShowIn=Cinnamon;
",
            "nemo.desktop".to_owned(),
            PathBuf::from("nemo.desktop"),
            "",
            &["Cinnamon".to_owned()],
        )
        .expect("blocked");
        assert!(blocked.no_display);
    }

    #[test]
    fn skips_non_applications() {
        assert!(
            parse_desktop_entry(
                "[Desktop Entry]\nType=Link\nName=Link\nURL=https://example.com\n",
                "link.desktop".to_owned(),
                PathBuf::from("link.desktop"),
                "",
                &[],
            )
            .is_none()
        );
    }

    #[test]
    fn scan_precedence_subdir_ids_and_symlinks() {
        let root = tempfile::tempdir().expect("tempdir");
        let user = root.path().join("user");
        let system = root.path().join("system");
        write_desktop(
            &user,
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=User Firefox\nExec=firefox\n",
        );
        write_desktop(
            &system,
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=System Firefox\nExec=firefox\n",
        );
        write_desktop(
            &system,
            "kde/kate.desktop",
            "[Desktop Entry]\nType=Application\nName=Kate\nExec=kate\n",
        );
        write_desktop(
            &system,
            "vendor/real.desktop",
            "[Desktop Entry]\nType=Application\nName=Real\nExec=real\n",
        );
        std::os::unix::fs::symlink(
            system.join("vendor/real.desktop"),
            system.join("linked.desktop"),
        )
        .expect("symlink file");
        std::os::unix::fs::symlink(system.join("vendor"), system.join("linked-dir"))
            .expect("symlink dir");
        write_desktop(
            &system,
            "not-an-app.desktop",
            "[Desktop Entry]\nType=Directory\nName=Dir\n",
        );

        let apps =
            scan_applications(&[user, system], "C", &["X-Cinnamon".to_owned()]).expect("scan");
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, vec!["User Firefox", "Kate", "Real", "Real"]);
        assert_eq!(apps[0].desktop_id, "firefox.desktop");
        assert!(apps.iter().any(|app| app.desktop_id == "kde-kate.desktop"));
        assert!(apps.iter().any(|app| app.desktop_id == "linked.desktop"));
        assert!(!apps.iter().any(|app| app.desktop_id.contains("linked-dir")));
        assert!(!apps.iter().any(|app| app.name == "System Firefox"));
    }

    #[test]
    fn missing_directory_is_not_an_error() {
        let missing = PathBuf::from("/tmp/iskele-desktop-does-not-exist-scan");
        let apps = scan_applications(std::slice::from_ref(&missing), "", &[]).expect("scan");
        assert_eq!(apps.len(), 0);
    }

    #[test]
    fn default_dirs_include_standard_locations_without_duplicates() {
        let dirs = default_application_dirs();
        assert!(
            dirs.iter()
                .any(|path| path == Path::new("/usr/share/applications"))
        );
        assert!(
            dirs.iter()
                .any(|path| path == Path::new("/usr/local/share/applications"))
        );
        assert!(
            dirs.iter()
                .any(|path| { path == Path::new("/var/lib/flatpak/exports/share/applications") })
        );
        let mut seen = HashSet::new();
        for dir in &dirs {
            assert!(seen.insert(dir.clone()));
        }
    }

    #[test]
    fn locale_normalization_strips_encoding() {
        assert_eq!(normalize_locale("en_US.UTF-8"), "en_US");
        assert_eq!(normalize_locale("tr_TR.UTF-8@latin"), "tr_TR");
        assert_eq!(normalize_locale("C.UTF-8"), "");
        assert_eq!(normalize_locale("POSIX"), "");
    }
}
