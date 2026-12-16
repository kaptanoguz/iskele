//! Six built-in İskele themes.
//!
//! The set covers light and dark schemes and the macOS glass, Cinnamon, Nordic,
//! warm daylight, and OLED looks named by the theme contract.

use iskele_core::{ThemeDefinition, ThemePalette, ThemeTokens};

/// Stable ids, in dock-settings order.
pub const BUILTIN_THEME_IDS: [&str; 6] = [
    "midnight-glass",
    "frosted-light",
    "mint-graphite",
    "nordic-slate",
    "solar-amber",
    "oled-obsidian",
];

pub(crate) fn builtin_themes() -> Vec<ThemeDefinition> {
    vec![
        midnight_glass(),
        frosted_light(),
        mint_graphite(),
        nordic_slate(),
        solar_amber(),
        oled_obsidian(),
    ]
}

macro_rules! theme {
    (
        id: $id:literal,
        name: $name:literal,
        dark: $dark:expr,
        border: $border:expr,
        corner: $corner:expr,
        specular: $specular:literal,
        dock_bg: $dock_bg:literal,
        dock_border: $dock_border:literal,
        dock_shadow: $dock_shadow:literal,
        flyout_bg: $flyout_bg:literal,
        flyout_border: $flyout_border:literal,
        text_primary: $text_primary:literal,
        text_secondary: $text_secondary:literal,
        accent: $accent:literal,
        indicator_active: $indicator_active:literal,
        indicator_running: $indicator_running:literal,
        urgent: $urgent:literal,
    ) => {
        ThemeDefinition {
            id: $id.to_owned(),
            name: $name.to_owned(),
            is_dark: $dark,
            palette: ThemePalette {
                dock_bg: $dock_bg.to_owned(),
                dock_border: $dock_border.to_owned(),
                dock_shadow: $dock_shadow.to_owned(),
                flyout_bg: $flyout_bg.to_owned(),
                flyout_border: $flyout_border.to_owned(),
                text_primary: $text_primary.to_owned(),
                text_secondary: $text_secondary.to_owned(),
                accent: $accent.to_owned(),
                indicator_active: $indicator_active.to_owned(),
                indicator_running: $indicator_running.to_owned(),
                urgent: $urgent.to_owned(),
            },
            tokens: ThemeTokens {
                border_width_px: $border,
                corner_radius_px: $corner,
                specular_highlight: $specular.to_owned(),
                font_family: None,
            },
        }
    };
}

/// Dark macOS glass with a blue accent. This is the default theme id.
fn midnight_glass() -> ThemeDefinition {
    theme! {
        id: "midnight-glass",
        name: "Midnight Glass",
        dark: true,
        border: 1.0,
        corner: 20.0,
        specular: "rgba(255, 255, 255, 0.22)",
        dock_bg: "#141820",
        dock_border: "rgba(255, 255, 255, 0.16)",
        dock_shadow: "rgba(0, 0, 0, 0.48)",
        flyout_bg: "#181d27",
        flyout_border: "rgba(255, 255, 255, 0.14)",
        text_primary: "#f3f6fb",
        text_secondary: "#9aa5b5",
        accent: "#4da3ff",
        indicator_active: "#ffffff",
        indicator_running: "#8ab4f8",
        urgent: "#ff6b6b",
    }
}

/// Light macOS frosted glass.
fn frosted_light() -> ThemeDefinition {
    theme! {
        id: "frosted-light",
        name: "Frosted Light",
        dark: false,
        border: 1.0,
        corner: 22.0,
        specular: "rgba(255, 255, 255, 0.92)",
        dock_bg: "#f4f7fb",
        dock_border: "rgba(255, 255, 255, 0.80)",
        dock_shadow: "rgba(20, 32, 48, 0.16)",
        flyout_bg: "#ffffff",
        flyout_border: "rgba(20, 32, 48, 0.10)",
        text_primary: "#1c2430",
        text_secondary: "#5c6b7a",
        accent: "#0a84ff",
        indicator_active: "#1c2430",
        indicator_running: "#0a84ff",
        urgent: "#ff3b30",
    }
}

/// Cinnamon / Linux Mint graphite with a mint accent.
fn mint_graphite() -> ThemeDefinition {
    theme! {
        id: "mint-graphite",
        name: "Mint Graphite",
        dark: true,
        border: 1.0,
        corner: 14.0,
        specular: "rgba(255, 255, 255, 0.16)",
        dock_bg: "#2c3330",
        dock_border: "rgba(125, 206, 160, 0.40)",
        dock_shadow: "rgba(0, 0, 0, 0.42)",
        flyout_bg: "#343c38",
        flyout_border: "rgba(255, 255, 255, 0.10)",
        text_primary: "#f3f7f4",
        text_secondary: "#b7c4bb",
        accent: "#7dcea0",
        indicator_active: "#7dcea0",
        indicator_running: "#c8e6d4",
        urgent: "#ff6b6b",
    }
}

/// Nord-inspired cool slate.
fn nordic_slate() -> ThemeDefinition {
    theme! {
        id: "nordic-slate",
        name: "Nordic Slate",
        dark: true,
        border: 1.0,
        corner: 16.0,
        specular: "rgba(236, 239, 244, 0.18)",
        dock_bg: "#2e3440",
        dock_border: "rgba(136, 192, 208, 0.32)",
        dock_shadow: "rgba(16, 18, 27, 0.50)",
        flyout_bg: "#3b4252",
        flyout_border: "rgba(216, 222, 233, 0.14)",
        text_primary: "#eceff4",
        text_secondary: "#d8dee9",
        accent: "#88c0d0",
        indicator_active: "#88c0d0",
        indicator_running: "#81a1c1",
        urgent: "#bf616a",
    }
}

/// Warm daylight theme with an amber accent.
fn solar_amber() -> ThemeDefinition {
    theme! {
        id: "solar-amber",
        name: "Solar Amber",
        dark: false,
        border: 1.0,
        corner: 18.0,
        specular: "rgba(255, 248, 235, 0.80)",
        dock_bg: "#fbf6ee",
        dock_border: "rgba(180, 110, 40, 0.28)",
        dock_shadow: "rgba(90, 50, 10, 0.16)",
        flyout_bg: "#fffaf3",
        flyout_border: "rgba(120, 72, 20, 0.14)",
        text_primary: "#3d2b1f",
        text_secondary: "#7a6248",
        accent: "#e09f3e",
        indicator_active: "#c47d12",
        indicator_running: "#e09f3e",
        urgent: "#d64545",
    }
}

/// True-black dock surface for OLED panels.
fn oled_obsidian() -> ThemeDefinition {
    theme! {
        id: "oled-obsidian",
        name: "OLED Obsidian",
        dark: true,
        border: 1.0,
        corner: 24.0,
        specular: "rgba(255, 255, 255, 0.14)",
        dock_bg: "#000000",
        dock_border: "rgba(255, 255, 255, 0.12)",
        dock_shadow: "rgba(0, 0, 0, 0.72)",
        flyout_bg: "#0a0a0a",
        flyout_border: "rgba(255, 255, 255, 0.10)",
        text_primary: "#f5f5f5",
        text_secondary: "#8d8d8d",
        accent: "#6cb6ff",
        indicator_active: "#ffffff",
        indicator_running: "#6cb6ff",
        urgent: "#ff4d4d",
    }
}
