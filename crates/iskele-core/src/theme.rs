//! Theme definitions, design tokens, and GTK4 CSS generation contracts.

use crate::config::AppearanceConfig;
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Color palette tokens for a dock & flyout theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePalette {
    pub dock_bg: String,
    pub dock_border: String,
    pub dock_shadow: String,
    pub flyout_bg: String,
    pub flyout_border: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub accent: String,
    pub indicator_active: String,
    pub indicator_running: String,
    pub urgent: String,
}

/// Spacing and visual tokens for a theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeTokens {
    pub border_width_px: f64,
    pub corner_radius_px: f64,
    pub specular_highlight: String,
    pub font_family: Option<String>,
}

/// Complete theme definition (built-in or user-supplied).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeDefinition {
    pub id: String,
    pub name: String,
    pub is_dark: bool,
    pub palette: ThemePalette,
    pub tokens: ThemeTokens,
}

/// Provides built-in themes, custom theme loading, and GTK4 CSS rendering.
pub trait ThemeProvider: Send + Sync {
    fn builtin_themes(&self) -> Vec<ThemeDefinition>;
    fn get_theme(&self, id: &str) -> Option<ThemeDefinition>;
    fn load_custom_theme(&self, path: &Path) -> Result<ThemeDefinition>;
    fn generate_gtk_css(&self, theme: &ThemeDefinition, appearance: &AppearanceConfig) -> String;
}
