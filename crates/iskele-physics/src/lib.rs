//! Magnification curves, spring physics, and layout math for İskele.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`). Implements
//! [`iskele_core::MagnificationEngine`] and pure helpers for multi-monitor
//! dock placement, IntelliHide, and launch/attention bounce.
//!
//! This crate is pure Rust: no GTK, X11, D-Bus, or network I/O.

mod bounce;
mod curve;
mod geom;
mod spring;

pub use bounce::bounce_offset;
pub use curve::SEPARATOR_WIDTH;
pub use geom::{dock_bounds, intellihide_should_hide};

use iskele_core::{
    DockLayoutOutput, IconSlotInput, MagnificationConfig, MagnificationEngine, SpringState,
};

/// Baseline magnification and spring engine.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultMagnificationEngine;

impl MagnificationEngine for DefaultMagnificationEngine {
    fn compute_layout(
        &self,
        slots: &[IconSlotInput],
        pointer_main: Option<f64>,
        spacing: f64,
        padding_main: f64,
        padding_cross: f64,
        config: &MagnificationConfig,
    ) -> DockLayoutOutput {
        curve::compute_layout(
            slots,
            pointer_main,
            spacing,
            padding_main,
            padding_cross,
            config,
        )
    }

    fn step_spring(
        &self,
        state: SpringState,
        target: f64,
        dt_secs: f64,
        stiffness: f64,
        damping: f64,
    ) -> SpringState {
        spring::step_spring(state, target, dt_secs, stiffness, damping)
    }
}

#[cfg(test)]
mod tests {
    use super::DefaultMagnificationEngine;
    use iskele_core::{IconSlotInput, MagnificationConfig, MagnificationEngine, SpringState};

    #[test]
    fn engine_trait_preserves_slot_count_and_steps_spring() {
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

        let stepped = engine.step_spring(
            SpringState {
                value: 0.0,
                velocity: 0.0,
            },
            10.0,
            1.0 / 60.0,
            320.0,
            1.0,
        );
        assert!(stepped.value.is_finite());
        assert!(stepped.value > 0.0);
        assert!(stepped.value < 10.0);
    }
}
