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
    background-color: rgba(10, 132, 255, 0.22);
    border-color: rgba(10, 132, 255, 0.78);
    color: #0a84ff;
}

.iskele-toggle-amber {
    background-color: rgba(217, 119, 6, 0.20);
    border-color: rgba(217, 119, 6, 0.76);
    color: #d97706;
}

.iskele-toggle-green {
    background-color: rgba(22, 163, 74, 0.20);
    border-color: rgba(22, 163, 74, 0.76);
    color: #16a34a;
}

.iskele-toggle-purple {
    background-color: rgba(147, 51, 234, 0.20);
    border-color: rgba(147, 51, 234, 0.74);
    color: #9333ea;
}

.iskele-toggle-red {
    background-color: rgba(220, 38, 38, 0.22);
    border-color: rgba(220, 38, 38, 0.78);
    color: #dc2626;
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

.iskele-flyout entry {
    background-color: @iskele_card_bg;
    color: @iskele_text_primary;
    border: 1px solid @iskele_card_border;
    border-radius: 8px;
    min-height: 28px;
    padding: 2px 8px;
}
";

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
