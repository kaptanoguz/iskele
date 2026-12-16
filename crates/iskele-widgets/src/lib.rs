//! Non-AI widget backends for İskele.
//!
//! Owned by **Grok Build** (see `WORKSPLIT.md`).
//! **Strict rule:** Do NOT add AI/LLM quota providers to this crate.

pub mod audio_hw;
pub mod clock;
pub mod dbus_sys;
pub mod media;
pub mod screenshot;
pub mod sysinfo;
pub mod weather;

use iskele_core::{IskeleError, Result, WidgetAction, WidgetId, WidgetProvider, WidgetSnapshot};
use std::collections::HashMap;

/// Registry holding active [`WidgetProvider`] instances keyed by [`WidgetId`].
#[derive(Default)]
pub struct WidgetRegistry {
    providers: HashMap<WidgetId, Box<dyn WidgetProvider>>,
}

impl WidgetRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, provider: Box<dyn WidgetProvider>) {
        self.providers.insert(provider.id(), provider);
    }

    pub fn poll(&mut self, id: WidgetId) -> Result<WidgetSnapshot> {
        let provider = self
            .providers
            .get_mut(&id)
            .ok_or_else(|| IskeleError::NotFound(format!("widget {id:?} not registered")))?;
        provider.poll_snapshot()
    }

    pub fn dispatch(&mut self, id: WidgetId, action: WidgetAction) -> Result<()> {
        let provider = self
            .providers
            .get_mut(&id)
            .ok_or_else(|| IskeleError::NotFound(format!("widget {id:?} not registered")))?;
        provider.handle_action(action)
    }

    pub fn registered_ids(&self) -> Vec<WidgetId> {
        self.providers.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_registry_returns_not_found() {
        let mut reg = WidgetRegistry::new();
        assert!(reg.registered_ids().is_empty());
        assert!(reg.poll(WidgetId::Clock).is_err());
    }
}
