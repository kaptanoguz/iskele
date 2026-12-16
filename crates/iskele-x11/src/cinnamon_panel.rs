//! Cinnamon panel auto-hide guard and crash-safe state restoration.

use iskele_core::{DockPosition, IskeleError, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PanelBackup {
    panels_autohide: Vec<String>,
}

/// Parses a GSettings string-array literal like `['1:true', '2:false']`.
pub fn parse_gsettings_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed == "@as []" || trimmed == "[]" {
        return Vec::new();
    }
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .filter_map(|item| {
            let s = item.trim();
            if s.is_empty() {
                return None;
            }
            Some(s.trim_matches('\'').trim_matches('"').to_owned())
        })
        .collect()
}

/// Formats entries back into a GSettings GVariant string array literal.
pub fn format_gsettings_list(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".to_owned();
    }
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "")))
        .collect();
    format!("[{}]", quoted.join(", "))
}

/// Finds panel IDs from `org.cinnamon panels-enabled` (`"id:monitor:edge"`) matching `position`.
pub fn panel_ids_at_edge(panels_enabled: &[String], position: DockPosition) -> Vec<String> {
    let target_edge = match position {
        DockPosition::Bottom => "bottom",
        DockPosition::Left => "left",
        DockPosition::Right => "right",
    };
    panels_enabled
        .iter()
        .filter_map(|entry| {
            let mut parts = entry.split(':');
            let id = parts.next()?;
            let _monitor = parts.next()?;
            let edge = parts.next()?;
            if edge.eq_ignore_ascii_case(target_edge) {
                Some(id.to_owned())
            } else {
                None
            }
        })
        .collect()
}

/// Updates `panels-autohide` entries (`"id:bool"`) so panels matching `panel_ids` become `true`.
pub fn compute_hidden_autohide_entries(current: &[String], panel_ids: &[String]) -> Vec<String> {
    if panel_ids.is_empty() {
        return current.to_vec();
    }
    let mut updated = Vec::with_capacity(current.len() + panel_ids.len());
    let mut seen = Vec::new();
    for entry in current {
        if let Some((id, _)) = entry.split_once(':')
            && panel_ids.iter().any(|p| p == id)
        {
            updated.push(format!("{id}:true"));
            seen.push(id.to_owned());
            continue;
        }
        updated.push(entry.clone());
    }
    for id in panel_ids {
        if !seen.iter().any(|s| s == id) {
            updated.push(format!("{id}:true"));
        }
    }
    updated
}

fn backup_file_path() -> PathBuf {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("iskele")
        .join("cinnamon-panel-backup.json")
}

fn gsettings_get(schema: &str, key: &str) -> Result<String> {
    let out = Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .map_err(|e| IskeleError::Platform(format!("failed to invoke gsettings get: {e}")))?;
    if !out.status.success() {
        return Err(IskeleError::Platform(format!(
            "gsettings get {schema} {key} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn gsettings_set(schema: &str, key: &str, value: &str) -> Result<()> {
    let out = Command::new("gsettings")
        .args(["set", schema, key, value])
        .output()
        .map_err(|e| IskeleError::Platform(format!("failed to invoke gsettings set: {e}")))?;
    if !out.status.success() {
        return Err(IskeleError::Platform(format!(
            "gsettings set {schema} {key} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

/// RAII guard that temporarily enables Cinnamon panel auto-hide on the dock edge
/// and restores the previous setting on drop (with disk backup for crash recovery).
#[derive(Debug)]
pub struct CinnamonPanelGuard {
    restore_on_drop: bool,
}

impl CinnamonPanelGuard {
    /// Temporarily hides Cinnamon panels located at `position` and records a backup on disk.
    pub fn activate_for_position(position: DockPosition, restore_on_exit: bool) -> Result<Self> {
        let enabled_raw = gsettings_get("org.cinnamon", "panels-enabled")?;
        let autohide_raw = gsettings_get("org.cinnamon", "panels-autohide")?;
        let enabled = parse_gsettings_list(&enabled_raw);
        let current_autohide = parse_gsettings_list(&autohide_raw);

        let backup_path = backup_file_path();
        if !backup_path.exists() {
            if let Some(parent) = backup_path.parent() {
                fs::create_dir_all(parent).map_err(|source| IskeleError::Io {
                    path: Some(parent.to_path_buf()),
                    source,
                })?;
            }
            let backup = PanelBackup {
                panels_autohide: current_autohide.clone(),
            };
            let json = serde_json::to_string_pretty(&backup)?;
            fs::write(&backup_path, json).map_err(|source| IskeleError::Io {
                path: Some(backup_path),
                source,
            })?;
        }

        let target_ids = panel_ids_at_edge(&enabled, position);
        let next = compute_hidden_autohide_entries(&current_autohide, &target_ids);
        if next != current_autohide {
            gsettings_set(
                "org.cinnamon",
                "panels-autohide",
                &format_gsettings_list(&next),
            )?;
        }

        Ok(Self {
            restore_on_drop: restore_on_exit,
        })
    }
}

impl Drop for CinnamonPanelGuard {
    fn drop(&mut self) {
        if self.restore_on_drop {
            let _ = restore_panel();
        }
    }
}

/// Restores Cinnamon's native panel visibility from backup if a backup exists.
pub fn restore_panel() -> Result<()> {
    let backup_path = backup_file_path();
    if !backup_path.exists() {
        return Ok(());
    }
    let raw = fs::read_to_string(&backup_path).map_err(|source| IskeleError::Io {
        path: Some(backup_path.clone()),
        source,
    })?;
    let backup: PanelBackup = serde_json::from_str(&raw)?;
    let formatted = format_gsettings_list(&backup.panels_autohide);
    gsettings_set("org.cinnamon", "panels-autohide", &formatted)?;
    let _ = fs::remove_file(&backup_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_gsettings_lists() {
        let parsed = parse_gsettings_list("['1:true', '2:false']");
        assert_eq!(parsed, vec!["1:true", "2:false"]);
        assert_eq!(format_gsettings_list(&parsed), "['1:true', '2:false']");
        assert_eq!(parse_gsettings_list("@as []"), Vec::<String>::new());
        assert_eq!(format_gsettings_list(&[]), "@as []");
    }

    #[test]
    fn computes_autohide_only_for_matching_edge_panels() {
        let enabled = vec!["1:0:top".to_owned(), "2:0:bottom".to_owned()];
        let ids = panel_ids_at_edge(&enabled, DockPosition::Bottom);
        assert_eq!(ids, vec!["2"]);

        let current = vec!["1:false".to_owned(), "2:false".to_owned()];
        let next = compute_hidden_autohide_entries(&current, &ids);
        assert_eq!(next, vec!["1:false", "2:true"]);

        let top_ids = panel_ids_at_edge(&enabled, DockPosition::Left);
        assert_eq!(top_ids, Vec::<String>::new());
        assert_eq!(compute_hidden_autohide_entries(&current, &top_ids), current);
    }
}
