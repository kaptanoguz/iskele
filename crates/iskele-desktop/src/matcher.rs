//! `WM_CLASS`, `StartupWMClass`, desktop-id, and `/proc/<pid>/cmdline` matching.

use std::fs;
use std::path::Path;

use iskele_core::{DesktopApp, WindowInfo};

/// How strongly a window matches a desktop entry. Earlier variants win.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MatchRank {
    DesktopId,
    StartupWmInstance,
    StartupWmClass,
    WmClass,
    WmInstance,
    Cmdline,
}

/// Matches `window` against `apps`.
///
/// Priority, best first:
/// 1. `WindowInfo::desktop_id` against the desktop-file id
/// 2. `StartupWMClass` against `wm_instance` (keeps PWAs distinct from their browser)
/// 3. `StartupWMClass` against `wm_class`
/// 4. `wm_class` against the desktop id stem, its final rDNS component, or the `Exec` basename
/// 5. the same comparison for `wm_instance`
/// 6. `/proc/<pid>/cmdline` argv0 basename against those same tokens
///
/// On equal rank, visible entries (`!no_display`) beat hidden aliases (`no_display`), and
/// earlier scan hits break remaining ties. Comparison of class and instance names is ASCII
/// case-insensitive.
#[must_use]
pub fn match_desktop_app<'a>(
    apps: &'a [DesktopApp],
    window: &WindowInfo,
    cmdline: Option<&str>,
) -> Option<&'a DesktopApp> {
    match_desktop_app_with_pinned(apps, window, cmdline, |_| false)
}

/// Like [`match_desktop_app`], but prefers entries accepted by `is_pinned` over unpinned
/// duplicates at the same match rank.
#[must_use]
pub fn match_desktop_app_with_pinned<'a, F>(
    apps: &'a [DesktopApp],
    window: &WindowInfo,
    cmdline: Option<&str>,
    is_pinned: F,
) -> Option<&'a DesktopApp>
where
    F: Fn(&str) -> bool,
{
    let mut best: Option<((MatchRank, bool, bool, usize), usize)> = None;
    for (index, app) in apps.iter().enumerate() {
        let Some(rank) = rank_for(app, window, cmdline) else {
            continue;
        };
        let key = (rank, !is_pinned(&app.desktop_id), app.no_display, index);
        if best.is_none_or(|(current, _)| key < current) {
            best = Some((key, index));
        }
    }
    best.map(|(_, index)| &apps[index])
}

pub fn desktop_ids_match(left: &str, right: &str) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left == right {
        return true;
    }
    let left_stem = left.strip_suffix(".desktop").unwrap_or(left);
    let right_stem = right.strip_suffix(".desktop").unwrap_or(right);
    left_stem == right_stem
}

fn rank_for(app: &DesktopApp, window: &WindowInfo, cmdline: Option<&str>) -> Option<MatchRank> {
    if let Some(id) = window.desktop_id.as_deref() {
        if desktop_ids_match(id, &app.desktop_id) {
            return Some(MatchRank::DesktopId);
        }
    }
    if let Some(startup) = app.startup_wm_class.as_deref() {
        if eq_nonempty(startup, &window.wm_instance) {
            return Some(MatchRank::StartupWmInstance);
        }
        if eq_nonempty(startup, &window.wm_class) {
            return Some(MatchRank::StartupWmClass);
        }
    }
    let tokens = identity_tokens(app);
    if tokens
        .iter()
        .any(|token| eq_nonempty(token, &window.wm_class))
    {
        return Some(MatchRank::WmClass);
    }
    if tokens
        .iter()
        .any(|token| eq_nonempty(token, &window.wm_instance))
    {
        return Some(MatchRank::WmInstance);
    }
    if let Some(argv0) = cmdline.and_then(argv0_basename) {
        if tokens.iter().any(|token| eq_nonempty(token, &argv0)) {
            return Some(MatchRank::Cmdline);
        }
    }
    None
}

fn identity_tokens(app: &DesktopApp) -> Vec<String> {
    let mut tokens = Vec::new();
    if let Some(stem) = app.desktop_id.strip_suffix(".desktop") {
        tokens.push(stem.to_owned());
        if let Some(last) = stem.rsplit_once('.').map(|(_, last)| last) {
            if last.len() >= 2 {
                tokens.push(last.to_owned());
            }
        }
    }
    if let Some(bin) = exec_basename(&app.exec) {
        if !tokens.iter().any(|token| token.eq_ignore_ascii_case(&bin)) {
            tokens.push(bin);
        }
    }
    tokens
}

fn eq_nonempty(left: &str, right: &str) -> bool {
    !left.is_empty() && left.eq_ignore_ascii_case(right)
}

pub(crate) fn exec_basename(exec: &str) -> Option<String> {
    let tokens = split_exec_tokens(exec);
    let mut iter = tokens.into_iter();
    let first = iter.next()?;
    let command = if first == "env" {
        iter.find(|token| !token.contains('='))?
    } else {
        first
    };
    Path::new(&command)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

pub(crate) fn exec_has_basename(exec: &str, bin: &str) -> bool {
    if bin.is_empty() {
        return false;
    }
    command_basenames(exec)
        .iter()
        .any(|name| name.eq_ignore_ascii_case(bin))
}

/// Basenames referenced by a desktop `Exec` or a shell-quoted XBEL `exec` attribute.
///
/// GTK stores the whole command inside one pair of quotes (`'firefox %u'`), so a token that
/// still contains whitespace is split again.
fn command_basenames(exec: &str) -> Vec<String> {
    let mut names = Vec::new();
    for token in split_exec_tokens(exec) {
        if token.chars().any(char::is_whitespace) {
            names.extend(command_basenames(&token));
            continue;
        }
        if let Some(name) = Path::new(&token).file_name().and_then(|name| name.to_str()) {
            names.push(name.to_owned());
        }
    }
    names
}

fn split_exec_tokens(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = exec.chars();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        match quote {
            Some(active) if ch == active => quote = None,
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            Some(_) | None if ch == '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            Some(_) | None => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn argv0_basename(cmdline: &str) -> Option<String> {
    let trimmed = cmdline.trim();
    if trimmed.is_empty() {
        return None;
    }
    Path::new(trimmed)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// Reads argv0 from `/proc/<pid>/cmdline`.
#[must_use]
pub fn read_proc_cmdline(pid: u32) -> Option<String> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    parse_cmdline_argv0(&bytes)
}

pub(crate) fn parse_cmdline_argv0(bytes: &[u8]) -> Option<String> {
    let raw = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    if raw.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(raw);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use iskele_core::{DesktopApp, Rect, WindowId, WindowInfo, WindowState};

    use super::{
        exec_basename, exec_has_basename, match_desktop_app, match_desktop_app_with_pinned,
        parse_cmdline_argv0, read_proc_cmdline,
    };

    fn app(id: &str, exec: &str, startup: Option<&str>) -> DesktopApp {
        DesktopApp {
            desktop_id: id.to_owned(),
            name: id.trim_end_matches(".desktop").to_owned(),
            generic_name: None,
            comment: None,
            exec: exec.to_owned(),
            icon: None,
            startup_wm_class: startup.map(str::to_owned),
            categories: Vec::new(),
            actions: Vec::new(),
            terminal: false,
            no_display: false,
            path: PathBuf::from(id),
        }
    }

    fn window(
        class: &str,
        instance: &str,
        desktop_id: Option<&str>,
        pid: Option<u32>,
    ) -> WindowInfo {
        WindowInfo {
            id: WindowId(7),
            title: String::new(),
            wm_class: class.to_owned(),
            wm_instance: instance.to_owned(),
            pid,
            desktop_id: desktop_id.map(str::to_owned),
            geometry: Rect::default(),
            monitor_name: None,
            state: WindowState::default(),
            is_active: true,
        }
    }

    #[test]
    fn desktop_id_outranks_startup_wm_class() {
        let apps = vec![
            app("other.desktop", "other", Some("Firefox")),
            app("firefox.desktop", "firefox", Some("Firefox")),
        ];
        let matched = match_desktop_app(
            &apps,
            &window("Firefox", "Navigator", Some("firefox"), None),
            None,
        )
        .expect("match");
        assert_eq!(matched.desktop_id, "firefox.desktop");
    }

    #[test]
    fn startup_wm_class_matches_class_and_instance() {
        let apps = vec![
            app("editor.desktop", "editor", None),
            app("browser.desktop", "browser", Some("Navigator")),
        ];
        let by_class =
            match_desktop_app(&apps, &window("navigator", "", None, None), None).expect("class");
        assert_eq!(by_class.desktop_id, "browser.desktop");
        let by_instance =
            match_desktop_app(&apps, &window("something", "Navigator", None, None), None)
                .expect("instance");
        assert_eq!(by_instance.desktop_id, "browser.desktop");
    }

    #[test]
    fn wm_class_matches_exec_stem_and_rdns_component() {
        let apps = vec![
            app("org.gnome.Nautilus.desktop", "nautilus", None),
            app("mousepad.desktop", "/usr/bin/mousepad %F", None),
        ];
        let nautilus = match_desktop_app(&apps, &window("Nautilus", "nautilus", None, None), None)
            .expect("nautilus");
        assert_eq!(nautilus.desktop_id, "org.gnome.Nautilus.desktop");
        let mousepad =
            match_desktop_app(&apps, &window("Mousepad", "", None, None), None).expect("mousepad");
        assert_eq!(mousepad.desktop_id, "mousepad.desktop");
    }

    #[test]
    fn cmdline_is_only_a_fallback() {
        let apps = vec![
            app("custom.desktop", "env FOO=1 /opt/custom-tool --flag", None),
            app("other.desktop", "other", Some("Other")),
        ];
        let fallback = match_desktop_app(
            &apps,
            &window("Unknown", "", None, Some(9)),
            Some("/opt/bin/custom-tool"),
        )
        .expect("cmdline");
        assert_eq!(fallback.desktop_id, "custom.desktop");

        let ranked = match_desktop_app(
            &apps,
            &window("Other", "", None, Some(9)),
            Some("/opt/bin/custom-tool"),
        )
        .expect("startup wins");
        assert_eq!(ranked.desktop_id, "other.desktop");
    }

    #[test]
    fn unknown_window_returns_none() {
        let apps = vec![app("firefox.desktop", "firefox", Some("Firefox"))];
        assert!(match_desktop_app(&apps, &window("Terminal", "xterm", None, None), None).is_none());
    }

    #[test]
    fn exec_basename_skips_env_and_quotes() {
        assert_eq!(
            exec_basename(r#""/usr/bin/firefox" %u"#).as_deref(),
            Some("firefox")
        );
        assert_eq!(
            exec_basename("env FOO=1 /usr/bin/bar --flag").as_deref(),
            Some("bar")
        );
        assert!(exec_has_basename("'firefox %u'", "firefox"));
    }

    #[test]
    fn cmdline_bytes_split_on_nul() {
        assert_eq!(
            parse_cmdline_argv0(b"/usr/bin/foo\0--bar\0").as_deref(),
            Some("/usr/bin/foo")
        );
        assert!(parse_cmdline_argv0(b"\0").is_none());
        assert!(parse_cmdline_argv0(b"").is_none());
    }

    #[test]
    fn reads_this_process_cmdline() {
        let argv0 = read_proc_cmdline(std::process::id()).expect("proc cmdline");
        assert_ne!(argv0, "");
    }

    #[test]
    fn visible_entry_beats_earlier_no_display_alias() {
        let mut hidden = app(
            "com.google.Chrome.desktop",
            "/usr/bin/google-chrome-stable %U",
            Some("google-chrome"),
        );
        hidden.no_display = true;
        let visible = app(
            "google-chrome.desktop",
            "/usr/bin/google-chrome-stable %U",
            Some("google-chrome"),
        );
        let apps = vec![hidden, visible];
        let matched = match_desktop_app(
            &apps,
            &window("Google-chrome", "google-chrome", None, None),
            None,
        )
        .expect("match");
        assert_eq!(matched.desktop_id, "google-chrome.desktop");
    }

    #[test]
    fn pinned_entry_beats_earlier_unpinned_duplicate() {
        let apps = vec![
            app(
                "com.google.Chrome.desktop",
                "/usr/bin/google-chrome-stable %U",
                Some("google-chrome"),
            ),
            app(
                "google-chrome.desktop",
                "/usr/bin/google-chrome-stable %U",
                Some("google-chrome"),
            ),
        ];
        let matched = match_desktop_app_with_pinned(
            &apps,
            &window("Google-chrome", "google-chrome", None, None),
            None,
            |id| id == "google-chrome.desktop",
        )
        .expect("match");
        assert_eq!(matched.desktop_id, "google-chrome.desktop");
    }

    #[test]
    fn pwa_startup_wm_instance_beats_browser_wm_class() {
        let apps = vec![
            app(
                "google-chrome.desktop",
                "/usr/bin/google-chrome-stable %U",
                Some("google-chrome"),
            ),
            app(
                "chrome-abc-Default.desktop",
                "/opt/google/chrome/google-chrome --app-id=abc",
                Some("crx_abc"),
            ),
        ];
        let matched =
            match_desktop_app(&apps, &window("Google-chrome", "crx_abc", None, None), None)
                .expect("match");
        assert_eq!(matched.desktop_id, "chrome-abc-Default.desktop");
    }
}
