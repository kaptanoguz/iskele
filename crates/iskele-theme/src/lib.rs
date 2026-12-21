//! Built-in themes, design tokens, and dynamic GTK 4.14 CSS for İskele.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). Implements
//! [`iskele_core::ThemeProvider`].
//!
//! Built-in themes: `midnight-glass`, `frosted-light`, `mint-graphite`,
//! `nordic-slate`, `solar-amber`, and `oled-obsidian`. Custom themes are TOML
//! or JSON files in [`user_themes_dir`].

mod builtins;
mod css;
mod loader;

pub use builtins::BUILTIN_THEME_IDS;
pub use loader::user_themes_dir;

use iskele_core::{AppearanceConfig, Result, ThemeDefinition, ThemeProvider};
use std::path::Path;

/// Default theme provider: six built-in themes, custom theme files, and GTK 4.14 CSS.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultThemeProvider;

impl ThemeProvider for DefaultThemeProvider {
    fn builtin_themes(&self) -> Vec<ThemeDefinition> {
        builtins::builtin_themes()
    }

    fn get_theme(&self, id: &str) -> Option<ThemeDefinition> {
        self.builtin_themes()
            .into_iter()
            .find(|theme| theme.id == id)
    }

    fn load_custom_theme(&self, path: &Path) -> Result<ThemeDefinition> {
        loader::load_custom_theme(path)
    }

    fn generate_gtk_css(&self, theme: &ThemeDefinition, appearance: &AppearanceConfig) -> String {
        css::generate_gtk_css(theme, appearance)
    }
}

impl DefaultThemeProvider {
    /// Loads every `.toml` and `.json` theme directly inside `dir`.
    ///
    /// # Errors
    ///
    /// Returns an error when `dir` is missing, when a theme file is malformed,
    /// or when two files share a theme id.
    pub fn load_themes_from_dir(&self, dir: &Path) -> Result<Vec<ThemeDefinition>> {
        // Stateless provider; `&self` matches `ThemeProvider::load_custom_theme`.
        let _ = self;
        loader::load_themes_from_dir(dir)
    }

    /// Loads themes from [`user_themes_dir`].
    ///
    /// A missing user directory is an empty list.
    ///
    /// # Errors
    ///
    /// Returns an error when the directory exists but a theme file in it is
    /// malformed or repeats an id.
    pub fn load_user_themes(&self) -> Result<Vec<ThemeDefinition>> {
        // Stateless provider; `&self` matches `ThemeProvider::load_custom_theme`.
        let _ = self;
        loader::load_user_themes()
    }
}

#[cfg(test)]
mod support {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos();
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "iskele-theme-{label}-{}-{nanos}-{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("create temp theme dir");
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn write_file(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write theme fixture");
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iskele_core::{GlassMode, IskeleError};
    use std::collections::BTreeSet;

    const ROSE_TOML: &str = r##"
id = "rose-glass"
name = "Rose Glass"
is_dark = true

[palette]
dock_bg = "#2a1218"
dock_border = "rgba(255, 255, 255, 0.18)"
dock_shadow = "rgba(40, 0, 12, 0.45)"
flyout_bg = "#3a1820"
flyout_border = "rgba(255, 220, 230, 0.16)"
text_primary = "#fff5f7"
text_secondary = "#e2b8c2"
accent = "#ff7a9c"
indicator_active = "#ffffff"
indicator_running = "#ffb3c7"
urgent = "#ff4d4d"

[tokens]
border_width_px = 1.5
corner_radius_px = 19.0
specular_highlight = "rgba(255, 220, 230, 0.34)"
font_family = "Cantarell"
"##;

    const ROSE_JSON: &str = r##"{
  "id": "rose-glass",
  "name": "Rose Glass",
  "is_dark": true,
  "palette": {
    "dock_bg": "#2a1218",
    "dock_border": "rgba(255, 255, 255, 0.18)",
    "dock_shadow": "rgba(40, 0, 12, 0.45)",
    "flyout_bg": "#3a1820",
    "flyout_border": "rgba(255, 220, 230, 0.16)",
    "text_primary": "#fff5f7",
    "text_secondary": "#e2b8c2",
    "accent": "#ff7a9c",
    "indicator_active": "#ffffff",
    "indicator_running": "#ffb3c7",
    "urgent": "#ff4d4d"
  },
  "tokens": {
    "border_width_px": 1.5,
    "corner_radius_px": 19.0,
    "specular_highlight": "rgba(255, 220, 230, 0.34)",
    "font_family": "Cantarell"
  }
}
"##;

    const SELECTORS: &[&str] = &[
        ".iskele-dock {",
        ".iskele-slot {",
        ".iskele-slot:hover {",
        ".iskele-slot.urgent {",
        ".iskele-indicator-active {",
        ".iskele-indicator-running {",
        ".iskele-indicator-urgent {",
        ".iskele-flyout {",
        ".iskele-top-strip {",
        ".iskele-island {",
    ];

    const FORBIDDEN_CSS: &[&str] = &[
        "backdrop-filter",
        "color-mix(",
        "light-dark(",
        "oklch(",
        "oklab(",
        "@starting-style",
        "filter:",
        "transform:",
        "aspect-ratio",
        "color(srgb",
    ];

    fn css_rule<'a>(css: &'a str, selector: &str) -> &'a str {
        let header = format!("{selector} {{");
        let start = css
            .find(&header)
            .unwrap_or_else(|| panic!("missing selector {selector}"));
        let rest = &css[start..];
        let end = rest
            .find("\n}")
            .unwrap_or_else(|| panic!("unclosed selector {selector}"));
        &rest[..=end + 1]
    }

    #[test]
    fn six_builtin_themes_cover_light_and_dark() {
        let provider = DefaultThemeProvider;
        let themes = provider.builtin_themes();
        assert_eq!(themes.len(), BUILTIN_THEME_IDS.len());
        assert_eq!(themes.len(), 6);

        let mut dock_colors = BTreeSet::new();
        let mut names = BTreeSet::new();
        for (theme, expected_id) in themes.iter().zip(BUILTIN_THEME_IDS) {
            assert_eq!(theme.id, expected_id);
            assert_ne!(theme.name, "");
            assert!(names.insert(theme.name.clone()), "duplicate name");
            assert!(
                dock_colors.insert(theme.palette.dock_bg.clone()),
                "duplicate dock background"
            );
            let loaded = provider.get_theme(expected_id).expect("builtin lookup");
            assert_eq!(loaded.id, expected_id);
        }

        let by_id = |id: &str| themes.iter().find(|theme| theme.id == id).expect(id);
        assert!(by_id("midnight-glass").is_dark);
        assert!(!by_id("frosted-light").is_dark);
        assert!(by_id("mint-graphite").is_dark);
        assert!(by_id("nordic-slate").is_dark);
        assert!(!by_id("solar-amber").is_dark);
        assert!(by_id("oled-obsidian").is_dark);

        assert!(provider.get_theme("missing-theme").is_none());
        assert!(provider.get_theme("Midnight-Glass").is_none());
        assert_eq!(AppearanceConfig::default().theme_id, "midnight-glass");
    }

    #[test]
    fn builtin_themes_round_trip_through_json_validation() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("builtins-json");
        for theme in provider.builtin_themes() {
            let json = serde_json::to_string(&theme).expect("serialize builtin");
            let id = &theme.id;
            let path = support::write_file(dir.path(), &format!("{id}.json"), &json);
            let loaded = provider.load_custom_theme(&path).expect("reload builtin");
            assert_eq!(loaded, theme);
        }
    }

    #[test]
    fn loads_matching_toml_and_json_themes() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("rose");
        let toml_path = support::write_file(dir.path(), "rose.toml", ROSE_TOML);
        let json_path = support::write_file(dir.path(), "rose.json", ROSE_JSON);
        let from_toml = provider.load_custom_theme(&toml_path).expect("load toml");
        let from_json = provider.load_custom_theme(&json_path).expect("load json");
        assert_eq!(from_toml, from_json);
        assert_eq!(from_toml.id, "rose-glass");
        assert_eq!(from_toml.name, "Rose Glass");
        assert!(from_toml.is_dark);
        assert_eq!(from_toml.palette.accent, "#ff7a9c");
        assert_eq!(from_toml.tokens.font_family.as_deref(), Some("Cantarell"));
    }

    #[test]
    fn omitted_font_family_defaults_to_none() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("plain-font");
        let toml_body = ROSE_TOML.replace("font_family = \"Cantarell\"\n", "");
        let toml_path = support::write_file(dir.path(), "plain.toml", &toml_body);
        let loaded = provider.load_custom_theme(&toml_path).expect("toml");
        assert_eq!(loaded.tokens.font_family, None);

        let json_body =
            ROSE_JSON.replace("\"font_family\": \"Cantarell\"", "\"font_family\": null");
        let json_path = support::write_file(dir.path(), "plain.json", &json_body);
        let loaded = provider.load_custom_theme(&json_path).expect("json null");
        assert_eq!(loaded.tokens.font_family, None);

        let json_body = ROSE_JSON.replace(",\n    \"font_family\": \"Cantarell\"", "");
        let json_path = support::write_file(dir.path(), "missing.json", &json_body);
        let loaded = provider
            .load_custom_theme(&json_path)
            .expect("json missing font");
        assert_eq!(loaded.tokens.font_family, None);
    }

    #[test]
    fn trims_id_and_colors() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("trim");
        let body = ROSE_TOML
            .replace("id = \"rose-glass\"", "id = \"  rose-glass  \"")
            .replace("accent = \"#ff7a9c\"", "accent = \"  #ff7a9c  \"");
        let path = support::write_file(dir.path(), "trim.toml", &body);
        let loaded = provider.load_custom_theme(&path).expect("trimmed theme");
        assert_eq!(loaded.id, "rose-glass");
        assert_eq!(loaded.palette.accent, "#ff7a9c");
    }

    #[test]
    fn rejects_malformed_and_invalid_theme_files() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("bad");

        let broken_toml = support::write_file(dir.path(), "broken.toml", "id = [\n");
        let err = provider
            .load_custom_theme(&broken_toml)
            .expect_err("malformed toml");
        assert!(err.to_string().contains("TOML"), "{err}");

        let broken_json = support::write_file(dir.path(), "broken.json", "{");
        let err = provider
            .load_custom_theme(&broken_json)
            .expect_err("malformed json");
        assert!(err.to_string().contains("JSON"), "{err}");

        let missing_field = ROSE_TOML.replace("urgent = \"#ff4d4d\"\n", "");
        let path = support::write_file(dir.path(), "missing.toml", &missing_field);
        let err = provider
            .load_custom_theme(&path)
            .expect_err("missing urgent");
        assert!(err.to_string().contains("urgent"), "{err}");

        let bad_color = ROSE_TOML.replace("accent = \"#ff7a9c\"", "accent = \"banana\"");
        let path = support::write_file(dir.path(), "color.toml", &bad_color);
        let err = provider.load_custom_theme(&path).expect_err("bad color");
        assert!(err.to_string().contains("palette.accent"), "{err}");

        let negative = ROSE_TOML.replace("corner_radius_px = 19.0", "corner_radius_px = -4");
        let path = support::write_file(dir.path(), "radius.toml", &negative);
        let err = provider
            .load_custom_theme(&path)
            .expect_err("negative radius");
        assert!(err.to_string().contains("corner_radius_px"), "{err}");

        let unknown = ROSE_TOML.replace(
            "accent = \"#ff7a9c\"\n",
            "accent = \"#ff7a9c\"\nextra = \"#fff\"\n",
        );
        let path = support::write_file(dir.path(), "unknown.toml", &unknown);
        let err = provider
            .load_custom_theme(&path)
            .expect_err("unknown field");
        assert!(err.to_string().contains("extra"), "{err}");

        let empty_id = ROSE_TOML.replace("id = \"rose-glass\"", "id = \"  \"");
        let path = support::write_file(dir.path(), "empty-id.toml", &empty_id);
        assert!(provider.load_custom_theme(&path).is_err());

        let bad_font =
            ROSE_TOML.replace("font_family = \"Cantarell\"", "font_family = \"Bad;Font\"");
        let path = support::write_file(dir.path(), "font.toml", &bad_font);
        let err = provider.load_custom_theme(&path).expect_err("bad font");
        assert!(err.to_string().contains("font_family"), "{err}");

        let text_path = support::write_file(dir.path(), "theme.txt", ROSE_TOML);
        let err = provider
            .load_custom_theme(&text_path)
            .expect_err("extension");
        assert!(
            err.to_string().contains("unsupported theme format"),
            "{err}"
        );

        let missing = dir.path().join("nope.toml");
        let err = provider
            .load_custom_theme(&missing)
            .expect_err("missing file");
        assert!(matches!(err, IskeleError::Io { .. }), "{err}");

        let err = provider
            .load_custom_theme(dir.path())
            .expect_err("directory");
        assert!(err.to_string().contains("not a file"), "{err}");
    }

    #[test]
    fn loads_a_theme_directory_in_sorted_order() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("catalog");
        let amber = ROSE_JSON
            .replace("rose-glass", "amber-custom")
            .replace("Rose Glass", "Amber Custom");
        support::write_file(dir.path(), "m.toml", ROSE_TOML);
        support::write_file(dir.path(), "a.JSON", &amber);
        support::write_file(dir.path(), "notes.txt", "not a theme");
        support::write_file(dir.path(), ".secret.json", ROSE_JSON);
        std::fs::create_dir(dir.path().join("nested")).expect("nested dir");
        support::write_file(&dir.path().join("nested"), "hidden.toml", ROSE_TOML);

        let themes = provider.load_themes_from_dir(dir.path()).expect("catalog");
        assert_eq!(
            themes
                .iter()
                .map(|theme| theme.id.as_str())
                .collect::<Vec<_>>(),
            vec!["amber-custom", "rose-glass"]
        );

        let missing = dir.path().join("does-not-exist");
        let err = provider
            .load_themes_from_dir(&missing)
            .expect_err("missing dir");
        assert!(matches!(err, IskeleError::Io { .. }), "{err}");
    }

    #[test]
    fn rejects_duplicate_theme_ids_in_a_directory() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("dupes");
        support::write_file(dir.path(), "a.toml", ROSE_TOML);
        support::write_file(dir.path(), "b.json", ROSE_JSON);
        let err = provider
            .load_themes_from_dir(dir.path())
            .expect_err("duplicate");
        assert!(err.to_string().contains("duplicate theme id"), "{err}");
        assert!(err.to_string().contains("rose-glass"), "{err}");
    }

    #[test]
    fn user_themes_dir_is_under_the_iskele_config_directory() {
        let dir = user_themes_dir();
        assert!(dir.ends_with(Path::new("iskele").join("themes")));
    }

    #[test]
    fn css_covers_dock_surfaces_with_gtk414_syntax() {
        let provider = DefaultThemeProvider;
        for theme in provider.builtin_themes() {
            for mode in [GlassMode::Glass, GlassMode::SemiMatte, GlassMode::Matte] {
                let appearance = AppearanceConfig {
                    glass_mode: mode,
                    ..AppearanceConfig::default()
                };
                let css = provider.generate_gtk_css(&theme, &appearance);
                for selector in SELECTORS {
                    assert!(css.contains(selector), "{} missing {selector}", theme.id);
                }
                for token in FORBIDDEN_CSS {
                    assert!(
                        !css.contains(token),
                        "{} contains unsupported {token}",
                        theme.id
                    );
                }
                assert!(css.contains(&format!(
                    "@define-color iskele_accent {};",
                    theme.palette.accent
                )));
                assert!(css.contains(&format!(
                    "@define-color iskele_urgent {};",
                    theme.palette.urgent
                )));
                assert!(css.contains(&format!(
                    "@define-color iskele_indicator_active {};",
                    theme.palette.indicator_active
                )));
                assert!(css.contains(&format!(
                    "@define-color iskele_indicator_running {};",
                    theme.palette.indicator_running
                )));
                assert!(css.contains(&format!(
                    "@define-color iskele_specular {};",
                    theme.tokens.specular_highlight
                )));
                assert!(!css.contains("font-family"));
                assert!(css.contains("syntax: gtk-4.14"));
            }
        }
    }

    #[test]
    fn css_reflects_opacity() {
        let provider = DefaultThemeProvider;
        let theme = provider
            .get_theme("midnight-glass")
            .expect("midnight-glass");
        let low = provider.generate_gtk_css(
            &theme,
            &AppearanceConfig {
                opacity: 0.25,
                glass_mode: GlassMode::SemiMatte,
                ..AppearanceConfig::default()
            },
        );
        let high = provider.generate_gtk_css(
            &theme,
            &AppearanceConfig {
                opacity: 0.9,
                glass_mode: GlassMode::SemiMatte,
                ..AppearanceConfig::default()
            },
        );
        assert!(low.contains("alpha(@iskele_dock_bg, 0.25)"));
        assert!(high.contains("alpha(@iskele_dock_bg, 0.90)"));
        assert_ne!(low, high);

        let clamped = provider.generate_gtk_css(
            &theme,
            &AppearanceConfig {
                opacity: 4.0,
                glass_mode: GlassMode::SemiMatte,
                ..AppearanceConfig::default()
            },
        );
        assert!(clamped.contains("alpha(@iskele_dock_bg, 1.00)"));

        let invalid = provider.generate_gtk_css(
            &theme,
            &AppearanceConfig {
                opacity: f64::NAN,
                glass_mode: GlassMode::SemiMatte,
                ..AppearanceConfig::default()
            },
        );
        assert!(invalid.contains("alpha(@iskele_dock_bg, 0.78)"));
    }

    #[test]
    fn css_reflects_glass_mode() {
        let provider = DefaultThemeProvider;
        let theme = provider
            .get_theme("midnight-glass")
            .expect("midnight-glass");
        let appearance = |mode| AppearanceConfig {
            opacity: 0.5,
            glass_mode: mode,
            ..AppearanceConfig::default()
        };
        let glass = provider.generate_gtk_css(&theme, &appearance(GlassMode::Glass));
        let semi = provider.generate_gtk_css(&theme, &appearance(GlassMode::SemiMatte));
        let matte = provider.generate_gtk_css(&theme, &appearance(GlassMode::Matte));
        assert_ne!(glass, semi);
        assert_ne!(semi, matte);
        assert_ne!(glass, matte);

        assert!(glass.contains("glass-mode: glass"));
        let glass_dock = css_rule(&glass, ".iskele-dock");
        assert!(glass_dock.contains("border-color: @iskele_specular;"));
        assert!(glass_dock.contains("linear-gradient(to bottom, @iskele_specular, transparent);"));
        assert!(!glass_dock.contains("background-image: none;"));
        assert!(glass.contains("alpha(@iskele_dock_bg, 0.25)"));

        assert!(semi.contains("glass-mode: semi-matte"));
        let semi_dock = css_rule(&semi, ".iskele-dock");
        assert!(semi_dock.contains("border-color: @iskele_dock_border;"));
        assert!(
            semi_dock.contains(
                "linear-gradient(to bottom, alpha(@iskele_specular, 0.30), transparent);"
            )
        );
        assert!(semi.contains("alpha(@iskele_dock_bg, 0.50)"));

        assert!(matte.contains("glass-mode: matte"));
        let matte_dock = css_rule(&matte, ".iskele-dock");
        assert!(matte_dock.contains("background-image: none;"));
        assert!(matte_dock.contains("border-color: @iskele_dock_border;"));
        assert!(matte.contains("alpha(@iskele_dock_bg, 1.00)"));

        let glass_flyout = css_rule(&glass, ".iskele-flyout");
        assert!(glass_flyout.contains("border-color: alpha(@iskele_specular, 0.65);"));
        assert!(
            glass_flyout.contains(
                "linear-gradient(to bottom, alpha(@iskele_specular, 0.24), transparent);"
            )
        );
        let semi_flyout = css_rule(&semi, ".iskele-flyout");
        assert!(semi_flyout.contains("border-color: @iskele_dock_border;"));
        assert!(
            semi_flyout.contains(
                "linear-gradient(to bottom, alpha(@iskele_specular, 0.14), transparent);"
            )
        );
        let matte_flyout = css_rule(&matte, ".iskele-flyout");
        assert!(matte_flyout.contains("background-image: none;"));
        assert!(matte.contains("alpha(@iskele_flyout_bg, 1.00)"));
    }

    #[test]
    fn css_reflects_theme_corner_radius_and_border_width() {
        let provider = DefaultThemeProvider;
        let mut theme = provider
            .get_theme("midnight-glass")
            .expect("midnight-glass");
        let appearance = AppearanceConfig::default();
        let baseline = provider.generate_gtk_css(&theme, &appearance);
        assert!(css_rule(&baseline, ".iskele-dock").contains("border-radius: 20px;"));

        theme.tokens.corner_radius_px = 33.5;
        theme.tokens.border_width_px = 2.5;
        let updated = provider.generate_gtk_css(&theme, &appearance);
        let dock = css_rule(&updated, ".iskele-dock");
        assert!(dock.contains("border-radius: 33.5px;"));
        assert!(dock.contains("border-width: 2.5px;"));
        assert!(!dock.contains("border-radius: 20px;"));
        assert_ne!(baseline, updated);

        theme.tokens.corner_radius_px = f64::NAN;
        let fallback = provider.generate_gtk_css(&theme, &appearance);
        assert!(css_rule(&fallback, ".iskele-dock").contains("border-radius: 20px;"));
    }

    #[test]
    fn custom_theme_css_uses_file_tokens() {
        let provider = DefaultThemeProvider;
        let dir = support::TempDir::new("rose-css");
        let path = support::write_file(dir.path(), "Rose.TOML", ROSE_TOML);
        let theme = provider.load_custom_theme(&path).expect("rose");
        let css = provider.generate_gtk_css(
            &theme,
            &AppearanceConfig {
                opacity: 0.4,
                glass_mode: GlassMode::SemiMatte,
                ..AppearanceConfig::default()
            },
        );
        assert!(css.contains("id: rose-glass"));
        assert!(css.contains("appearance: dark"));
        assert!(css.contains("@define-color iskele_accent #ff7a9c;"));
        assert!(css.contains("alpha(@iskele_dock_bg, 0.40)"));
        assert!(css_rule(&css, ".iskele-dock").contains("border-radius: 19px;"));
        assert!(css.contains("border-width: 1.5px;"));
        assert!(css.contains("font-family: \"Cantarell\", sans-serif;"));
        assert!(css_rule(&css, ".iskele-slot.urgent").contains("alpha(@iskele_urgent, 0.22)"));
        assert!(css_rule(&css, ".iskele-indicator-running").contains("@iskele_indicator_running"));
    }

    #[test]
    fn css_does_not_inject_invalid_color_strings() {
        let provider = DefaultThemeProvider;
        let mut theme = provider.get_theme("frosted-light").expect("frosted-light");
        theme.palette.accent =
            "red; } .iskele-dock { background-image: url(http://evil)".to_owned();
        theme.id = "*/ not-an-id".to_owned();
        let css = provider.generate_gtk_css(&theme, &AppearanceConfig::default());
        assert!(!css.contains("red;"));
        assert!(!css.contains("url("));
        assert!(css.contains("@define-color iskele_accent #4da3ff;"));
        assert!(css.contains("id: custom;"));
        assert!(css.contains("appearance: light"));
    }
}
