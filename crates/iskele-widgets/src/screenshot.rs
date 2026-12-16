//! Screenshot capture helper.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). [`ScreenshotWidget`] is the
//! `WidgetId::Screenshot` provider. It detects the first installed capture
//! tool and runs it for [`ScreenshotMode`].
//!
//! Detection order:
//!
//! 1. `gnome-screenshot` — fullscreen (`-f`), region (`-a`), active window (`-w`)
//! 2. `flameshot` — fullscreen (`full`), region (`gui`), current screen (`screen`)
//! 3. `scrot` — fullscreen, region (`-s`), active window (`-u`)
//! 4. `import` (ImageMagick) — root window, interactive grab, or `-window ID`
//! 5. `xwd` — the X11 window-dump backend. Fullscreen uses `-root`. Region waits
//!    for a window click. Active window uses `-id`. `xwd` writes an `.xwd` file;
//!    the other tools write `.png`.
//!
//! `flameshot` has no active-window flag, so that mode captures the current
//! screen. `import` and `xwd` need an X11 window id for active-window captures
//! (`xdotool getactivewindow`, then `xprop -root _NET_ACTIVE_WINDOW`).
//!
//! Captures are saved under `$XDG_PICTURES_DIR/iskele`, or the `XDG_PICTURES_DIR`
//! value from `~/.config/user-dirs.dirs`, or `~/Pictures/iskele`.
//!
//! [`ScreenshotEnvironment`] supplies the program list, output directory, clock,
//! window id, and process runner. Tests use fixtures and never spawn a capture
//! tool or an X11 client.

use iskele_core::{
    IskeleError, Result, ScreenshotMode, ScreenshotSnapshot, WidgetAction, WidgetId,
    WidgetProvider, WidgetSnapshot,
};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const CAPTURE_TOOLS: [&str; 5] = ["gnome-screenshot", "flameshot", "scrot", "import", "xwd"];

/// Capture program, in the order [`select_backend`] prefers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotBackend {
    /// `gnome-screenshot`.
    GnomeScreenshot,
    /// `flameshot`.
    Flameshot,
    /// `scrot`.
    Scrot,
    /// ImageMagick `import`.
    Import,
    /// X11 `xwd` window dump.
    Xwd,
}

impl ScreenshotBackend {
    /// Executable name on `PATH`.
    #[must_use]
    pub const fn binary(self) -> &'static str {
        match self {
            Self::GnomeScreenshot => "gnome-screenshot",
            Self::Flameshot => "flameshot",
            Self::Scrot => "scrot",
            Self::Import => "import",
            Self::Xwd => "xwd",
        }
    }

    /// File extension this backend actually writes.
    #[must_use]
    pub const fn file_extension(self) -> &'static str {
        match self {
            Self::Xwd => "xwd",
            Self::GnomeScreenshot | Self::Flameshot | Self::Scrot | Self::Import => "png",
        }
    }
}

const BACKEND_PRIORITY: [ScreenshotBackend; 5] = [
    ScreenshotBackend::GnomeScreenshot,
    ScreenshotBackend::Flameshot,
    ScreenshotBackend::Scrot,
    ScreenshotBackend::Import,
    ScreenshotBackend::Xwd,
];

/// First known capture tool in `programs`, following [`BACKEND_PRIORITY`].
#[must_use]
pub fn select_backend<'a, I>(programs: I) -> Option<ScreenshotBackend>
where
    I: IntoIterator<Item = &'a str>,
{
    let present: Vec<&str> = programs.into_iter().collect();
    BACKEND_PRIORITY
        .into_iter()
        .find(|backend| present.iter().any(|program| *program == backend.binary()))
}

/// `iskele-<stamp>.<ext>`, with every character outside `[A-Za-z0-9-]` removed
/// from the stamp.
#[must_use]
pub fn capture_file_name(backend: ScreenshotBackend, stamp: &str) -> String {
    format!(
        "iskele-{}.{}",
        sanitize_stamp(stamp),
        backend.file_extension()
    )
}

fn sanitize_stamp(stamp: &str) -> String {
    let cleaned: String = stamp
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if cleaned.is_empty() {
        "capture".to_owned()
    } else {
        cleaned
    }
}

/// Argument vector for one capture. The program name is [`ScreenshotBackend::binary`].
///
/// Active-window captures for `import` and `xwd` require `active_window` to be
/// a decimal id or a `0x` hex id.
pub fn capture_command(
    backend: ScreenshotBackend,
    mode: ScreenshotMode,
    path: &Path,
    active_window: Option<&str>,
) -> Result<Vec<String>> {
    let path = path
        .to_str()
        .ok_or_else(|| widget_err("screenshot: output path is not valid UTF-8"))?;
    match backend {
        ScreenshotBackend::GnomeScreenshot => Ok(gnome_args(mode, path)),
        ScreenshotBackend::Flameshot => Ok(flameshot_args(mode, path)),
        ScreenshotBackend::Scrot => Ok(scrot_args(mode, path)),
        ScreenshotBackend::Import => import_args(mode, path, active_window),
        ScreenshotBackend::Xwd => xwd_args(mode, path, active_window),
    }
}

fn gnome_args(mode: ScreenshotMode, path: &str) -> Vec<String> {
    match mode {
        ScreenshotMode::Fullscreen => vec!["-f".into(), path.into()],
        ScreenshotMode::Region => vec!["-a".into(), "-f".into(), path.into()],
        ScreenshotMode::ActiveWindow => vec!["-w".into(), "-f".into(), path.into()],
    }
}

fn flameshot_args(mode: ScreenshotMode, path: &str) -> Vec<String> {
    let verb = match mode {
        ScreenshotMode::Fullscreen => "full",
        ScreenshotMode::Region => "gui",
        ScreenshotMode::ActiveWindow => "screen",
    };
    vec![verb.into(), "--path".into(), path.into()]
}

fn scrot_args(mode: ScreenshotMode, path: &str) -> Vec<String> {
    match mode {
        ScreenshotMode::Fullscreen => vec![path.into()],
        ScreenshotMode::Region => vec!["-s".into(), path.into()],
        ScreenshotMode::ActiveWindow => vec!["-u".into(), path.into()],
    }
}

fn import_args(
    mode: ScreenshotMode,
    path: &str,
    active_window: Option<&str>,
) -> Result<Vec<String>> {
    match mode {
        ScreenshotMode::Fullscreen => Ok(vec!["-window".into(), "root".into(), path.into()]),
        ScreenshotMode::Region => Ok(vec![path.into()]),
        ScreenshotMode::ActiveWindow => {
            let id = require_window(active_window)?;
            Ok(vec!["-window".into(), id, path.into()])
        }
    }
}

fn xwd_args(mode: ScreenshotMode, path: &str, active_window: Option<&str>) -> Result<Vec<String>> {
    match mode {
        ScreenshotMode::Fullscreen => Ok(vec![
            "-root".into(),
            "-silent".into(),
            "-out".into(),
            path.into(),
        ]),
        ScreenshotMode::Region => Ok(vec!["-silent".into(), "-out".into(), path.into()]),
        ScreenshotMode::ActiveWindow => {
            let id = require_window(active_window)?;
            Ok(vec![
                "-id".into(),
                id,
                "-silent".into(),
                "-out".into(),
                path.into(),
            ])
        }
    }
}

fn require_window(active_window: Option<&str>) -> Result<String> {
    let id = active_window.unwrap_or("").trim();
    if valid_window_id(id) {
        Ok(id.to_owned())
    } else {
        Err(widget_err("screenshot: active window id is unavailable"))
    }
}

/// Decimal window id, or a `0x` / `0X` hex id.
#[must_use]
pub fn valid_window_id(id: &str) -> bool {
    let body = id
        .strip_prefix("0x")
        .or_else(|| id.strip_prefix("0X"))
        .unwrap_or(id);
    !body.is_empty() && body.chars().all(|c| c.is_ascii_hexdigit())
}

/// Decimal id printed by `xdotool getactivewindow`.
#[must_use]
pub fn parse_xdotool_window(text: &str) -> Option<String> {
    let id = text.split_whitespace().next()?.trim();
    valid_window_id(id).then(|| id.to_owned())
}

/// Hex id from `xprop -root _NET_ACTIVE_WINDOW`.
#[must_use]
pub fn parse_net_active_window(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 2 < bytes.len() {
        let is_hex_prefix =
            bytes[index] == b'0' && (bytes[index + 1] == b'x' || bytes[index + 1] == b'X');
        if !is_hex_prefix {
            index += 1;
            continue;
        }
        let start = index;
        index += 2;
        let hex_start = index;
        while index < bytes.len() && bytes[index].is_ascii_hexdigit() {
            index += 1;
        }
        if index > hex_start {
            return Some(text[start..index].to_owned());
        }
    }
    None
}

/// `YYYYMMDD-HHMMSS` in UTC for a Unix timestamp.
#[must_use]
pub fn format_utc(epoch_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = utc_parts(epoch_secs);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

fn utc_parts(epoch_secs: u64) -> (i32, u32, u32, u32, u32, u32) {
    let days = i64::try_from(epoch_secs / 86_400).unwrap_or(i64::MAX);
    let tod = u32::try_from(epoch_secs % 86_400).unwrap_or(0);
    let (year, month, day) = civil_from_days(days);
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let second = tod % 60;
    (year, month, day, hour, minute, second)
}

/// Howard Hinnant's `civil_from_days`. `days_since_unix` is days since 1970-01-01.
fn civil_from_days(days_since_unix: i64) -> (i32, u32, u32) {
    let z = days_since_unix + 719_468;
    let era = z.div_euclid(146_097);
    let doe = u64::try_from(z.rem_euclid(146_097)).unwrap_or(0);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (
        i32::try_from(year).unwrap_or(i32::MAX),
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// Directory that should receive screenshots, before the `iskele` subdirectory
/// is appended by [`pictures_directory`].
#[must_use]
pub fn pictures_dir_from_user_dirs(text: &str, home: &Path) -> Option<PathBuf> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(value) = line.strip_prefix("XDG_PICTURES_DIR=") else {
            continue;
        };
        return expand_pictures_value(unquote(value.trim()), home);
    }
    None
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if value.len() >= 2
        && ((bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\''))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn expand_pictures_value(value: &str, home: &Path) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(rest) = value.strip_prefix("$HOME") {
        let relative = rest.trim_start_matches('/');
        if relative.is_empty() {
            return Some(home.to_path_buf());
        }
        return Some(home.join(relative));
    }
    Some(PathBuf::from(value))
}

/// `…/iskele` output directory. `xdg_pictures` wins, then `user_dirs`, then
/// `~/Pictures`. `None` when no home and no override are available.
#[must_use]
pub fn pictures_directory(
    xdg_pictures: Option<&str>,
    user_dirs: Option<&str>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = xdg_pictures.map(str::trim).filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir).join("iskele"));
    }
    let home = home?;
    if let Some(text) = user_dirs {
        if let Some(dir) = pictures_dir_from_user_dirs(text, home) {
            return Some(dir.join("iskele"));
        }
    }
    Some(home.join("Pictures").join("iskele"))
}

/// Program list, destination directory, clock, and process runner for captures.
pub trait ScreenshotEnvironment: Send + Sync {
    /// Executable names visible on `PATH`.
    fn programs(&self) -> Result<Vec<String>>;

    /// Directory where the next capture is written.
    fn output_dir(&self) -> Result<PathBuf>;

    /// Stamp used in the file name. [`capture_file_name`] drops unsafe characters.
    fn timestamp(&self) -> String;

    /// Active X11 window id, when the session exposes one.
    fn active_window_id(&self) -> Option<String>;

    /// Create `dir` before the capture tool runs.
    fn prepare_dir(&self, dir: &Path) -> Result<()>;

    /// Run `program` with `args` and succeed only on a zero exit status.
    fn run(&self, program: &str, args: &[String]) -> Result<()>;
}

/// `WidgetId::Screenshot` provider.
#[derive(Debug)]
pub struct ScreenshotWidget<E> {
    env: E,
    last_saved_path: Option<PathBuf>,
}

impl<E: ScreenshotEnvironment> ScreenshotWidget<E> {
    #[must_use]
    pub fn new(env: E) -> Self {
        Self {
            env,
            last_saved_path: None,
        }
    }

    /// Snapshot of the detected backend and the last path this widget saved.
    pub fn snapshot(&self) -> Result<ScreenshotSnapshot> {
        Ok(ScreenshotSnapshot {
            last_saved_path: self.last_saved_path.clone(),
            available_backend: self
                .backend()?
                .map(|backend| backend.binary().to_owned())
                .unwrap_or_default(),
        })
    }

    fn backend(&self) -> Result<Option<ScreenshotBackend>> {
        let programs = self.env.programs()?;
        Ok(select_backend(programs.iter().map(String::as_str)))
    }

    fn capture(&mut self, mode: ScreenshotMode) -> Result<()> {
        let backend = self
            .backend()?
            .ok_or_else(|| widget_err("screenshot: no capture tool found"))?;
        let dir = self.env.output_dir()?;
        self.env.prepare_dir(&dir)?;
        let path = dir.join(capture_file_name(backend, &self.env.timestamp()));
        let window = self.env.active_window_id();
        let args = capture_command(backend, mode, &path, window.as_deref())?;
        self.env.run(backend.binary(), &args)?;
        self.last_saved_path = Some(path);
        Ok(())
    }
}

impl<E: ScreenshotEnvironment> WidgetProvider for ScreenshotWidget<E> {
    fn id(&self) -> WidgetId {
        WidgetId::Screenshot
    }

    fn poll_snapshot(&mut self) -> Result<WidgetSnapshot> {
        Ok(WidgetSnapshot::Screenshot(self.snapshot()?))
    }

    fn handle_action(&mut self, action: WidgetAction) -> Result<()> {
        match action {
            WidgetAction::CaptureScreenshot(mode) => self.capture(mode),
            _ => Err(widget_err("screenshot does not handle this action")),
        }
    }
}

/// Production environment: `PATH`, the pictures directory, UTC time, and the
/// real capture binaries.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemScreenshot;

impl SystemScreenshot {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl ScreenshotEnvironment for SystemScreenshot {
    fn programs(&self) -> Result<Vec<String>> {
        Ok(installed_programs(&CAPTURE_TOOLS))
    }

    fn output_dir(&self) -> Result<PathBuf> {
        let pictures = env::var("XDG_PICTURES_DIR").ok();
        let home = env::var_os("HOME").map(PathBuf::from);
        let user_dirs = home
            .as_ref()
            .and_then(|dir| fs::read_to_string(dir.join(".config/user-dirs.dirs")).ok());
        Ok(
            pictures_directory(pictures.as_deref(), user_dirs.as_deref(), home.as_deref())
                .unwrap_or_else(|| env::temp_dir().join("iskele-screenshots")),
        )
    }

    fn timestamp(&self) -> String {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        format_utc(secs)
    }

    fn active_window_id(&self) -> Option<String> {
        probe_active_window()
    }

    fn prepare_dir(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir).map_err(|source| IskeleError::Io {
            path: Some(dir.to_path_buf()),
            source,
        })
    }

    fn run(&self, program: &str, args: &[String]) -> Result<()> {
        run_status(program, args)
    }
}

fn probe_active_window() -> Option<String> {
    if program_on_path("xdotool") {
        if let Ok(text) = run_text("xdotool", &["getactivewindow".to_owned()]) {
            if let Some(id) = parse_xdotool_window(&text) {
                return Some(id);
            }
        }
    }
    if program_on_path("xprop") {
        if let Ok(text) = run_text(
            "xprop",
            &["-root".to_owned(), "_NET_ACTIVE_WINDOW".to_owned()],
        ) {
            return parse_net_active_window(&text);
        }
    }
    None
}

fn installed_programs(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .copied()
        .filter(|name| program_on_path(name))
        .map(str::to_owned)
        .collect()
}

fn program_on_path(name: &str) -> bool {
    if name.is_empty() || name.contains('/') || name.contains('\0') {
        return false;
    }
    let Ok(path) = env::var("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

fn run_text(program: &str, args: &[String]) -> Result<String> {
    let output = command_output(program, args)?;
    if !output.status.success() {
        return Err(widget_err(command_failure(program, &output)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_status(program: &str, args: &[String]) -> Result<()> {
    let output = command_output(program, args)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(widget_err(command_failure(program, &output)))
    }
}

fn command_output(program: &str, args: &[String]) -> Result<std::process::Output> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| IskeleError::Io {
            path: Some(PathBuf::from(program)),
            source,
        })
}

fn command_failure(program: &str, output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        format!("{program} exited with {}", output.status)
    } else {
        format!("{program} exited with {}: {stderr}", output.status)
    }
}

fn widget_err(message: impl Into<String>) -> IskeleError {
    IskeleError::Widget(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn backend_priority_picks_the_first_known_tool() {
        assert_eq!(
            select_backend(["xwd", "import", "gnome-screenshot"]),
            Some(ScreenshotBackend::GnomeScreenshot)
        );
        assert_eq!(
            select_backend(["xwd", "scrot"]),
            Some(ScreenshotBackend::Scrot)
        );
        assert_eq!(
            select_backend(["import", "xwd"]),
            Some(ScreenshotBackend::Import)
        );
        assert_eq!(select_backend(["slurp", "grim"]), None);
        assert_eq!(select_backend(Vec::<&str>::new()), None);
    }

    fn assert_capture(
        backend: ScreenshotBackend,
        mode: ScreenshotMode,
        window: Option<&str>,
        expected: &[&str],
    ) {
        let args = capture_command(backend, mode, Path::new("/tmp/my shots/shot.png"), window)
            .expect("command");
        assert_eq!(
            args,
            expected
                .iter()
                .copied()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn capture_commands_match_each_backend_and_mode() {
        let cases = [
            (
                ScreenshotBackend::GnomeScreenshot,
                ScreenshotMode::Fullscreen,
                &["-f", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::GnomeScreenshot,
                ScreenshotMode::Region,
                &["-a", "-f", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::GnomeScreenshot,
                ScreenshotMode::ActiveWindow,
                &["-w", "-f", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Flameshot,
                ScreenshotMode::Fullscreen,
                &["full", "--path", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Flameshot,
                ScreenshotMode::Region,
                &["gui", "--path", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Flameshot,
                ScreenshotMode::ActiveWindow,
                &["screen", "--path", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Scrot,
                ScreenshotMode::Fullscreen,
                &["/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Scrot,
                ScreenshotMode::Region,
                &["-s", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Scrot,
                ScreenshotMode::ActiveWindow,
                &["-u", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Import,
                ScreenshotMode::Fullscreen,
                &["-window", "root", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Import,
                ScreenshotMode::Region,
                &["/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Xwd,
                ScreenshotMode::Fullscreen,
                &["-root", "-silent", "-out", "/tmp/my shots/shot.png"][..],
            ),
            (
                ScreenshotBackend::Xwd,
                ScreenshotMode::Region,
                &["-silent", "-out", "/tmp/my shots/shot.png"][..],
            ),
        ];
        for (backend, mode, expected) in cases {
            assert_capture(backend, mode, Some("0xabc"), expected);
        }
    }

    #[test]
    fn active_window_commands_require_a_real_id_for_import_and_xwd() {
        assert_capture(
            ScreenshotBackend::Import,
            ScreenshotMode::ActiveWindow,
            Some("0x1a2b"),
            &["-window", "0x1a2b", "/tmp/my shots/shot.png"],
        );
        assert_capture(
            ScreenshotBackend::Xwd,
            ScreenshotMode::ActiveWindow,
            Some("42"),
            &["-id", "42", "-silent", "-out", "/tmp/my shots/shot.png"],
        );
        let path = Path::new("/tmp/my shots/shot.png");
        assert!(
            capture_command(
                ScreenshotBackend::Import,
                ScreenshotMode::ActiveWindow,
                path,
                None
            )
            .is_err()
        );
        assert!(
            capture_command(
                ScreenshotBackend::Xwd,
                ScreenshotMode::ActiveWindow,
                path,
                Some("not an id")
            )
            .is_err()
        );
    }

    #[test]
    fn window_id_parsers_accept_decimal_and_hex() {
        assert!(valid_window_id("42"));
        assert!(valid_window_id("0x1a2b"));
        assert!(valid_window_id("0XABC"));
        assert!(!valid_window_id(""));
        assert!(!valid_window_id("0x"));
        assert!(!valid_window_id("-1"));
        assert!(!valid_window_id("12 34"));
        assert_eq!(parse_xdotool_window("42\n").as_deref(), Some("42"));
        assert_eq!(parse_xdotool_window("nope"), None);
        assert_eq!(
            parse_net_active_window("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x3c00007\n")
                .as_deref(),
            Some("0x3c00007")
        );
        assert_eq!(parse_net_active_window("no window"), None);
    }

    #[test]
    fn utc_stamps_cover_the_epoch_and_a_leap_day() {
        assert_eq!(format_utc(0), "19700101-000000");
        assert_eq!(format_utc(1_700_000_000), "20231114-221320");
        assert_eq!(format_utc(1_704_067_200), "20240101-000000");
        assert_eq!(format_utc(1_709_164_800), "20240229-000000");
    }

    #[test]
    fn file_names_drop_unsafe_stamp_characters_and_use_the_backend_extension() {
        assert_eq!(
            capture_file_name(ScreenshotBackend::Scrot, "2026/12/16 21:25:00"),
            "iskele-20261216212500.png"
        );
        assert_eq!(
            capture_file_name(ScreenshotBackend::Xwd, "20261216-212500"),
            "iskele-20261216-212500.xwd"
        );
        assert_eq!(
            capture_file_name(ScreenshotBackend::Import, "///"),
            "iskele-capture.png"
        );
    }

    #[test]
    fn pictures_directory_prefers_the_environment_then_user_dirs_then_home() {
        let home = Path::new("/home/ada");
        let user_dirs = "\
# comment\n\
XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n\
XDG_PICTURES_DIR=\"$HOME/Pictures\"\n\
";
        assert_eq!(
            pictures_dir_from_user_dirs(user_dirs, home),
            Some(PathBuf::from("/home/ada/Pictures"))
        );
        assert_eq!(
            pictures_directory(Some("/data/pics"), Some(user_dirs), Some(home)),
            Some(PathBuf::from("/data/pics/iskele"))
        );
        assert_eq!(
            pictures_directory(None, Some(user_dirs), Some(home)),
            Some(PathBuf::from("/home/ada/Pictures/iskele"))
        );
        assert_eq!(
            pictures_directory(None, Some("XDG_PICTURES_DIR='/srv/images'\n"), Some(home)),
            Some(PathBuf::from("/srv/images/iskele"))
        );
        assert_eq!(
            pictures_directory(None, Some("# nothing\n"), Some(home)),
            Some(PathBuf::from("/home/ada/Pictures/iskele"))
        );
        assert_eq!(pictures_directory(None, None, None), None);
        assert_eq!(
            pictures_directory(Some("  "), None, Some(home)),
            Some(PathBuf::from("/home/ada/Pictures/iskele"))
        );
    }

    #[derive(Clone)]
    struct FakeShot {
        inner: Arc<Mutex<FakeShotInner>>,
    }

    struct FakeShotInner {
        programs: Vec<String>,
        dir: PathBuf,
        stamp: String,
        window: Option<String>,
        fail_prepare: bool,
        fail_run: bool,
        runs: Vec<(String, Vec<String>)>,
    }

    impl FakeShot {
        fn new(programs: &[&str]) -> Self {
            Self {
                inner: Arc::new(Mutex::new(FakeShotInner {
                    programs: programs
                        .iter()
                        .map(|program| (*program).to_owned())
                        .collect(),
                    dir: PathBuf::from("/tmp/iskele-test-shots"),
                    stamp: "20261216-212500".to_owned(),
                    window: Some("42".to_owned()),
                    fail_prepare: false,
                    fail_run: false,
                    runs: Vec::new(),
                })),
            }
        }

        fn runs(&self) -> Vec<(String, Vec<String>)> {
            self.inner.lock().expect("shot").runs.clone()
        }

        fn set_fail_run(&self, fail: bool) {
            self.inner.lock().expect("shot").fail_run = fail;
        }

        fn set_fail_prepare(&self, fail: bool) {
            self.inner.lock().expect("shot").fail_prepare = fail;
        }

        fn set_window(&self, window: Option<&str>) {
            self.inner.lock().expect("shot").window = window.map(str::to_owned);
        }
    }

    impl ScreenshotEnvironment for FakeShot {
        fn programs(&self) -> Result<Vec<String>> {
            Ok(self.inner.lock().expect("shot").programs.clone())
        }

        fn output_dir(&self) -> Result<PathBuf> {
            Ok(self.inner.lock().expect("shot").dir.clone())
        }

        fn timestamp(&self) -> String {
            self.inner.lock().expect("shot").stamp.clone()
        }

        fn active_window_id(&self) -> Option<String> {
            self.inner.lock().expect("shot").window.clone()
        }

        fn prepare_dir(&self, _dir: &Path) -> Result<()> {
            if self.inner.lock().expect("shot").fail_prepare {
                Err(widget_err("prepare failed"))
            } else {
                Ok(())
            }
        }

        fn run(&self, program: &str, args: &[String]) -> Result<()> {
            let mut guard = self.inner.lock().expect("shot");
            if guard.fail_run {
                return Err(widget_err("capture failed"));
            }
            guard.runs.push((program.to_owned(), args.to_vec()));
            Ok(())
        }
    }

    fn shot(widget: &ScreenshotWidget<FakeShot>) -> ScreenshotSnapshot {
        widget.snapshot().expect("snapshot")
    }

    #[test]
    fn widget_reports_the_backend_and_records_a_successful_capture() {
        let env = FakeShot::new(&["xwd", "scrot"]);
        let mut widget = ScreenshotWidget::new(env.clone());
        assert_eq!(widget.id(), WidgetId::Screenshot);
        assert_eq!(
            shot(&widget),
            ScreenshotSnapshot {
                last_saved_path: None,
                available_backend: "scrot".to_owned(),
            }
        );

        widget
            .handle_action(WidgetAction::CaptureScreenshot(ScreenshotMode::Region))
            .expect("capture");
        let saved = PathBuf::from("/tmp/iskele-test-shots/iskele-20261216-212500.png");
        assert_eq!(
            shot(&widget).last_saved_path.as_deref(),
            Some(saved.as_path())
        );
        assert_eq!(
            env.runs(),
            vec![(
                "scrot".to_owned(),
                vec!["-s".to_owned(), saved.display().to_string()]
            )]
        );

        env.set_fail_run(true);
        assert!(
            widget
                .handle_action(WidgetAction::CaptureScreenshot(ScreenshotMode::Fullscreen))
                .is_err()
        );
        assert_eq!(
            shot(&widget).last_saved_path.as_deref(),
            Some(saved.as_path())
        );
        assert_eq!(env.runs().len(), 1);
    }

    #[test]
    fn missing_tool_and_prepare_failure_do_not_spawn_a_capture() {
        let env = FakeShot::new(&[]);
        let mut widget = ScreenshotWidget::new(env.clone());
        assert_eq!(shot(&widget).available_backend, "");
        assert!(
            widget
                .handle_action(WidgetAction::CaptureScreenshot(ScreenshotMode::Fullscreen))
                .is_err()
        );
        assert_eq!(env.runs(), Vec::new());

        let env = FakeShot::new(&["import"]);
        env.set_fail_prepare(true);
        let mut widget = ScreenshotWidget::new(env.clone());
        assert!(
            widget
                .handle_action(WidgetAction::CaptureScreenshot(ScreenshotMode::Fullscreen))
                .is_err()
        );
        assert_eq!(env.runs(), Vec::new());
        assert_eq!(shot(&widget).last_saved_path, None);
    }

    #[test]
    fn active_window_import_uses_the_injected_id_and_rejects_other_actions() {
        let env = FakeShot::new(&["import"]);
        let mut widget = ScreenshotWidget::new(env.clone());
        widget
            .handle_action(WidgetAction::CaptureScreenshot(
                ScreenshotMode::ActiveWindow,
            ))
            .expect("capture");
        assert_eq!(
            env.runs()[0].1,
            vec![
                "-window".to_owned(),
                "42".to_owned(),
                "/tmp/iskele-test-shots/iskele-20261216-212500.png".to_owned()
            ]
        );

        env.set_window(None);
        assert!(
            widget
                .handle_action(WidgetAction::CaptureScreenshot(
                    ScreenshotMode::ActiveWindow
                ))
                .is_err()
        );
        assert!(widget.handle_action(WidgetAction::ToggleMute).is_err());
    }
}
