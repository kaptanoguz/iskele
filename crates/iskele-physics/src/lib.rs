//! Magnification curves, spring physics, and layout math for İskele.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). Implements
//! [`iskele_core::MagnificationEngine`].

use iskele_core::{
    DockLayoutOutput, IconSlotInput, IconSlotLayout, MagnificationConfig, MagnificationEngine,
    SpringState,
};

/// Baseline magnification and spring engine.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultMagnificationEngine;

impl MagnificationEngine for DefaultMagnificationEngine {
    fn compute_layout(
        &self,
        slots: &[IconSlotInput],
        _pointer_main: Option<f64>,
        spacing: f64,
        padding_main: f64,
        padding_cross: f64,
        _config: &MagnificationConfig,
    ) -> DockLayoutOutput {
        let mut cursor = padding_main;
        let mut max_size = 0.0_f64;
        let mut out = Vec::with_capacity(slots.len());

        for (idx, slot) in slots.iter().enumerate() {
            let width = if slot.is_separator {
                2.0
            } else {
                slot.base_size
            };
            max_size = max_size.max(width);
            let center_main = cursor + width * 0.5;
            out.push(IconSlotLayout {
                id: slot.id.clone(),
                center_main,
                offset_cross: 0.0,
                size: width,
                scale: 1.0,
            });
            cursor += width;
            if idx + 1 < slots.len() {
                cursor += spacing;
            }
        }

        DockLayoutOutput {
            total_length: cursor + padding_main,
            cross_size: max_size + padding_cross * 2.0,
            slots: out,
        }
    }

    fn step_spring(
        &self,
        _state: SpringState,
        target: f64,
        _dt_secs: f64,
        _stiffness: f64,
        _damping: f64,
    ) -> SpringState {
        SpringState {
            value: target,
            velocity: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_layout_preserves_slot_count() {
        let engine = DefaultMagnificationEngine;
        let slots = vec![
            IconSlotInput {
                id: "firefox".to_owned(),
                base_size: 48.0,
                is_separator: false,
            },
            IconSlotInput {
                id: "sep".to_owned(),
                base_size: 48.0,
                is_separator: true,
            },
        ];
        let layout = engine.compute_layout(
            &slots,
            None,
            10.0,
            14.0,
            10.0,
            &MagnificationConfig::default(),
        );
        assert_eq!(layout.slots.len(), 2);
        assert!(layout.total_length > 0.0);
    }
}
