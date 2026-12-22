//! Pure hover-panel classification and content assembly.
//!
//! This module has no GTK dependency so unit tests can run without a display.

use iskele_core::{DesktopApp, MediaPlaybackStatus, MediaSnapshot, RecentFile, WindowInfo};
use iskele_desktop::TrashItem;
use std::path::{Path, PathBuf};

/// Which hover panel to show for a dock slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverKind {
    Trash,
    Files,
    Settings,
    Terminal,
    Browser,
    Editor,
    Media,
    YoutubeMusic,
    AiAssistant,
    FolderStack,
    AppGroup,
    Launcher,
    ShowDesktop,
    Expo,
    GenericApp,
}

/// Named local AI / agent apps that get a dedicated hover menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiFamily {
    Antigravity,
    GrokBuild,
    GrokBot,
}

impl AiFamily {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::GrokBuild => "Grok Build",
            Self::GrokBot => "Grok Bot",
        }
    }
}

/// Inputs used to classify a hovered dock icon.
#[derive(Debug, Clone, Copy)]
pub struct ClassifyInput<'a> {
    pub pinned_kind: PinnedKind<'a>,
    pub desktop_id: Option<&'a str>,
    pub label: &'a str,
    pub app: Option<&'a DesktopApp>,
    pub wm_class: Option<&'a str>,
    pub window_titles: &'a [&'a str],
    pub media_player: Option<&'a str>,
}

/// Coarse pinned-item kind without pulling GTK dock types into this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinnedKind<'a> {
    App,
    RunningApp,
    FolderStack { label: &'a str },
    AppGroup,
    Trash,
    ShowDesktop,
    Launcher,
    Expo,
    Separator,
}

/// Classifies a dock slot into a hover panel kind.
#[must_use]
pub fn classify_hover(input: ClassifyInput<'_>) -> Option<HoverKind> {
    match input.pinned_kind {
        PinnedKind::Separator | PinnedKind::ShowDesktop => None,
        PinnedKind::Trash => Some(HoverKind::Trash),
        PinnedKind::FolderStack { .. } => Some(HoverKind::FolderStack),
        PinnedKind::AppGroup => Some(HoverKind::AppGroup),
        PinnedKind::Launcher => Some(HoverKind::Launcher),
        PinnedKind::Expo => Some(HoverKind::Expo),
        PinnedKind::App | PinnedKind::RunningApp => Some(classify_app(input)),
    }
}

fn classify_app(input: ClassifyInput<'_>) -> HoverKind {
    if ai_family(
        input.app,
        input.desktop_id.unwrap_or(""),
        input.label,
        input.wm_class.unwrap_or(""),
    )
    .is_some()
    {
        return HoverKind::AiAssistant;
    }
    if is_youtube_music_app(input) {
        return HoverKind::YoutubeMusic;
    }

    let categories = input.app.map_or(&[][..], |app| app.categories.as_slice());
    let haystack = app_haystack(input);

    if has_category(categories, "FileManager") || contains_any(&haystack, FILE_MANAGERS) {
        return HoverKind::Files;
    }
    if has_category(categories, "Settings")
        || has_category(categories, "DesktopSettings")
        || contains_any(&haystack, SETTINGS_APPS)
    {
        return HoverKind::Settings;
    }
    if input.app.is_some_and(|app| app.terminal)
        || has_category(categories, "TerminalEmulator")
        || contains_any(&haystack, TERMINALS)
    {
        return HoverKind::Terminal;
    }
    if has_category(categories, "WebBrowser") || contains_any(&haystack, BROWSERS) {
        if window_titles_mention_youtube_music(input.window_titles)
            || media_player_is_youtube_music(input.media_player)
        {
            return HoverKind::YoutubeMusic;
        }
        return HoverKind::Browser;
    }
    if has_category(categories, "TextEditor")
        || has_category(categories, "IDE")
        || has_category(categories, "Development")
        || contains_any(&haystack, EDITORS)
    {
        return HoverKind::Editor;
    }
    if has_category(categories, "AudioVideo")
        || has_category(categories, "Audio")
        || has_category(categories, "Player")
        || has_category(categories, "Music")
        || contains_any(&haystack, MEDIA_APPS)
    {
        if media_player_is_youtube_music(input.media_player) {
            return HoverKind::YoutubeMusic;
        }
        return HoverKind::Media;
    }
    HoverKind::GenericApp
}

/// Detects Antigravity, Grok Build, or Grok Bot from local app identity.
#[must_use]
pub fn ai_family(
    app: Option<&DesktopApp>,
    desktop_id: &str,
    label: &str,
    wm_class: &str,
) -> Option<AiFamily> {
    let mut parts = vec![desktop_id, label, wm_class];
    if let Some(app) = app {
        parts.push(&app.desktop_id);
        parts.push(&app.name);
        if let Some(generic) = app.generic_name.as_deref() {
            parts.push(generic);
        }
        if let Some(class) = app.startup_wm_class.as_deref() {
            parts.push(class);
        }
        parts.push(&app.exec);
    }
    let haystack = parts.join(" ").to_ascii_lowercase();
    if haystack.contains("antigravity") {
        return Some(AiFamily::Antigravity);
    }
    let grok = haystack.contains("grok");
    if grok && haystack.contains("build") {
        return Some(AiFamily::GrokBuild);
    }
    if grok && haystack.contains("bot") {
        return Some(AiFamily::GrokBot);
    }
    None
}

/// Returns true when a player name, desktop id, or window title is YouTube Music.
#[must_use]
pub fn is_youtube_music_text(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("youtube music")
        || lower.contains("youtube-music")
        || lower.contains("youtubemusic")
        || lower.contains("music.youtube")
}

fn is_youtube_music_app(input: ClassifyInput<'_>) -> bool {
    let mut values = vec![
        input.label,
        input.desktop_id.unwrap_or(""),
        input.wm_class.unwrap_or(""),
    ];
    if let Some(app) = input.app {
        values.push(&app.name);
        values.push(&app.desktop_id);
        values.push(&app.exec);
    }
    values.iter().any(|value| is_youtube_music_text(value))
}

fn media_player_is_youtube_music(player: Option<&str>) -> bool {
    player.is_some_and(is_youtube_music_text)
}

fn window_titles_mention_youtube_music(titles: &[&str]) -> bool {
    titles.iter().any(|title| is_youtube_music_text(title))
}

fn app_haystack(input: ClassifyInput<'_>) -> String {
    let mut parts = vec![
        input.label.to_ascii_lowercase(),
        input.desktop_id.unwrap_or("").to_ascii_lowercase(),
        input.wm_class.unwrap_or("").to_ascii_lowercase(),
    ];
    if let Some(app) = input.app {
        parts.push(app.name.to_ascii_lowercase());
        parts.push(app.desktop_id.to_ascii_lowercase());
        parts.push(app.exec.to_ascii_lowercase());
        if let Some(class) = &app.startup_wm_class {
            parts.push(class.to_ascii_lowercase());
        }
    }
    parts.join(" ")
}

fn has_category(categories: &[String], wanted: &str) -> bool {
    categories
        .iter()
        .any(|category| category.eq_ignore_ascii_case(wanted))
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

const FILE_MANAGERS: &[&str] = &[
    "nemo",
    "nautilus",
    "thunar",
    "dolphin",
    "caja",
    "pcmanfm",
    "nemo.desktop",
    "org.gnome.nautilus",
];
const SETTINGS_APPS: &[&str] = &[
    "cinnamon-settings",
    "gnome-control-center",
    "xfce4-settings",
    "systemsettings",
    "settings",
];
const TERMINALS: &[&str] = &[
    "terminal",
    "gnome-terminal",
    "xfce4-terminal",
    "konsole",
    "kitty",
    "alacritty",
    "tilix",
];
const BROWSERS: &[&str] = &[
    "firefox",
    "chrome",
    "chromium",
    "brave",
    "vivaldi",
    "opera",
    "microsoft-edge",
];
const EDITORS: &[&str] = &[
    "code", "vscode", "vscodium", "sublime", "zed", "gedit", "xed", "kate", "nvim", "emacs",
];
const MEDIA_APPS: &[&str] = &[
    "spotify",
    "rhythmbox",
    "vlc",
    "celluloid",
    "audacious",
    "strawberry",
    "youtube music",
];

/// Recently deleted items from today, newest first.
#[must_use]
pub fn trash_deleted_today(items: &[TrashItem], now_epoch: i64, limit: usize) -> Vec<TrashItem> {
    let start = start_of_local_day(now_epoch);
    items
        .iter()
        .filter(|item| item.deleted_epoch >= start)
        .take(limit)
        .cloned()
        .collect()
}

/// Largest trashed items that are not already listed in `exclude_names`.
#[must_use]
pub fn trash_biggest(
    items: &[TrashItem],
    exclude_trashed_names: &[&str],
    limit: usize,
) -> Vec<TrashItem> {
    let mut ranked: Vec<TrashItem> = items
        .iter()
        .filter(|item| {
            !exclude_trashed_names
                .iter()
                .any(|name| *name == item.trashed_name)
        })
        .cloned()
        .collect();
    ranked.sort_by(|left, right| {
        right
            .size_bytes
            .cmp(&left.size_bytes)
            .then_with(|| left.name.cmp(&right.name))
    });
    ranked.truncate(limit);
    ranked
}

/// Decimal file size matching the Trash hover reference (`2.1 MB`, `21.4 GB`).
#[must_use]
pub fn format_decimal_size(bytes: u64) -> String {
    const KB: f64 = 1000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Human deletion subtitle for a trash row.
#[must_use]
pub fn trash_deleted_subtitle(deleted_epoch: i64, now_epoch: i64) -> String {
    if deleted_epoch <= 0 {
        return "in the Trash".to_owned();
    }
    if deleted_epoch >= start_of_local_day(now_epoch) {
        return format!("deleted at {}", format_hm(deleted_epoch));
    }
    format!("in the Trash since {}", format_month(deleted_epoch))
}

fn start_of_local_day(now_epoch: i64) -> i64 {
    chrono::DateTime::from_timestamp(now_epoch, 0).map_or(now_epoch, |utc| {
        let local = utc.with_timezone(&chrono::Local);
        local
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|naive| naive.and_local_timezone(chrono::Local).single())
            .map_or(now_epoch, |stamp| stamp.timestamp())
    })
}

fn format_hm(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0).map_or_else(
        || "—".to_owned(),
        |utc| {
            utc.with_timezone(&chrono::Local)
                .format("%H:%M")
                .to_string()
        },
    )
}

fn format_month(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0).map_or_else(
        || "earlier".to_owned(),
        |utc| utc.with_timezone(&chrono::Local).format("%B").to_string(),
    )
}

/// Recent folders and files for the Files hover panel.
#[must_use]
pub fn split_recent_folders_and_files(
    recent: &[RecentFile],
    folder_limit: usize,
    file_limit: usize,
) -> (Vec<RecentFile>, Vec<RecentFile>) {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for item in recent {
        if item.path.is_dir() {
            if folders.len() < folder_limit {
                folders.push(item.clone());
            }
        } else if files.len() < file_limit {
            files.push(item.clone());
        }
        if folders.len() >= folder_limit && files.len() >= file_limit {
            break;
        }
    }
    (folders, files)
}

/// Recent project-like directories for editors and AI apps.
///
/// Uses recent paths that are directories, plus parent folders of recent files
/// when those parents still exist. Does not invent private home-directory paths.
#[must_use]
pub fn recent_projects(recent: &[RecentFile], limit: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for item in recent {
        let candidate = if item.path.is_dir() {
            Some(item.path.clone())
        } else {
            item.path.parent().map(Path::to_path_buf)
        };
        let Some(path) = candidate else {
            continue;
        };
        if !path.is_dir() {
            continue;
        }
        if out.iter().any(|existing| existing == &path) {
            continue;
        }
        out.push(path);
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// True when the MPRIS snapshot belongs to YouTube Music.
#[must_use]
pub fn media_snapshot_is_youtube_music(snapshot: &MediaSnapshot) -> bool {
    is_youtube_music_text(&snapshot.player_name)
        || is_youtube_music_text(&snapshot.title)
        || is_youtube_music_text(&snapshot.album)
}

/// Compact playback line for media panels.
#[must_use]
pub fn media_status_label(status: MediaPlaybackStatus) -> &'static str {
    match status {
        MediaPlaybackStatus::Playing => "Playing",
        MediaPlaybackStatus::Paused => "Paused",
        MediaPlaybackStatus::Stopped => "Stopped",
    }
}

/// Window titles from a slice of [`WindowInfo`].
#[must_use]
pub fn window_titles(windows: &[WindowInfo]) -> Vec<&str> {
    windows
        .iter()
        .map(|window| {
            if window.title.is_empty() {
                window.wm_class.as_str()
            } else {
                window.title.as_str()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iskele_core::{MediaPlaybackStatus, RecentFile, WindowId, WindowInfo, WindowState};
    use iskele_desktop::TrashItem;
    use std::path::PathBuf;

    fn app(id: &str, name: &str, categories: &[&str], terminal: bool) -> DesktopApp {
        DesktopApp {
            desktop_id: id.to_owned(),
            name: name.to_owned(),
            generic_name: None,
            comment: None,
            exec: name.to_ascii_lowercase(),
            icon: None,
            startup_wm_class: Some(name.to_owned()),
            categories: categories.iter().map(|value| (*value).to_owned()).collect(),
            actions: Vec::new(),
            terminal,
            no_display: false,
            path: PathBuf::from(id),
        }
    }

    fn classify(app: &DesktopApp) -> HoverKind {
        classify_hover(ClassifyInput {
            pinned_kind: PinnedKind::App,
            desktop_id: Some(&app.desktop_id),
            label: &app.name,
            app: Some(app),
            wm_class: app.startup_wm_class.as_deref(),
            window_titles: &[],
            media_player: None,
        })
        .expect("kind")
    }

    #[test]
    fn show_desktop_has_no_hover_panel() {
        let kind = classify_hover(ClassifyInput {
            pinned_kind: PinnedKind::ShowDesktop,
            desktop_id: None,
            label: "Show Desktop",
            app: None,
            wm_class: None,
            window_titles: &[],
            media_player: None,
        });
        assert_eq!(kind, None);
    }

    #[test]
    fn classifies_common_dock_apps() {
        assert_eq!(
            classify(&app("nemo.desktop", "Files", &["FileManager"], false)),
            HoverKind::Files
        );
        assert_eq!(
            classify(&app(
                "cinnamon-settings.desktop",
                "System Settings",
                &["Settings"],
                false
            )),
            HoverKind::Settings
        );
        assert_eq!(
            classify(&app(
                "gnome-terminal.desktop",
                "Terminal",
                &["TerminalEmulator"],
                true
            )),
            HoverKind::Terminal
        );
        assert_eq!(
            classify(&app(
                "google-chrome.desktop",
                "Chrome",
                &["WebBrowser"],
                false
            )),
            HoverKind::Browser
        );
        assert_eq!(
            classify(&app("code.desktop", "Visual Studio Code", &["IDE"], false)),
            HoverKind::Editor
        );
        assert_eq!(
            classify(&app("spotify.desktop", "Spotify", &["AudioVideo"], false)),
            HoverKind::Media
        );
        assert_eq!(
            classify(&app("blender.desktop", "Blender", &["Graphics"], false)),
            HoverKind::GenericApp
        );
    }

    #[test]
    fn classifies_ai_apps_and_youtube_music() {
        assert_eq!(
            classify(&app("antigravity.desktop", "Antigravity", &[], false)),
            HoverKind::AiAssistant
        );
        assert_eq!(
            ai_family(None, "grok-build.desktop", "Grok Build", "GrokBuild"),
            Some(AiFamily::GrokBuild)
        );
        assert_eq!(
            ai_family(None, "grok-bot.desktop", "Grok Bot", ""),
            Some(AiFamily::GrokBot)
        );
        assert_eq!(
            classify(&app(
                "youtube-music.desktop",
                "YouTube Music",
                &["AudioVideo"],
                false
            )),
            HoverKind::YoutubeMusic
        );

        let chrome = app("google-chrome.desktop", "Chrome", &["WebBrowser"], false);
        let kind = classify_hover(ClassifyInput {
            pinned_kind: PinnedKind::App,
            desktop_id: Some(&chrome.desktop_id),
            label: &chrome.name,
            app: Some(&chrome),
            wm_class: Some("Google-chrome"),
            window_titles: &["YouTube Music - Google Chrome"],
            media_player: None,
        });
        assert_eq!(kind, Some(HoverKind::YoutubeMusic));
    }

    #[test]
    fn trash_sections_prefer_today_then_largest() {
        let now = 1_766_400_000; // 2025-12-22-ish; only relative day math matters
        let start = start_of_local_day(now);
        let items = vec![
            trash_item("today.pdf", "today.pdf", start + 3_600, 2_100_000),
            trash_item("old.zip", "old.zip", start - 86_400 * 40, 21_400_000_000),
            trash_item("movie.mov", "movie.mov", start - 86_400 * 10, 9_800_000_000),
        ];
        let today = trash_deleted_today(&items, now, 4);
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].name, "today.pdf");
        let biggest = trash_biggest(&items, &["today.pdf"], 4);
        assert_eq!(biggest[0].name, "old.zip");
        assert_eq!(biggest[1].name, "movie.mov");
        assert_eq!(format_decimal_size(2_100_000), "2.1 MB");
        assert_eq!(format_decimal_size(21_400_000_000), "21.4 GB");
    }

    #[test]
    fn recent_projects_use_existing_directories_only() {
        let root = tempfile_dir();
        let project = root.join("iskele");
        std::fs::create_dir_all(&project).expect("project");
        let file = project.join("main.rs");
        std::fs::write(&file, b"fn main() {}").expect("file");
        let recent = vec![RecentFile {
            uri: format!("file://{}", file.display()),
            path: file,
            display_name: "main.rs".to_owned(),
            mime_type: "text/plain".to_owned(),
            modified_epoch: 1,
            app_names: vec!["Grok Build".to_owned()],
        }];
        let projects = recent_projects(&recent, 4);
        assert_eq!(projects, vec![project]);
        let _ = std::fs::remove_dir_all(root);
    }

    fn trash_item(name: &str, trashed: &str, deleted: i64, size: u64) -> TrashItem {
        TrashItem {
            name: name.to_owned(),
            trashed_name: trashed.to_owned(),
            path: PathBuf::from(name),
            original_path: None,
            deleted_epoch: deleted,
            size_bytes: size,
            is_dir: false,
        }
    }

    fn tempfile_dir() -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("iskele-hover-model-{}-{}", std::process::id(), 7));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp");
        path
    }

    #[test]
    fn media_snapshot_detects_youtube_music_player() {
        let snap = MediaSnapshot {
            player_name: "YouTube Music".to_owned(),
            status: MediaPlaybackStatus::Playing,
            title: "Track".to_owned(),
            artist: "Artist".to_owned(),
            album: "Album".to_owned(),
            art_path: None,
            position_secs: 1,
            duration_secs: 2,
            waveform_bars: Vec::new(),
        };
        assert!(media_snapshot_is_youtube_music(&snap));
        assert_eq!(media_status_label(MediaPlaybackStatus::Paused), "Paused");
        let _ = WindowInfo {
            id: WindowId(1),
            title: String::new(),
            wm_class: String::new(),
            wm_instance: String::new(),
            pid: None,
            desktop_id: None,
            geometry: iskele_core::Rect::default(),
            monitor_name: None,
            state: WindowState::default(),
            is_active: false,
        };
    }
}
