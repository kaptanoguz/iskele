//! Freedesktop desktop entries, icons, Jump Lists, Trash, and Folder Stack contracts.

use crate::error::Result;
use crate::window::WindowInfo;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Jump List action parsed from `[Desktop Action <id>]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: Option<String>,
}

/// Parsed Freedesktop `.desktop` application entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopApp {
    /// Canonical ID such as `"firefox.desktop"` or `"org.gnome.Terminal.desktop"`.
    pub desktop_id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub exec: String,
    pub icon: Option<String>,
    pub startup_wm_class: Option<String>,
    pub categories: Vec<String>,
    pub actions: Vec<DesktopAction>,
    pub terminal: bool,
    pub no_display: bool,
    pub path: PathBuf,
}

/// Entry parsed from Freedesktop `recently-used.xbel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentFile {
    pub uri: String,
    pub path: PathBuf,
    pub display_name: String,
    pub mime_type: String,
    pub modified_epoch: i64,
    pub app_names: Vec<String>,
}

/// Summary of `~/.local/share/Trash`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashState {
    pub item_count: usize,
    pub total_bytes: u64,
    pub is_empty: bool,
}

/// Item displayed inside a Folder Stack popover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_epoch: i64,
    pub icon_name: Option<String>,
}

/// Repository for `.desktop` applications, window matching, and recent files.
pub trait DesktopRepository: Send + Sync {
    /// Scans standard XDG application directories and refreshes the catalog.
    fn refresh(&mut self) -> Result<()>;

    /// Returns all discovered applications.
    fn apps(&self) -> &[DesktopApp];

    /// Finds an application by its canonical `desktop_id`.
    fn find_by_id(&self, desktop_id: &str) -> Option<&DesktopApp>;

    /// Matches a live X11 window (`wm_class`, `wm_instance`, `pid`) to a `.desktop` entry.
    fn match_window(&self, window: &WindowInfo) -> Option<&DesktopApp>;

    /// Returns recent files associated with an application name or desktop entry.
    fn recent_files_for(&self, app: &DesktopApp, limit: usize) -> Vec<RecentFile>;
}

/// Resolves Freedesktop icon names or custom icon pack overrides to file paths.
pub trait IconResolver: Send + Sync {
    fn resolve_icon(
        &self,
        icon_name: &str,
        preferred_size: u32,
        icon_pack: Option<&str>,
    ) -> Option<PathBuf>;
}

/// Inspects and empties the Freedesktop Trash directory.
pub trait TrashService: Send + Sync {
    fn state(&self) -> Result<TrashState>;
    fn empty_trash(&self) -> Result<()>;
    fn move_to_trash(&self, path: &Path) -> Result<()>;
}
