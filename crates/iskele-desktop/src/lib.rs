//! Freedesktop `.desktop` catalog, window matching, icons, Jump Lists, Trash, and Folder Stacks.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). Implements [`iskele_core::DesktopRepository`],
//! [`iskele_core::IconResolver`], and [`iskele_core::TrashService`].

pub mod icons;
pub mod matcher;
pub mod recent;
pub mod scanner;
pub mod stacks;
pub mod trash;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use iskele_core::{DesktopApp, DesktopRepository, RecentFile, Result, WindowInfo};

use crate::matcher::{match_desktop_app, match_desktop_app_with_pinned, read_proc_cmdline};
use crate::recent::recent_files_for_app;
use crate::scanner::{current_desktop_envs, current_locale, normalize_locale, scan_applications};

pub use icons::FreedesktopIconResolver;
pub use recent::recent_files;
pub use scanner::default_application_dirs;
pub use scanner::default_recent_file;
pub use stacks::{StackOptions, StackSort, list_folder};
pub use trash::{FreedesktopTrash, TrashItem};

/// XDG application catalog backed by `.desktop` files on disk.
///
/// `refresh` scans the configured application directories. User directories are listed
/// before system directories, and the first desktop-file id wins. `NoDisplay`, `Hidden`,
/// `OnlyShowIn`, and `NotShowIn` are recorded on [`DesktopApp::no_display`] so menus can
/// hide those entries, while `apps`, `find_by_id`, and `match_window` still return them
/// for pinned items and running windows.
#[derive(Debug, Clone)]
pub struct LocalDesktopRepository {
    apps: Vec<DesktopApp>,
    scan_dirs: Vec<PathBuf>,
    desktop_envs: Vec<String>,
    locale: String,
    recent_file: PathBuf,
    cmdline_overrides: HashMap<u32, String>,
}

impl LocalDesktopRepository {
    /// Builds a catalog that scans `scan_dirs` and reads Jump List data from `recent_file`.
    ///
    /// Desktop environment and locale default to `XDG_CURRENT_DESKTOP` and `LC_MESSAGES` /
    /// `LANG`. Override them before [`DesktopRepository::refresh`] when the caller needs a
    /// fixed environment.
    #[must_use]
    pub fn with_paths(scan_dirs: Vec<PathBuf>, recent_file: PathBuf) -> Self {
        Self {
            apps: Vec::new(),
            scan_dirs,
            desktop_envs: current_desktop_envs(),
            locale: current_locale(),
            recent_file,
            cmdline_overrides: HashMap::new(),
        }
    }

    /// Replaces the desktop names used for `OnlyShowIn` / `NotShowIn` (for example `X-Cinnamon`).
    pub fn set_desktop_envs(&mut self, envs: Vec<String>) {
        self.desktop_envs = envs;
    }

    /// Replaces the locale used to pick translated `Name`, `GenericName`, and `Comment` keys.
    pub fn set_locale(&mut self, locale: impl AsRef<str>) {
        self.locale = normalize_locale(locale.as_ref());
    }

    /// Supplies argv0 for `pid` before falling back to `/proc/<pid>/cmdline`.
    pub fn set_process_cmdline(&mut self, pid: u32, argv0: impl Into<String>) {
        self.cmdline_overrides.insert(pid, argv0.into());
    }

    /// Recent files from the configured XBEL file, newest first.
    #[must_use]
    pub fn recent_files(&self, limit: usize) -> Vec<RecentFile> {
        recent_files(&self.recent_file, limit)
    }

    /// Matches `window` against scanned entries, preferring pinned desktop IDs on equal rank.
    #[must_use]
    pub fn match_window_preferring_pinned(
        &self,
        window: &WindowInfo,
        pinned_ids: &[String],
    ) -> Option<&DesktopApp> {
        let cmdline = window.pid.and_then(|pid| self.cmdline_for(pid));
        match_desktop_app_with_pinned(&self.apps, window, cmdline.as_deref(), |id| {
            pinned_ids
                .iter()
                .any(|pinned| matcher::desktop_ids_match(pinned, id))
        })
    }

    fn cmdline_for(&self, pid: u32) -> Option<String> {
        self.cmdline_overrides
            .get(&pid)
            .cloned()
            .or_else(|| read_proc_cmdline(pid))
    }
}

impl Default for LocalDesktopRepository {
    fn default() -> Self {
        Self::with_paths(default_application_dirs(), scanner::default_recent_file())
    }
}

impl DesktopRepository for LocalDesktopRepository {
    fn refresh(&mut self) -> Result<()> {
        self.apps = scan_applications(&self.scan_dirs, &self.locale, &self.desktop_envs)?;
        Ok(())
    }

    fn apps(&self) -> &[DesktopApp] {
        &self.apps
    }

    fn find_by_id(&self, desktop_id: &str) -> Option<&DesktopApp> {
        self.apps
            .iter()
            .find(|app| matcher::desktop_ids_match(desktop_id, &app.desktop_id))
    }

    fn match_window(&self, window: &WindowInfo) -> Option<&DesktopApp> {
        let cmdline = window.pid.and_then(|pid| self.cmdline_for(pid));
        match_desktop_app(&self.apps, window, cmdline.as_deref())
    }

    fn recent_files_for(&self, app: &DesktopApp, limit: usize) -> Vec<RecentFile> {
        recent_files_for_app(&self.recent_file, app, limit)
    }
}

pub(crate) fn io_at(path: impl AsRef<Path>, source: std::io::Error) -> iskele_core::IskeleError {
    iskele_core::IskeleError::Io {
        path: Some(path.as_ref().to_path_buf()),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use iskele_core::{DesktopRepository, Rect, WindowId, WindowInfo, WindowState};

    use super::*;

    fn window(
        class: &str,
        instance: &str,
        desktop_id: Option<&str>,
        pid: Option<u32>,
    ) -> WindowInfo {
        WindowInfo {
            id: WindowId(1),
            title: String::new(),
            wm_class: class.to_owned(),
            wm_instance: instance.to_owned(),
            pid,
            desktop_id: desktop_id.map(str::to_owned),
            geometry: Rect::default(),
            monitor_name: None,
            state: WindowState::default(),
            is_active: false,
        }
    }

    #[test]
    fn refresh_of_empty_directory_finds_nothing() {
        let root = tempfile::tempdir().expect("tempdir");
        let apps = root.path().join("applications");
        fs::create_dir_all(&apps).expect("mkdir");
        let mut repo =
            LocalDesktopRepository::with_paths(vec![apps], root.path().join("recent.xbel"));
        repo.set_desktop_envs(Vec::new());
        repo.set_locale("C");
        repo.refresh().expect("refresh");
        assert_eq!(repo.apps(), &[] as &[iskele_core::DesktopApp]);
    }

    #[test]
    fn repository_scans_matches_and_reads_jump_list() {
        let root = tempfile::tempdir().expect("tempdir");
        let apps_dir = root.path().join("applications");
        fs::create_dir_all(&apps_dir).expect("mkdir");
        fs::write(
            apps_dir.join("firefox.desktop"),
            "\
[Desktop Entry]
Type=Application
Name=Firefox
Exec=firefox %u
Icon=firefox
StartupWMClass=Firefox
Hidden=true
",
        )
        .expect("desktop");
        let recent = root.path().join("recently-used.xbel");
        fs::write(
            &recent,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0">
  <bookmark href="file:///tmp/notes.txt" modified="2024-06-01T12:00:00Z">
    <info>
      <metadata>
        <mime:mime-type type="text/plain"/>
        <bookmark:application name="Firefox" exec="&apos;firefox %u&apos;" timestamp="1717243200"/>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#,
        )
        .expect("xbel");

        let mut repo = LocalDesktopRepository::with_paths(vec![apps_dir], recent);
        repo.set_desktop_envs(vec!["X-Cinnamon".to_owned()]);
        repo.set_locale("C");
        repo.refresh().expect("refresh");

        let app = repo.find_by_id("firefox").expect("pinned lookup");
        assert!(app.no_display);
        assert_eq!(app.name, "Firefox");

        let matched = repo
            .match_window(&window("Firefox", "Navigator", None, Some(42)))
            .expect("running window");
        assert_eq!(matched.desktop_id, "firefox.desktop");

        let files = repo.recent_files_for(app, 5);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].display_name, "notes.txt");
        assert_eq!(files[0].path, PathBuf::from("/tmp/notes.txt"));
    }
}
