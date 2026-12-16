//! TOML and JSON theme files.
//!
//! Custom themes live in [`user_themes_dir`] (`$XDG_CONFIG_HOME/iskele/themes`,
//! normally `~/.config/iskele/themes`). Each `.toml` or `.json` file is one
//! [`ThemeDefinition`](iskele_core::ThemeDefinition). `font_family` may be
//! omitted; every color and the other token fields are required.

use iskele_core::{IskeleError, Result, ThemeDefinition, ThemePalette, ThemeTokens};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Directory scanned for user themes (`$XDG_CONFIG_HOME/iskele/themes`).
#[must_use]
pub fn user_themes_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("iskele")
        .join("themes")
}

pub(crate) fn load_custom_theme(path: &Path) -> Result<ThemeDefinition> {
    if !path.exists() {
        return Err(io_at(
            path,
            std::io::Error::new(std::io::ErrorKind::NotFound, "theme file not found"),
        ));
    }
    if !path.is_file() {
        return Err(IskeleError::Theme(format!(
            "theme path is not a file: {}",
            path.display()
        )));
    }
    let format = theme_format(path)?;
    let raw = std::fs::read_to_string(path).map_err(|source| io_at(path, source))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut theme = parse_theme(raw, path, format)?;
    normalize(&mut theme);
    validate_theme(&theme)?;
    Ok(theme)
}

/// Loads `.toml` and `.json` themes directly inside `dir`, in sorted path order.
///
/// Hidden files, subdirectories, and other extensions are skipped. A missing
/// directory, a malformed theme, or a repeated theme id is an error.
pub(crate) fn load_themes_from_dir(dir: &Path) -> Result<Vec<ThemeDefinition>> {
    if !dir.exists() {
        return Err(io_at(
            dir,
            std::io::Error::new(std::io::ErrorKind::NotFound, "theme directory not found"),
        ));
    }
    if !dir.is_dir() {
        return Err(IskeleError::Theme(format!(
            "theme path is not a directory: {}",
            dir.display()
        )));
    }

    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|source| io_at(dir, source))? {
        let entry = entry.map_err(|source| io_at(dir, source))?;
        let path = entry.path();
        if is_hidden(&path) || !path.is_file() {
            continue;
        }
        if extension_is(&path, "toml") || extension_is(&path, "json") {
            paths.push(path);
        }
    }
    paths.sort();

    let mut themes: Vec<ThemeDefinition> = Vec::with_capacity(paths.len());
    for path in paths {
        let theme = load_custom_theme(&path)?;
        if themes.iter().any(|existing| existing.id == theme.id) {
            return Err(IskeleError::Theme(format!(
                "duplicate theme id '{}' in {}",
                theme.id,
                path.display()
            )));
        }
        themes.push(theme);
    }
    Ok(themes)
}

/// Loads the user theme directory.
///
/// A missing directory is an empty catalog so a fresh install does not error.
pub(crate) fn load_user_themes() -> Result<Vec<ThemeDefinition>> {
    let dir = user_themes_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    load_themes_from_dir(&dir)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    id: String,
    name: String,
    is_dark: bool,
    palette: PaletteFile,
    tokens: TokensFile,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaletteFile {
    dock_bg: String,
    dock_border: String,
    dock_shadow: String,
    flyout_bg: String,
    flyout_border: String,
    text_primary: String,
    text_secondary: String,
    accent: String,
    indicator_active: String,
    indicator_running: String,
    urgent: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TokensFile {
    border_width_px: f64,
    corner_radius_px: f64,
    specular_highlight: String,
    #[serde(default)]
    font_family: Option<String>,
}

#[derive(Clone, Copy)]
enum ThemeFormat {
    Toml,
    Json,
}

fn theme_format(path: &Path) -> Result<ThemeFormat> {
    if extension_is(path, "toml") {
        Ok(ThemeFormat::Toml)
    } else if extension_is(path, "json") {
        Ok(ThemeFormat::Json)
    } else {
        let ext = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("");
        Err(IskeleError::Theme(format!(
            "unsupported theme format '{ext}' for {} (expected .toml or .json)",
            path.display()
        )))
    }
}

fn parse_theme(raw: &str, path: &Path, format: ThemeFormat) -> Result<ThemeDefinition> {
    let file = match format {
        ThemeFormat::Toml => toml::from_str::<ThemeFile>(raw).map_err(|err| {
            IskeleError::Theme(format!(
                "failed to parse TOML theme {}: {err}",
                path.display()
            ))
        })?,
        ThemeFormat::Json => serde_json::from_str::<ThemeFile>(raw).map_err(|err| {
            IskeleError::Theme(format!(
                "failed to parse JSON theme {}: {err}",
                path.display()
            ))
        })?,
    };
    Ok(ThemeDefinition {
        id: file.id,
        name: file.name,
        is_dark: file.is_dark,
        palette: ThemePalette {
            dock_bg: file.palette.dock_bg,
            dock_border: file.palette.dock_border,
            dock_shadow: file.palette.dock_shadow,
            flyout_bg: file.palette.flyout_bg,
            flyout_border: file.palette.flyout_border,
            text_primary: file.palette.text_primary,
            text_secondary: file.palette.text_secondary,
            accent: file.palette.accent,
            indicator_active: file.palette.indicator_active,
            indicator_running: file.palette.indicator_running,
            urgent: file.palette.urgent,
        },
        tokens: ThemeTokens {
            border_width_px: file.tokens.border_width_px,
            corner_radius_px: file.tokens.corner_radius_px,
            specular_highlight: file.tokens.specular_highlight,
            font_family: file.tokens.font_family,
        },
    })
}

fn normalize(theme: &mut ThemeDefinition) {
    trim_in_place(&mut theme.id);
    trim_in_place(&mut theme.name);
    let palette = &mut theme.palette;
    trim_in_place(&mut palette.dock_bg);
    trim_in_place(&mut palette.dock_border);
    trim_in_place(&mut palette.dock_shadow);
    trim_in_place(&mut palette.flyout_bg);
    trim_in_place(&mut palette.flyout_border);
    trim_in_place(&mut palette.text_primary);
    trim_in_place(&mut palette.text_secondary);
    trim_in_place(&mut palette.accent);
    trim_in_place(&mut palette.indicator_active);
    trim_in_place(&mut palette.indicator_running);
    trim_in_place(&mut palette.urgent);
    trim_in_place(&mut theme.tokens.specular_highlight);
    if let Some(font) = theme.tokens.font_family.as_mut() {
        trim_in_place(font);
    }
}

fn trim_in_place(value: &mut String) {
    let trimmed = value.trim();
    if trimmed.len() != value.len() {
        *value = trimmed.to_owned();
    }
}

pub(crate) fn validate_theme(theme: &ThemeDefinition) -> Result<()> {
    if !is_valid_id(&theme.id) {
        return Err(IskeleError::Theme(
            "theme id must be 1-64 ASCII characters, start with a letter or digit, \
             and otherwise use only letters, digits, '-', '_' or '.'"
                .to_owned(),
        ));
    }
    if !is_valid_name(&theme.name) {
        return Err(IskeleError::Theme(
            "theme name must be 1-128 characters without control characters".to_owned(),
        ));
    }
    for (field, color) in palette_colors(&theme.palette) {
        require_color(field, color)?;
    }
    require_color(
        "tokens.specular_highlight",
        &theme.tokens.specular_highlight,
    )?;
    require_length(
        "tokens.border_width_px",
        theme.tokens.border_width_px,
        MAX_BORDER_WIDTH_PX,
    )?;
    require_length(
        "tokens.corner_radius_px",
        theme.tokens.corner_radius_px,
        MAX_CORNER_RADIUS_PX,
    )?;
    if let Some(font) = theme.tokens.font_family.as_deref() {
        if !is_valid_font_family(font) {
            return Err(IskeleError::Theme(
                "font_family must be 1-64 ASCII letters, digits, spaces, '-' or '_'".to_owned(),
            ));
        }
    }
    Ok(())
}

const MAX_BORDER_WIDTH_PX: f64 = 32.0;
const MAX_CORNER_RADIUS_PX: f64 = 256.0;

fn palette_colors(palette: &ThemePalette) -> [(&str, &str); 11] {
    [
        ("palette.dock_bg", palette.dock_bg.as_str()),
        ("palette.dock_border", palette.dock_border.as_str()),
        ("palette.dock_shadow", palette.dock_shadow.as_str()),
        ("palette.flyout_bg", palette.flyout_bg.as_str()),
        ("palette.flyout_border", palette.flyout_border.as_str()),
        ("palette.text_primary", palette.text_primary.as_str()),
        ("palette.text_secondary", palette.text_secondary.as_str()),
        ("palette.accent", palette.accent.as_str()),
        (
            "palette.indicator_active",
            palette.indicator_active.as_str(),
        ),
        (
            "palette.indicator_running",
            palette.indicator_running.as_str(),
        ),
        ("palette.urgent", palette.urgent.as_str()),
    ]
}

fn require_color(field: &str, value: &str) -> Result<()> {
    if is_valid_css_color(value) {
        Ok(())
    } else {
        Err(IskeleError::Theme(format!("invalid CSS color for {field}")))
    }
}

fn require_length(field: &str, value: f64, max: f64) -> Result<()> {
    if value.is_finite() && (0.0..=max).contains(&value) {
        Ok(())
    } else {
        Err(IskeleError::Theme(format!(
            "{field} must be a finite length in 0.0..={max}"
        )))
    }
}

pub(crate) fn is_valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (1..=64).contains(&id.len())
        && first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn is_valid_name(name: &str) -> bool {
    let count = name.chars().count();
    (1..=128).contains(&count)
        && name.chars().any(|c| c != ' ')
        && name
            .chars()
            .all(|c| c == ' ' || (!c.is_control() && !c.is_whitespace()))
        && !name.contains(['{', '}', ';', '\\'])
}

pub(crate) fn is_valid_font_family(family: &str) -> bool {
    let count = family.chars().count();
    (1..=64).contains(&count)
        && family.chars().any(|c| c != ' ')
        && family
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_')
}

pub(crate) fn is_valid_css_color(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.len() <= 80
        && (is_hex_color(value) || is_rgb_color(value) || is_named_color(value))
}

fn is_hex_color(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('#') else {
        return false;
    };
    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_rgb_color(value: &str) -> bool {
    let (with_alpha, rest) = if let Some(rest) = strip_ascii_prefix(value, "rgba(") {
        (true, rest)
    } else if let Some(rest) = strip_ascii_prefix(value, "rgb(") {
        (false, rest)
    } else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(')') else {
        return false;
    };
    if inner.contains(['(', ')']) {
        return false;
    }
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if with_alpha {
        parts.len() == 4
            && parts[..3].iter().copied().all(is_rgb_channel)
            && is_alpha_component(parts[3])
    } else {
        parts.len() == 3 && parts.iter().copied().all(is_rgb_channel)
    }
}

fn is_rgb_channel(raw: &str) -> bool {
    if let Some(percent) = raw.strip_suffix('%') {
        parse_plain_number(percent).is_some_and(|value| (0.0..=100.0).contains(&value))
    } else {
        parse_plain_number(raw).is_some_and(|value| (0.0..=255.0).contains(&value))
    }
}

fn is_alpha_component(raw: &str) -> bool {
    if let Some(percent) = raw.strip_suffix('%') {
        parse_plain_number(percent).is_some_and(|value| (0.0..=100.0).contains(&value))
    } else {
        parse_plain_number(raw).is_some_and(|value| (0.0..=1.0).contains(&value))
    }
}

fn parse_plain_number(raw: &str) -> Option<f64> {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|byte| !byte.is_ascii_digit() && byte != b'.')
    {
        return None;
    }
    if raw.matches('.').count() > 1 {
        return None;
    }
    let value = raw.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn is_named_color(value: &str) -> bool {
    const NAMES: &[&str] = &[
        "transparent",
        "black",
        "white",
        "silver",
        "gray",
        "grey",
        "maroon",
        "red",
        "purple",
        "fuchsia",
        "green",
        "lime",
        "olive",
        "yellow",
        "navy",
        "blue",
        "teal",
        "aqua",
        "orange",
    ];
    NAMES.iter().any(|name| value.eq_ignore_ascii_case(name))
}

fn strip_ascii_prefix<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    if value.len() >= prefix.len()
        && value.is_char_boundary(prefix.len())
        && value[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&value[prefix.len()..])
    } else {
        None
    }
}

fn extension_is(path: &Path, expected: &str) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

fn io_at(path: &Path, source: std::io::Error) -> IskeleError {
    IskeleError::Io {
        path: Some(path.to_path_buf()),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_gtk_color_syntax() {
        assert!(is_valid_css_color("#abc"));
        assert!(is_valid_css_color("#abcd"));
        assert!(is_valid_css_color("#a1b2c3"));
        assert!(is_valid_css_color("#a1b2c3d4"));
        assert!(is_valid_css_color("rgba(255, 255, 255, 0.16)"));
        assert!(is_valid_css_color("rgb(10, 20, 30)"));
        assert!(is_valid_css_color("rgb(100%, 0%, 50%)"));
        assert!(is_valid_css_color("rgba(0, 0, 0, 40%)"));
        assert!(is_valid_css_color("white"));
        assert!(is_valid_css_color("  #fff  "));
    }

    #[test]
    fn rejects_colors_gtk414_would_not_accept() {
        assert!(!is_valid_css_color(""));
        assert!(!is_valid_css_color("banana"));
        assert!(!is_valid_css_color("#gg0000"));
        assert!(!is_valid_css_color("#abcd123"));
        assert!(!is_valid_css_color("rgb(256, 0, 0)"));
        assert!(!is_valid_css_color("rgba(255, 0, 0, 2)"));
        assert!(!is_valid_css_color("rgb(255 0 0)"));
        assert!(!is_valid_css_color("color-mix(in srgb, red, blue)"));
    }

    #[test]
    fn font_family_and_id_rules() {
        assert!(is_valid_id("rose-glass"));
        assert!(is_valid_id("1theme"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("-bad"));
        assert!(!is_valid_id("bad id"));
        assert!(is_valid_font_family("Cantarell"));
        assert!(is_valid_font_family("Noto Sans"));
        assert!(!is_valid_font_family(""));
        assert!(!is_valid_font_family("Cantarell; evil"));
        assert!(!is_valid_font_family("Font \"Quoted\""));
    }
}
