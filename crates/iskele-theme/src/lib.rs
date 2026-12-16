//! Built-in themes, design tokens, and dynamic GTK4 CSS generation for İskele.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). Implements
//! [`iskele_core::ThemeProvider`].

use iskele_core::{
    AppearanceConfig, IskeleError, Result, ThemeDefinition, ThemePalette, ThemeProvider,
    ThemeTokens,
};
use std::path::Path;

/// Default theme provider containing İskele's built-in themes.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultThemeProvider;

impl DefaultThemeProvider {
    fn baseline_dark_theme() -> ThemeDefinition {
        ThemeDefinition {
            id: "midnight-glass".to_owned(),
            name: "Midnight Glass".to_owned(),
            is_dark: true,
            palette: ThemePalette {
                dock_bg: "#141820".to_owned(),
                dock_border: "rgba(255, 255, 255, 0.16)".to_owned(),
                dock_shadow: "rgba(0, 0, 0, 0.48)".to_owned(),
                flyout_bg: "#181d27".to_owned(),
                flyout_border: "rgba(255, 255, 255, 0.14)".to_owned(),
                text_primary: "#f3f6fb".to_owned(),
                text_secondary: "#9aa5b5".to_owned(),
                accent: "#4da3ff".to_owned(),
                indicator_active: "#ffffff".to_owned(),
                indicator_running: "#8ab4f8".to_owned(),
                urgent: "#ff6b6b".to_owned(),
            },
            tokens: ThemeTokens {
                border_width_px: 1.0,
                corner_radius_px: 20.0,
                specular_highlight: "rgba(255, 255, 255, 0.22)".to_owned(),
                font_family: None,
            },
        }
    }
}

impl ThemeProvider for DefaultThemeProvider {
    fn builtin_themes(&self) -> Vec<ThemeDefinition> {
        vec![Self::baseline_dark_theme()]
    }

    fn get_theme(&self, id: &str) -> Option<ThemeDefinition> {
        self.builtin_themes()
            .into_iter()
            .find(|theme| theme.id == id)
    }

    fn load_custom_theme(&self, path: &Path) -> Result<ThemeDefinition> {
        Err(IskeleError::Theme(format!(
            "custom theme loading not yet implemented for {}",
            path.display()
        )))
    }

    fn generate_gtk_css(&self, theme: &ThemeDefinition, appearance: &AppearanceConfig) -> String {
        let opacity = appearance.opacity.clamp(0.1, 1.0);
        format!(
            ".iskele-dock {{ background-color: alpha({}, {:.2}); border: {}px solid {}; border-radius: {}px; color: {}; }}",
            theme.palette.dock_bg,
            opacity,
            theme.tokens.border_width_px,
            theme.palette.dock_border,
            theme.tokens.corner_radius_px,
            theme.palette.text_primary
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_baseline_css() {
        let provider = DefaultThemeProvider;
        let theme = provider
            .get_theme("midnight-glass")
            .expect("baseline theme");
        let css = provider.generate_gtk_css(&theme, &AppearanceConfig::default());
        assert!(css.contains(".iskele-dock"));
    }
}
