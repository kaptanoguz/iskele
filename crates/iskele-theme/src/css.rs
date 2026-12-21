//! GTK 4.14 stylesheet generator.
//!
//! The sheet uses only CSS that GTK 4.14 understands: `@define-color`,
//! `alpha()`, `rgb()` / `rgba()`, `linear-gradient()`, physical border
//! properties, `border-radius`, `box-shadow`, padding, and `background-color`.
//! GTK 4.14 has no `backdrop-filter`, so [`GlassMode::Glass`] keeps a lighter
//! tint plus a specular sheen while the UI shell paints the blurred wallpaper
//! underneath. [`GlassMode::SemiMatte`] uses the configured opacity as a satin
//! translucent tint. [`GlassMode::Matte`] renders a solid opaque surface for
//! crisp modular widget card contrast.
//!
//! Corner radius comes from [`ThemeTokens::corner_radius_px`].
//! [`AppearanceConfig`] supplies `opacity` and `glass_mode`. It has no corner
//! radius field; dock geometry's radius is a layout value and is not part of
//! this contract.
//!
//! [`GlassMode::Glass`]: iskele_core::GlassMode::Glass
//! [`GlassMode::SemiMatte`]: iskele_core::GlassMode::SemiMatte
//! [`GlassMode::Matte`]: iskele_core::GlassMode::Matte
//! [`ThemeTokens::corner_radius_px`]: iskele_core::ThemeTokens::corner_radius_px
//! [`AppearanceConfig`]: iskele_core::AppearanceConfig

use iskele_core::{AppearanceConfig, GlassMode, ThemeDefinition};
use std::fmt::Write as _;

pub(crate) fn generate_gtk_css(theme: &ThemeDefinition, appearance: &AppearanceConfig) -> String {
    let colors = CssColors::from_theme(theme);
    let opacity = sanitized_opacity(appearance.opacity);
    let corner = sanitize_length(theme.tokens.corner_radius_px, 20.0, 256.0);
    let border_width = sanitize_length(theme.tokens.border_width_px, 1.0, 32.0);
    let font = safe_font(theme.tokens.font_family.as_deref());
    let scheme = if theme.is_dark { "dark" } else { "light" };
    let mode = glass_mode_name(appearance.glass_mode);
    let id = safe_id(&theme.id);

    let mut sheet = Sheet::new();
    let _ = writeln!(
        sheet.out,
        "/* iskele-theme id: {id}; appearance: {scheme}; glass-mode: {mode}; syntax: gtk-4.14 */"
    );
    sheet.out.push('\n');
    define_palette(&mut sheet, &colors);
    define_fills(&mut sheet, theme.is_dark, appearance.glass_mode, opacity);
    write_rules(
        &mut sheet,
        appearance.glass_mode,
        corner,
        border_width,
        font.as_deref(),
    );
    sheet.finish()
}

fn define_palette(sheet: &mut Sheet, colors: &CssColors) {
    define(sheet, "iskele_dock_bg", &colors.dock_bg);
    define(sheet, "iskele_dock_border", &colors.dock_border);
    define(sheet, "iskele_dock_shadow", &colors.dock_shadow);
    define(sheet, "iskele_flyout_bg", &colors.flyout_bg);
    define(sheet, "iskele_flyout_border", &colors.flyout_border);
    define(sheet, "iskele_text_primary", &colors.text_primary);
    define(sheet, "iskele_text_secondary", &colors.text_secondary);
    define(sheet, "iskele_accent", &colors.accent);
    define(sheet, "iskele_indicator_active", &colors.indicator_active);
    define(sheet, "iskele_indicator_running", &colors.indicator_running);
    define(sheet, "iskele_urgent", &colors.urgent);
    define(sheet, "iskele_specular", &colors.specular);
    sheet.out.push('\n');
}

fn define_fills(sheet: &mut Sheet, is_dark: bool, mode: GlassMode, opacity: f64) {
    let dock_alpha = dock_fill_alpha(mode, opacity);
    let flyout_fill = match mode {
        GlassMode::Glass => alpha_color("iskele_dock_bg", (opacity * 0.88).clamp(0.74, 0.88)),
        GlassMode::SemiMatte => alpha_color("iskele_flyout_bg", (opacity + 0.12).clamp(0.82, 0.94)),
        GlassMode::Matte => alpha_color("iskele_flyout_bg", 1.00),
    };
    let strip_alpha = (opacity + 0.12).clamp(0.64, 0.92);
    let island_alpha = (opacity + 0.20).clamp(0.84, 0.96);
    let (card_bg, card_border) = match (mode, is_dark) {
        (GlassMode::Glass, true) => (
            alpha_color("iskele_text_primary", 0.06),
            alpha_color("iskele_specular", 0.24),
        ),
        (GlassMode::Glass, false) => (
            alpha_color("iskele_dock_bg", 0.56),
            alpha_color("iskele_text_primary", 0.14),
        ),
        (GlassMode::SemiMatte, true) => (
            alpha_color("iskele_text_primary", 0.07),
            alpha_color("iskele_text_primary", 0.12),
        ),
        (GlassMode::SemiMatte | GlassMode::Matte, false) => (
            alpha_color("iskele_text_primary", 0.06),
            alpha_color("iskele_text_primary", 0.13),
        ),
        (GlassMode::Matte, true) => (
            alpha_color("iskele_text_primary", 0.06),
            alpha_color("iskele_text_primary", 0.10),
        ),
    };
    define(
        sheet,
        "iskele_dock_fill",
        &alpha_color("iskele_dock_bg", dock_alpha),
    );
    define(sheet, "iskele_card_bg", &card_bg);
    define(sheet, "iskele_card_border", &card_border);
    define(sheet, "iskele_flyout_fill", &flyout_fill);
    define(
        sheet,
        "iskele_strip_fill",
        &alpha_color("iskele_dock_bg", strip_alpha),
    );
    define(
        sheet,
        "iskele_island_fill",
        &alpha_color("iskele_dock_bg", island_alpha),
    );
    sheet.out.push('\n');
}

fn write_rules(
    sheet: &mut Sheet,
    mode: GlassMode,
    corner: f64,
    border_width: f64,
    font: Option<&str>,
) {
    let slot_radius = scaled_radius(corner, 0.35, 4.0, 16.0);
    let flyout_radius = scaled_radius(corner, 0.85, 8.0, 36.0);
    sheet.rule(
        ".iskele-dock",
        &dock_declarations(mode, border_width, corner, font),
    );
    sheet.rule(".iskele-slot", &slot_declarations(slot_radius));
    sheet.rule(
        ".iskele-slot:hover",
        &[decl(
            "background-color",
            &alpha_color("iskele_accent", 0.14),
        )],
    );
    sheet.rule(
        ".iskele-slot.urgent",
        &[decl(
            "background-color",
            &alpha_color("iskele_urgent", 0.22),
        )],
    );
    sheet.rule(
        ".iskele-indicator-active",
        &indicator_declarations("iskele_indicator_active", 5.0),
    );
    sheet.rule(
        ".iskele-indicator-running",
        &indicator_declarations("iskele_indicator_running", 4.0),
    );
    sheet.rule(
        ".iskele-indicator-urgent",
        &indicator_declarations("iskele_urgent", 6.0),
    );
    sheet.rule(
        ".iskele-flyout",
        &flyout_declarations(mode, border_width, flyout_radius, font),
    );
    sheet.rule(".iskele-top-strip", &strip_declarations(font));
    sheet.rule(".iskele-island", &island_declarations(border_width, font));
}

struct Sheet {
    out: String,
}

impl Sheet {
    fn new() -> Self {
        Self {
            out: String::with_capacity(4096),
        }
    }

    fn rule(&mut self, selector: &str, declarations: &[String]) {
        let _ = writeln!(self.out, "{selector} {{");
        for declaration in declarations {
            let _ = writeln!(self.out, "  {declaration}");
        }
        self.out.push_str("}\n\n");
    }

    fn finish(self) -> String {
        self.out
    }
}

fn define(sheet: &mut Sheet, name: &str, value: &str) {
    let _ = writeln!(sheet.out, "@define-color {name} {value};");
}

fn decl(property: &str, value: &str) -> String {
    format!("{property}: {value};")
}

fn alpha_color(name: &str, alpha: f64) -> String {
    let alpha = format_alpha(alpha);
    format!("alpha(@{name}, {alpha})")
}

fn push_font(declarations: &mut Vec<String>, font: Option<&str>) {
    if let Some(family) = font {
        declarations.push(decl("font-family", &format!("\"{family}\", sans-serif")));
    }
}

fn dock_declarations(
    mode: GlassMode,
    border_width: f64,
    corner: f64,
    font: Option<&str>,
) -> Vec<String> {
    let mut declarations = vec![
        decl("background-color", "@iskele_dock_fill"),
        decl("color", "@iskele_text_primary"),
        decl("border-style", "solid"),
        decl("border-width", &format_px(border_width)),
        decl("border-radius", &format_px(corner)),
    ];
    match mode {
        GlassMode::Glass => {
            declarations.push(decl(
                "background-image",
                "linear-gradient(to bottom, @iskele_specular, transparent)",
            ));
            declarations.push(decl("border-color", "@iskele_specular"));
            declarations.push(decl(
                "box-shadow",
                "inset 0 1px 0 @iskele_specular, 0 10px 24px @iskele_dock_shadow",
            ));
        }
        GlassMode::SemiMatte => {
            declarations.push(decl(
                "background-image",
                "linear-gradient(to bottom, alpha(@iskele_specular, 0.30), transparent)",
            ));
            declarations.push(decl("border-color", "@iskele_dock_border"));
            declarations.push(decl(
                "box-shadow",
                "inset 0 1px 0 alpha(@iskele_specular, 0.50), 0 12px 28px @iskele_dock_shadow",
            ));
        }
        GlassMode::Matte => {
            declarations.push(decl("background-image", "none"));
            declarations.push(decl("border-color", "@iskele_dock_border"));
            declarations.push(decl("box-shadow", "0 10px 24px @iskele_dock_shadow"));
        }
    }
    push_font(&mut declarations, font);
    declarations
}

fn slot_declarations(radius: f64) -> Vec<String> {
    vec![
        decl("background-color", "transparent"),
        decl("color", "@iskele_text_primary"),
        decl("border-radius", &format_px(radius)),
        decl("padding", "4px"),
    ]
}

fn indicator_declarations(color_name: &str, size: f64) -> Vec<String> {
    let size = format_px(size);
    vec![
        decl("background-color", &format!("@{color_name}")),
        decl("border-radius", "8px"),
        decl("min-width", &size),
        decl("min-height", &size),
    ]
}

fn flyout_declarations(
    mode: GlassMode,
    border_width: f64,
    radius: f64,
    font: Option<&str>,
) -> Vec<String> {
    let mut declarations = vec![
        decl("background-color", "@iskele_flyout_fill"),
        decl("color", "@iskele_text_primary"),
        decl("border-style", "solid"),
        decl("border-width", &format_px(border_width)),
        decl("border-radius", &format_px(radius)),
        decl("padding", "8px"),
    ];
    match mode {
        GlassMode::Glass => {
            declarations.push(decl(
                "background-image",
                "linear-gradient(to bottom, alpha(@iskele_specular, 0.24), transparent)",
            ));
            declarations.push(decl("border-color", &alpha_color("iskele_specular", 0.65)));
            declarations.push(decl(
                "box-shadow",
                "inset 0 1px 0 alpha(@iskele_specular, 0.60), 0 14px 32px @iskele_dock_shadow",
            ));
        }
        GlassMode::SemiMatte => {
            declarations.push(decl(
                "background-image",
                "linear-gradient(to bottom, alpha(@iskele_specular, 0.14), transparent)",
            ));
            declarations.push(decl("border-color", "@iskele_dock_border"));
            declarations.push(decl(
                "box-shadow",
                "inset 0 1px 0 alpha(@iskele_specular, 0.30), 0 14px 32px @iskele_dock_shadow",
            ));
        }
        GlassMode::Matte => {
            declarations.push(decl("background-image", "none"));
            declarations.push(decl("border-color", "@iskele_dock_border"));
            declarations.push(decl("box-shadow", "0 14px 32px @iskele_dock_shadow"));
        }
    }
    push_font(&mut declarations, font);
    declarations
}

fn strip_declarations(font: Option<&str>) -> Vec<String> {
    let mut declarations = vec![
        decl("background-color", "@iskele_strip_fill"),
        decl("color", "@iskele_text_primary"),
        decl("border-bottom-style", "solid"),
        decl("border-bottom-color", "@iskele_dock_border"),
        decl("border-bottom-width", "1px"),
        decl("padding", "0px 10px"),
    ];
    push_font(&mut declarations, font);
    declarations
}

fn island_declarations(border_width: f64, font: Option<&str>) -> Vec<String> {
    let mut declarations = vec![
        decl("background-color", "@iskele_island_fill"),
        decl("color", "@iskele_text_primary"),
        decl("border-style", "solid"),
        decl("border-color", "@iskele_specular"),
        decl("border-width", &format_px(border_width)),
        decl("border-radius", "999px"),
        decl("box-shadow", "0 8px 20px @iskele_dock_shadow"),
        decl("padding", "4px 14px"),
    ];
    push_font(&mut declarations, font);
    declarations
}

struct CssColors {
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
    specular: String,
}

impl CssColors {
    fn from_theme(theme: &ThemeDefinition) -> Self {
        let palette = &theme.palette;
        Self {
            dock_bg: safe_color(&palette.dock_bg, "#141820"),
            dock_border: safe_color(&palette.dock_border, "rgba(255, 255, 255, 0.16)"),
            dock_shadow: safe_color(&palette.dock_shadow, "rgba(0, 0, 0, 0.48)"),
            flyout_bg: safe_color(&palette.flyout_bg, "#181d27"),
            flyout_border: safe_color(&palette.flyout_border, "rgba(255, 255, 255, 0.14)"),
            text_primary: safe_color(&palette.text_primary, "#f3f6fb"),
            text_secondary: safe_color(&palette.text_secondary, "#9aa5b5"),
            accent: safe_color(&palette.accent, "#4da3ff"),
            indicator_active: safe_color(&palette.indicator_active, "#ffffff"),
            indicator_running: safe_color(&palette.indicator_running, "#8ab4f8"),
            urgent: safe_color(&palette.urgent, "#ff6b6b"),
            specular: safe_color(
                &theme.tokens.specular_highlight,
                "rgba(255, 255, 255, 0.22)",
            ),
        }
    }
}

fn safe_color(value: &str, fallback: &str) -> String {
    debug_assert!(crate::loader::is_valid_css_color(fallback));
    let trimmed = value.trim();
    if crate::loader::is_valid_css_color(trimmed) {
        trimmed.to_owned()
    } else {
        fallback.to_owned()
    }
}

fn safe_font(font: Option<&str>) -> Option<String> {
    let family = font?.trim();
    crate::loader::is_valid_font_family(family).then(|| family.to_owned())
}

fn safe_id(id: &str) -> &str {
    let id = id.trim();
    if crate::loader::is_valid_id(id) {
        id
    } else {
        "custom"
    }
}

fn sanitized_opacity(opacity: f64) -> f64 {
    if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        0.78
    }
}

fn dock_fill_alpha(mode: GlassMode, opacity: f64) -> f64 {
    let alpha = match mode {
        // The blurred wallpaper shows through a lighter liquid-glass tint.
        GlassMode::Glass => opacity * 0.50,
        GlassMode::SemiMatte => opacity,
        GlassMode::Matte => 1.0,
    };
    alpha.clamp(0.0, 1.0)
}

fn sanitize_length(value: f64, fallback: f64, max: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value.min(max)
    } else {
        fallback
    }
}

fn scaled_radius(corner: f64, factor: f64, min: f64, max: f64) -> f64 {
    (corner * factor).clamp(min, max)
}

fn glass_mode_name(mode: GlassMode) -> &'static str {
    match mode {
        GlassMode::Glass => "glass",
        GlassMode::SemiMatte => "semi-matte",
        GlassMode::Matte => "matte",
    }
}

fn format_alpha(value: f64) -> String {
    let value = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    };
    format!("{value:.2}")
}

fn format_px(value: f64) -> String {
    let value = if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    };
    let rounded = (value * 100.0).round() / 100.0;
    let mut text = format!("{rounded:.2}");
    if let Some(stripped) = text.strip_suffix(".00") {
        text = stripped.to_owned();
    } else if text.contains('.')
        && let Some(stripped) = text.strip_suffix('0')
    {
        text = stripped.to_owned();
    }
    text.push_str("px");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_lengths_without_trailing_zeros() {
        assert_eq!(format_px(20.0), "20px");
        assert_eq!(format_px(33.5), "33.5px");
        assert_eq!(format_px(1.25), "1.25px");
        assert_eq!(format_px(1.5), "1.5px");
        assert_eq!(format_px(0.0), "0px");
    }

    #[test]
    fn formats_alpha_with_two_decimals() {
        assert_eq!(format_alpha(0.5), "0.50");
        assert_eq!(format_alpha(1.0), "1.00");
        assert_eq!(format_alpha(0.784), "0.78");
    }
}
