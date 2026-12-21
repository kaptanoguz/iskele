//! Freedesktop `.desktop` command-line parsing and detached application launching.

use iskele_core::{DesktopAction, DesktopApp, IskeleError, Result};
use std::path::Path;
use std::process::{Command, Stdio};

/// Splits a `.desktop` `Exec` command string into argv tokens, stripping field codes (`%f`, `%u`, etc.).
pub fn clean_desktop_exec(exec: &str) -> Vec<String> {
    let raw_tokens = split_shell_words(exec);
    let mut out = Vec::with_capacity(raw_tokens.len());
    for token in raw_tokens {
        if token.starts_with('%') && token.len() == 2 {
            continue;
        }
        let cleaned = token
            .replace("%f", "")
            .replace("%F", "")
            .replace("%u", "")
            .replace("%U", "")
            .replace("%i", "")
            .replace("%c", "")
            .replace("%k", "")
            .replace("%%", "%");
        if !cleaned.is_empty() {
            out.push(cleaned);
        }
    }
    out
}

fn split_shell_words(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    let mut in_token = false;

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch == '\\' {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else {
                    in_token = true;
                    current.push(ch);
                }
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

/// Launches a [`DesktopApp`] detached in the background.
pub fn launch_desktop_app(app: &DesktopApp) -> Result<()> {
    let argv = clean_desktop_exec(&app.exec);
    let Some((prog, args)) = argv.split_first() else {
        return Err(IskeleError::NotFound(format!(
            "empty Exec for {}",
            app.desktop_id
        )));
    };
    if app.terminal {
        let mut cmd = Command::new("x-terminal-emulator");
        cmd.arg("-e").arg(prog).args(args);
        spawn_detached(&mut cmd)
    } else {
        let mut cmd = Command::new(prog);
        cmd.args(args);
        spawn_detached(&mut cmd)
    }
}

/// Launches a Jump List [`DesktopAction`].
pub fn launch_desktop_action(action: &DesktopAction) -> Result<()> {
    let argv = clean_desktop_exec(&action.exec);
    let Some((prog, args)) = argv.split_first() else {
        return Err(IskeleError::NotFound(format!(
            "empty Exec for action {}",
            action.id
        )));
    };
    let mut cmd = Command::new(prog);
    cmd.args(args);
    spawn_detached(&mut cmd)
}

/// Opens a file, folder, or URI (`trash:///`, etc.) via `xdg-open`.
pub fn open_path_xdg(path: &Path) -> Result<()> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    spawn_detached(&mut cmd)
}

/// Opens a URI string (`trash:///`, etc.) via `xdg-open`.
pub fn open_uri_xdg(uri: &str) -> Result<()> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(uri);
    spawn_detached(&mut cmd)
}

/// Opens the desktop Calendar application (Linux Mint XApp Calendar or common fallbacks).
pub fn open_calendar_app() -> Result<()> {
    let candidates: &[(&str, &[&str])] = &[
        ("clockenstein-calendar", &[]),
        ("gnome-calendar", &[]),
        ("korganizer", &[]),
        ("cinnamon-settings", &["calendar"]),
    ];
    let mut last_err = None;
    for &(prog, args) in candidates {
        let mut cmd = Command::new(prog);
        cmd.args(args);
        match spawn_detached(&mut cmd) {
            Ok(()) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| IskeleError::NotFound("no calendar app found".to_owned())))
}

fn spawn_detached(cmd: &mut Command) -> Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| IskeleError::Platform(format!("failed to spawn process: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_exec_quotes_and_field_codes() {
        assert_eq!(
            clean_desktop_exec("\"/usr/bin/My App\" --new-window %U"),
            vec!["/usr/bin/My App", "--new-window"]
        );
        assert_eq!(
            clean_desktop_exec("env FOO=1 firefox %u"),
            vec!["env", "FOO=1", "firefox"]
        );
    }
}
