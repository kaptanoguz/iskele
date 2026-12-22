//! Runtime GTK 4.14 stylesheet application from [`iskele_theme`].

use gtk4::gdk;
use iskele_core::{AppearanceConfig, ThemeDefinition, ThemeProvider};
use iskele_theme::DefaultThemeProvider;

const EXTRA_SHELL_CSS: &str = r"
window.iskele-window {
    background: transparent;
    background-color: transparent;
    box-shadow: none;
}

window.iskele-hover-window {
    background: transparent;
    background-color: transparent;
}

.iskele-hover-panel {
    background-color: alpha(@iskele_dock_bg, 0.82);
    border: 1px solid alpha(@iskele_text_primary, 0.16);
    border-radius: 16px 16px 10px 10px;
    box-shadow: 0 10px 28px alpha(#000000, 0.38);
}

.iskele-hover-pill {
    border-radius: 999px;
    padding: 2px 6px;
}

.iskele-hover-row {
    padding: 4px 2px;
}

.iskele-hover-size-hot {
    color: #ff6b6b;
    font-weight: 700;
    font-size: 12px;
}

.iskele-hover-check {
    color: #3ddc84;
}

.iskele-hover-empty:hover {
    background-color: #e23b3b;
    color: #ffffff;
}

.iskele-hover-summary {
    color: @iskele_text_secondary;
    font-size: 12px;
}

.iskele-hover-preview {
    padding: 4px;
}

.iskele-dock-overlay {
    padding: 0;
}

.iskele-chip {
    background-color: alpha(@iskele_text_primary, 0.08);
    border: none;
    border-radius: 10px;
    padding: 4px 9px;
    color: @iskele_text_primary;
    font-size: 12px;
    box-shadow: none;
}

.iskele-chip:hover {
    background-color: alpha(@iskele_accent, 0.22);
}

.iskele-chip-accent {
    color: @iskele_accent;
    font-weight: 600;
}

.iskele-preview-card {
    background-color: alpha(@iskele_dock_bg, 0.55);
    border: 1px solid @iskele_flyout_border;
    border-radius: 10px;
    padding: 6px;
}

.iskele-preview-card:hover {
    border-color: @iskele_accent;
}

.iskele-flyout-title {
    font-weight: 700;
    font-size: 13px;
    color: @iskele_text_primary;
}

.iskele-flyout-muted {
    font-size: 11px;
    color: @iskele_text_secondary;
}

.iskele-wave-bar {
    background-color: @iskele_accent;
    border-radius: 2px;
    min-width: 3px;
}

/* CoolDock-inspired modular widget cards */
.iskele-wcard {
    background-color: @iskele_card_bg;
    border: 1px solid @iskele_card_border;
    border-radius: 11px;
    padding: 3px 6px;
    min-height: 32px;
    color: @iskele_text_primary;
    box-shadow: none;
}

.iskele-wcard:hover {
    border-color: alpha(@iskele_accent, 0.55);
}

.iskele-wcard-flat {
    background: transparent;
    background-color: transparent;
    border: none;
    padding: 0;
    box-shadow: none;
    min-height: 0;
    min-width: 0;
    color: @iskele_text_primary;
}

.iskele-wcard-flat:hover {
    background: transparent;
    background-color: transparent;
    box-shadow: none;
}

.iskele-wcard-title {
    font-weight: 700;
    font-size: 11px;
    color: @iskele_text_primary;
}

.iskele-wcard-big {
    font-weight: 800;
    font-size: 13px;
    color: @iskele_text_primary;
}

.iskele-wcard-sub {
    font-size: 9px;
    color: @iskele_text_secondary;
}

.iskele-wcard-mono {
    font-family: monospace;
    font-weight: 700;
    font-size: 12px;
    color: @iskele_text_primary;
}

.iskele-pill-btn {
    border-radius: 999px;
    min-width: 22px;
    min-height: 22px;
    padding: 0;
    background-color: alpha(@iskele_text_primary, 0.10);
    border: 1px solid alpha(@iskele_text_primary, 0.12);
    color: @iskele_text_primary;
    box-shadow: none;
}

.iskele-pill-btn:hover {
    background-color: alpha(@iskele_text_primary, 0.20);
}

.iskele-toggle-blue {
    background-color: alpha(@iskele_accent, 0.22);
    border-color: alpha(@iskele_accent, 0.78);
    color: @iskele_accent;
}

.iskele-toggle-amber {
    background-color: alpha(@iskele_accent, 0.16);
    border-color: alpha(@iskele_accent, 0.56);
    color: @iskele_text_primary;
}

.iskele-toggle-green {
    background-color: alpha(@iskele_indicator_running, 0.20);
    border-color: alpha(@iskele_indicator_running, 0.68);
    color: @iskele_indicator_running;
}

.iskele-toggle-purple {
    background-color: alpha(@iskele_indicator_running, 0.16);
    border-color: alpha(@iskele_indicator_running, 0.58);
    color: @iskele_text_primary;
}

.iskele-toggle-red {
    background-color: alpha(@iskele_urgent, 0.22);
    border-color: alpha(@iskele_urgent, 0.78);
    color: @iskele_urgent;
}

.iskele-menu-seg {
    border-radius: 8px;
    padding: 4px 8px;
    font-size: 11px;
    font-weight: 600;
    background-color: alpha(@iskele_text_primary, 0.08);
    border: 1px solid alpha(@iskele_text_primary, 0.12);
    color: @iskele_text_primary;
    box-shadow: none;
}

.iskele-menu-seg:hover {
    background-color: alpha(@iskele_accent, 0.18);
}

.iskele-menu-seg-active {
    background-color: alpha(@iskele_accent, 0.28);
    border-color: @iskele_accent;
    color: @iskele_text_primary;
}

.iskele-swatch-btn {
    border-radius: 999px;
    min-width: 26px;
    min-height: 26px;
    padding: 2px;
    background: transparent;
    border: 2px solid transparent;
    box-shadow: none;
}

.iskele-swatch-btn-active {
    border-color: @iskele_accent;
}

.iskele-art-badge {
    background-color: alpha(@iskele_accent, 0.24);
    border-radius: 7px;
    min-width: 30px;
    min-height: 30px;
    color: @iskele_accent;
}

.iskele-keycap {
    font-family: monospace;
    font-weight: 800;
    font-size: 12px;
    color: @iskele_text_primary;
}

/* First-launch setup wizard styles */
.iskele-wizard-card {
    border-radius: 14px;
    background-color: alpha(@theme_fg_color, 0.045);
    border: 2px solid alpha(@theme_fg_color, 0.10);
    padding: 10px;
    box-shadow: none;
}

.iskele-wizard-card:hover {
    border-color: alpha(@iskele_accent, 0.55);
}

.iskele-wizard-card-selected {
    background-color: alpha(@iskele_accent, 0.12);
    border: 2px solid @iskele_accent;
}

.iskele-step-pill {
    border-radius: 999px;
    padding: 4px 12px;
    font-size: 12px;
    font-weight: 600;
    background-color: alpha(@theme_fg_color, 0.07);
    color: alpha(@theme_fg_color, 0.65);
}

.iskele-step-pill-active {
    background-color: @iskele_accent;
    color: #ffffff;
}

.iskele-wizard-section {
    border-radius: 12px;
    background-color: alpha(@theme_fg_color, 0.04);
    border: 1px solid alpha(@theme_fg_color, 0.08);
    padding: 12px;
}

popover.iskele-popover > contents {
    background: transparent;
    border: none;
    box-shadow: none;
    padding: 0;
}

.iskele-dash-card {
    background-color: @iskele_card_bg;
    border: 1px solid @iskele_card_border;
    border-radius: 12px;
    padding: 10px 12px;
}

.iskele-dash-heading {
    font-weight: 700;
    font-size: 11px;
    color: @iskele_text_secondary;
}

.iskele-dash-big {
    font-weight: 800;
    font-size: 22px;
    color: @iskele_text_primary;
}

.iskele-dash-metric {
    font-weight: 700;
    font-size: 12px;
    color: @iskele_text_primary;
}

.iskele-dash-badge {
    border-radius: 999px;
    padding: 2px 8px;
    font-size: 10px;
    font-weight: 700;
    background-color: alpha(@iskele_accent, 0.18);
    color: @iskele_accent;
}

.iskele-flyout button {
    background-image: none;
    background-color: @iskele_card_bg;
    border: 1px solid @iskele_card_border;
    border-radius: 9px;
    color: @iskele_text_primary;
    box-shadow: none;
    padding: 5px 10px;
}

.iskele-flyout button:hover {
    background-color: alpha(@iskele_accent, 0.16);
    border-color: alpha(@iskele_accent, 0.50);
}

.iskele-flyout button:active {
    background-color: alpha(@iskele_accent, 0.26);
}

.iskele-flyout button.flat,
.iskele-flyout button.iskele-menu-row {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 9px;
    padding: 6px 10px;
    color: @iskele_text_primary;
}

.iskele-flyout button.flat:hover,
.iskele-flyout button.iskele-menu-row:hover {
    background-color: alpha(@iskele_text_primary, 0.09);
    border-color: alpha(@iskele_text_primary, 0.08);
}

.iskele-flyout button.suggested-action {
    background-color: @iskele_accent;
    border-color: @iskele_accent;
    color: #ffffff;
    font-weight: 700;
}

.iskele-flyout button.suggested-action:hover {
    background-color: alpha(@iskele_accent, 0.86);
    border-color: @iskele_accent;
}

.iskele-flyout button.destructive-action {
    background-color: alpha(@iskele_urgent, 0.14);
    border-color: alpha(@iskele_urgent, 0.36);
    color: @iskele_urgent;
    font-weight: 600;
}

.iskele-flyout button.destructive-action:hover {
    background-color: alpha(@iskele_urgent, 0.24);
    border-color: alpha(@iskele_urgent, 0.55);
}

.iskele-flyout button.iskele-menu-seg {
    background-color: alpha(@iskele_text_primary, 0.07);
    border: 1px solid alpha(@iskele_text_primary, 0.12);
    border-radius: 8px;
    padding: 4px 8px;
    font-size: 11px;
    font-weight: 600;
}

.iskele-flyout button.iskele-menu-seg-active {
    background-color: alpha(@iskele_accent, 0.26);
    border-color: @iskele_accent;
    color: @iskele_text_primary;
}

.iskele-flyout separator {
    background-color: alpha(@iskele_text_primary, 0.10);
    min-height: 1px;
    margin: 3px 0;
}

.iskele-flyout entry {
    background-image: none;
    background-color: @iskele_card_bg;
    color: @iskele_text_primary;
    border: 1px solid @iskele_card_border;
    border-radius: 9px;
    min-height: 30px;
    padding: 2px 9px;
    box-shadow: none;
}

.iskele-flyout entry:focus-within {
    border-color: @iskele_accent;
}

.iskele-flyout scale trough {
    background-color: alpha(@iskele_text_primary, 0.16);
    border-radius: 999px;
    min-height: 5px;
    border: none;
}

.iskele-flyout scale highlight {
    background-color: @iskele_accent;
    border-radius: 999px;
    border: none;
}

.iskele-flyout scale slider {
    background-image: none;
    background-color: @iskele_text_primary;
    border: 2px solid @iskele_accent;
    border-radius: 999px;
    min-width: 14px;
    min-height: 14px;
    box-shadow: none;
}

.iskele-flyout calendar {
    background-color: transparent;
    color: @iskele_text_primary;
    border: none;
}

.iskele-flyout calendar > header {
    color: @iskele_text_primary;
    border-bottom: 1px solid alpha(@iskele_text_primary, 0.10);
    padding-bottom: 4px;
}

.iskele-flyout calendar > grid > label.day-name {
    color: @iskele_text_secondary;
    font-weight: 700;
}

.iskele-flyout calendar > grid > label.other-month {
    color: alpha(@iskele_text_secondary, 0.42);
}

.iskele-flyout calendar > grid > label:selected {
    background-color: alpha(@iskele_accent, 0.28);
    color: @iskele_text_primary;
    border-radius: 8px;
    font-weight: 700;
}

.iskele-flyout calendar > grid > label.today {
    border: 1px solid @iskele_accent;
    border-radius: 8px;
}

.iskele-flyout scrollbar slider {
    background-color: alpha(@iskele_text_primary, 0.22);
    border-radius: 999px;
    min-width: 5px;
    min-height: 5px;
}

.iskele-flyout button.iskele-fm-row {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 9px;
    padding: 6px 8px;
}

.iskele-flyout button.iskele-fm-row:hover {
    background-color: alpha(@iskele_accent, 0.14);
    border-color: alpha(@iskele_accent, 0.34);
}

.iskele-flyout button.iskele-fm-tile {
    background-color: @iskele_card_bg;
    border: 1px solid @iskele_card_border;
    border-radius: 11px;
    padding: 8px 6px;
}

.iskele-flyout button.iskele-fm-tile:hover {
    background-color: alpha(@iskele_accent, 0.14);
    border-color: alpha(@iskele_accent, 0.50);
}

.iskele-flyout button.iskele-theme-chip {
    background-color: alpha(@iskele_text_primary, 0.05);
    border: 1px solid alpha(@iskele_text_primary, 0.10);
    border-radius: 10px;
    padding: 5px 8px;
}

.iskele-flyout button.iskele-theme-chip:hover {
    background-color: alpha(@iskele_accent, 0.14);
    border-color: alpha(@iskele_accent, 0.45);
}

.iskele-flyout button.iskele-theme-chip-active {
    background-color: alpha(@iskele_accent, 0.22);
    border: 1px solid @iskele_accent;
}
";

/// Resolved RGB palette derived from the active [`ThemeDefinition`] for Cairo rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeCairoColors {
    pub is_dark: bool,
    pub accent: (f64, f64, f64),
    pub secondary: (f64, f64, f64),
    pub urgent: (f64, f64, f64),
    pub text_primary: (f64, f64, f64),
    pub text_secondary: (f64, f64, f64),
}

impl Default for ThemeCairoColors {
    fn default() -> Self {
        Self {
            is_dark: true,
            accent: (0.30, 0.64, 1.0),
            secondary: (0.54, 0.71, 0.97),
            urgent: (1.0, 0.42, 0.42),
            text_primary: (0.95, 0.96, 0.98),
            text_secondary: (0.60, 0.65, 0.71),
        }
    }
}

impl ThemeCairoColors {
    /// Parses the active theme palette into normalized `(r, g, b)` tuples for Cairo.
    pub fn from_theme(theme: &ThemeDefinition) -> Self {
        let p = &theme.palette;
        let (fallback_tp, fallback_ts) = if theme.is_dark {
            ((0.95, 0.96, 0.98), (0.65, 0.70, 0.78))
        } else {
            ((0.11, 0.14, 0.19), (0.36, 0.42, 0.48))
        };
        Self {
            is_dark: theme.is_dark,
            accent: parse_hex_rgb(&p.accent).unwrap_or((0.30, 0.64, 1.0)),
            secondary: parse_hex_rgb(&p.indicator_running).unwrap_or((0.54, 0.71, 0.97)),
            urgent: parse_hex_rgb(&p.urgent).unwrap_or((1.0, 0.42, 0.42)),
            text_primary: parse_hex_rgb(&p.text_primary).unwrap_or(fallback_tp),
            text_secondary: parse_hex_rgb(&p.text_secondary).unwrap_or(fallback_ts),
        }
    }
}

fn parse_hex_rgb(hex: &str) -> Option<(f64, f64, f64)> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() < 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    ))
}

/// Holds the active [`gtk4::CssProvider`] and resolved [`ThemeDefinition`].
pub struct ThemeRuntime {
    provider: gtk4::CssProvider,
    theme: ThemeDefinition,
}

impl ThemeRuntime {
    /// Installs the global CSS provider for `appearance` onto the default display.
    pub fn install(appearance: &AppearanceConfig) -> Self {
        let provider = gtk4::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let mut runtime = Self {
            provider,
            theme: resolve_theme(&appearance.theme_id),
        };
        runtime.apply(appearance);
        runtime
    }

    /// Recomputes and reloads CSS when appearance settings change.
    pub fn apply(&mut self, appearance: &AppearanceConfig) {
        self.theme = resolve_theme(&appearance.theme_id);
        let theme_provider = DefaultThemeProvider;
        let base_css = theme_provider.generate_gtk_css(&self.theme, appearance);
        let full_css = format!("{base_css}\n{EXTRA_SHELL_CSS}");
        self.provider.load_from_string(&full_css);
    }

    pub fn theme(&self) -> &ThemeDefinition {
        &self.theme
    }

    /// Returns the active theme palette normalized for Cairo gauges, sparklines, and graphs.
    pub fn cairo_colors(&self) -> ThemeCairoColors {
        ThemeCairoColors::from_theme(&self.theme)
    }
}

fn resolve_theme(theme_id: &str) -> ThemeDefinition {
    let provider = DefaultThemeProvider;
    if let Some(found) = provider.get_theme(theme_id) {
        return found;
    }
    let custom_dir = iskele_theme::user_themes_dir();
    for ext in ["toml", "json"] {
        let candidate = custom_dir.join(format!("{theme_id}.{ext}"));
        if candidate.exists()
            && let Ok(custom) = provider.load_custom_theme(&candidate)
        {
            return custom;
        }
    }
    provider
        .builtin_themes()
        .into_iter()
        .next()
        .expect("at least one built-in theme exists")
}
