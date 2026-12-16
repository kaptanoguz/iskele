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
    background-color: alpha(@iskele_flyout_bg, 0.45);
    border: 1px solid @iskele_dock_border;
    border-radius: 12px;
    padding: 4px 10px;
    color: @iskele_text_primary;
    font-size: 12px;
}

.iskele-chip:hover {
    background-color: alpha(@iskele_accent, 0.25);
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

popover.iskele-popover > contents {
    background: transparent;
    border: none;
    box-shadow: none;
    padding: 0;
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
