//! Magnification curve, spring physics, and layout contracts.

use crate::config::MagnificationConfig;
use serde::{Deserialize, Serialize};

/// Input descriptor for a single slot along the dock axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IconSlotInput {
    pub id: String,
    pub base_size: f64,
    pub is_separator: bool,
}

/// Computed layout geometry for one dock slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IconSlotLayout {
    pub id: String,
    /// Center coordinate along the main dock axis relative to dock start.
    pub center_main: f64,
    /// Orthogonal lift/offset from the dock baseline in pixels.
    pub offset_cross: f64,
    /// Current rendered icon size in logical pixels.
    pub size: f64,
    /// Scale factor relative to `base_size`.
    pub scale: f64,
}

/// Full dock layout produced by [`MagnificationEngine::compute_layout`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DockLayoutOutput {
    pub total_length: f64,
    pub cross_size: f64,
    pub slots: Vec<IconSlotLayout>,
}

/// One-dimensional spring-damper state for smooth animations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SpringState {
    pub value: f64,
    pub velocity: f64,
}

/// Pure mathematical engine computing dock slot sizes, positions, and spring steps.
pub trait MagnificationEngine: Send + Sync {
    fn compute_layout(
        &self,
        slots: &[IconSlotInput],
        pointer_main: Option<f64>,
        spacing: f64,
        padding_main: f64,
        padding_cross: f64,
        config: &MagnificationConfig,
    ) -> DockLayoutOutput;

    fn step_spring(
        &self,
        state: SpringState,
        target: f64,
        dt_secs: f64,
        stiffness: f64,
        damping: f64,
    ) -> SpringState;
}
