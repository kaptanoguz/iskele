//! Raised-cosine fisheye magnification and dock slot packing.

use iskele_core::{DockLayoutOutput, IconSlotInput, IconSlotLayout, MagnificationConfig};

/// Fixed rendered width of a separator slot, in logical pixels.
///
/// Separators never take part in magnification.
pub const SEPARATOR_WIDTH: f64 = 2.0;

/// Fraction of the size increase applied as a cross-axis center lift.
///
/// `0.5` keeps the screen-edge side of an icon planted while it grows
/// outward, which is the usual bottom/side dock magnification lift.
const LIFT_PER_SCALE: f64 = 0.5;

pub(crate) fn compute_layout(
    slots: &[IconSlotInput],
    pointer_main: Option<f64>,
    spacing: f64,
    padding_main: f64,
    padding_cross: f64,
    config: &MagnificationConfig,
) -> DockLayoutOutput {
    let spacing = nonneg(spacing);
    let padding_main = nonneg(padding_main);
    let padding_cross = nonneg(padding_cross);
    let pointer = active_pointer(pointer_main, config);

    let rest_widths: Vec<f64> = slots.iter().map(rest_width).collect();
    let rest = pack(&rest_widths, spacing, padding_main);

    let mut widths = Vec::with_capacity(slots.len());
    let mut scales = Vec::with_capacity(slots.len());
    let mut offsets = Vec::with_capacity(slots.len());
    let mut max_size = 0.0_f64;

    for (slot, rest_center) in slots.iter().zip(rest.centers.iter().copied()) {
        let (width, scale, offset) = slot_metrics(slot, rest_center, pointer, config);
        max_size = max_size.max(width);
        widths.push(width);
        scales.push(scale);
        offsets.push(offset);
    }

    let rendered = pack(&widths, spacing, padding_main);
    let layouts = slots
        .iter()
        .enumerate()
        .map(|(index, slot)| IconSlotLayout {
            id: slot.id.clone(),
            center_main: rendered.centers[index],
            offset_cross: offsets[index],
            size: widths[index],
            scale: scales[index],
        })
        .collect();

    DockLayoutOutput {
        total_length: rendered.total_length,
        cross_size: max_size + padding_cross * 2.0,
        slots: layouts,
    }
}

fn slot_metrics(
    slot: &IconSlotInput,
    rest_center: f64,
    pointer: Option<f64>,
    config: &MagnificationConfig,
) -> (f64, f64, f64) {
    if slot.is_separator {
        return (SEPARATOR_WIDTH, 1.0, 0.0);
    }
    let base = nonneg(slot.base_size);
    let scale = pointer.map_or(1.0, |pointer_main| {
        raised_cosine_scale(
            (rest_center - pointer_main).abs(),
            config.radius_px,
            config.max_scale,
        )
    });
    let size = base * scale;
    let offset = (scale - 1.0) * base * LIFT_PER_SCALE;
    (size, scale, offset)
}

/// Smooth cosine bump: `max_scale` at distance 0 and exactly `1` at `radius`.
///
/// The window is a Hann (raised cosine) pulse, the compactly supported
/// cousin of a Gaussian fisheye. Outside the radius the scale is exactly 1,
/// so distant icons stay still.
fn raised_cosine_scale(distance: f64, radius: f64, max_scale: f64) -> f64 {
    let max_scale = if max_scale.is_finite() {
        max_scale.max(1.0)
    } else {
        1.0
    };
    if !distance.is_finite() || !radius.is_finite() || radius <= 0.0 || max_scale <= 1.0 {
        return 1.0;
    }
    let t = distance / radius;
    if t >= 1.0 {
        return 1.0;
    }
    let window = f64::midpoint(1.0, (t * std::f64::consts::PI).cos());
    1.0 + (max_scale - 1.0) * window
}

fn active_pointer(pointer_main: Option<f64>, config: &MagnificationConfig) -> Option<f64> {
    if !config.enabled || !config.radius_px.is_finite() || config.radius_px <= 0.0 {
        return None;
    }
    if !config.max_scale.is_finite() || config.max_scale <= 1.0 {
        return None;
    }
    pointer_main.filter(|pointer| pointer.is_finite())
}

fn rest_width(slot: &IconSlotInput) -> f64 {
    if slot.is_separator {
        SEPARATOR_WIDTH
    } else {
        nonneg(slot.base_size)
    }
}

struct Pack {
    centers: Vec<f64>,
    total_length: f64,
}

fn pack(widths: &[f64], spacing: f64, padding_main: f64) -> Pack {
    let mut centers = Vec::with_capacity(widths.len());
    let mut cursor = padding_main;
    for (index, width) in widths.iter().copied().enumerate() {
        centers.push(cursor + width * 0.5);
        cursor += width;
        if index + 1 < widths.len() {
            cursor += spacing;
        }
    }
    Pack {
        centers,
        total_length: cursor + padding_main,
    }
}

fn nonneg(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(id: &str, base: f64) -> IconSlotInput {
        IconSlotInput {
            id: id.to_owned(),
            base_size: base,
            is_separator: false,
        }
    }

    fn separator(id: &str) -> IconSlotInput {
        IconSlotInput {
            id: id.to_owned(),
            base_size: 48.0,
            is_separator: true,
        }
    }

    fn config(enabled: bool, max_scale: f64, radius_px: f64) -> MagnificationConfig {
        MagnificationConfig {
            enabled,
            max_scale,
            radius_px,
            spring_stiffness: 320.0,
            spring_damping: 1.0,
        }
    }

    fn approx(actual: f64, expected: f64) {
        let diff = (actual - expected).abs();
        assert!(
            diff <= 1e-9,
            "expected {expected}, got {actual} (diff {diff})"
        );
    }

    #[test]
    fn center_pointer_peaks_and_edges_fall_off() {
        let slots = vec![icon("a", 40.0), icon("b", 40.0), icon("c", 40.0)];
        let cfg = config(true, 2.0, 100.0);
        // Rest centers with padding 10 and spacing 10: 30, 80, 130.
        let center = compute_layout(&slots, Some(80.0), 10.0, 10.0, 8.0, &cfg);
        let edge = compute_layout(&slots, Some(30.0), 10.0, 10.0, 8.0, &cfg);

        // Distance from the middle rest center to each neighbor is half the radius,
        // so the raised cosine is exactly halfway from 1 to `max_scale`.
        approx(center.slots[1].scale, 2.0);
        approx(center.slots[0].scale, 1.5);
        approx(center.slots[2].scale, 1.5);
        approx(center.slots[1].center_main, center.total_length * 0.5);
        approx(center.slots[1].offset_cross, 20.0);
        approx(center.slots[0].offset_cross, 10.0);
        assert!(center.cross_size > 40.0 + 16.0);

        // Pointer on the first icon: full scale there, and the far icon is outside the radius.
        approx(edge.slots[0].scale, 2.0);
        approx(edge.slots[1].scale, 1.5);
        approx(edge.slots[2].scale, 1.0);
        approx(edge.slots[2].offset_cross, 0.0);
        assert!(edge.slots[0].offset_cross > edge.slots[1].offset_cross);
        assert!(center.total_length > edge.total_length);
    }

    #[test]
    fn cosine_midpoint_is_halfway_to_max_scale() {
        let slots = vec![icon("solo", 40.0)];
        let cfg = config(true, 3.0, 80.0);
        // Rest center is 20. Half-radius pointer sits 40px away.
        let layout = compute_layout(&slots, Some(60.0), 0.0, 0.0, 4.0, &cfg);
        approx(layout.slots[0].scale, 2.0);
        approx(layout.slots[0].size, 80.0);
        approx(layout.slots[0].offset_cross, 20.0);
        approx(layout.cross_size, 88.0);
    }

    #[test]
    fn pointer_outside_radius_matches_disabled_layout() {
        let slots = vec![icon("a", 48.0), icon("b", 48.0)];
        let enabled = config(true, 1.8, 50.0);
        let disabled = config(false, 1.8, 50.0);
        let far = compute_layout(&slots, Some(-500.0), 10.0, 14.0, 10.0, &enabled);
        let off = compute_layout(&slots, Some(40.0), 10.0, 14.0, 10.0, &disabled);
        let no_pointer = compute_layout(&slots, None, 10.0, 14.0, 10.0, &enabled);
        assert_eq!(far, off);
        assert_eq!(off, no_pointer);
        assert!(
            off.slots
                .iter()
                .all(|slot| (slot.scale - 1.0).abs() <= 1e-9)
        );
        assert!(off.slots.iter().all(|slot| slot.offset_cross.abs() <= 1e-9));
        approx(off.total_length, 14.0 + 48.0 + 10.0 + 48.0 + 14.0);
        approx(off.cross_size, 48.0 + 20.0);
    }

    #[test]
    fn separators_keep_fixed_width_and_do_not_magnify() {
        let slots = vec![icon("a", 48.0), separator("sep"), icon("b", 48.0)];
        let cfg = config(true, 2.5, 400.0);
        let layout = compute_layout(&slots, Some(49.0), 0.0, 0.0, 6.0, &cfg);
        let sep = &layout.slots[1];
        approx(sep.size, SEPARATOR_WIDTH);
        approx(sep.scale, 1.0);
        approx(sep.offset_cross, 0.0);
        assert!(layout.slots[0].scale > 1.0);
        assert!(layout.slots[2].scale > 1.0);
        approx(layout.slots[0].scale, layout.slots[2].scale);
    }

    #[test]
    fn non_positive_scale_radius_or_spacing_do_not_distort() {
        let slots = vec![icon("a", 32.0)];
        let tiny = config(true, 0.4, 0.0);
        let layout = compute_layout(&slots, Some(16.0), -5.0, -2.0, -3.0, &tiny);
        approx(layout.slots[0].scale, 1.0);
        approx(layout.slots[0].size, 32.0);
        approx(layout.slots[0].offset_cross, 0.0);
        approx(layout.total_length, 32.0);
        approx(layout.cross_size, 32.0);
    }

    #[test]
    fn empty_dock_is_just_padding() {
        let cfg = config(true, 1.6, 120.0);
        let layout = compute_layout(&[], Some(0.0), 10.0, 12.0, 7.0, &cfg);
        assert_eq!(layout.slots.len(), 0);
        approx(layout.total_length, 24.0);
        approx(layout.cross_size, 14.0);
    }
}
