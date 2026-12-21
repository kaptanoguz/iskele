//! Background non-blocking polling worker for all 17 non-AI widgets.

use iskele_core::{WidgetAction, WidgetId, WidgetSnapshot};
use iskele_widgets::WidgetRegistry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::warn;

const FAST_WIDGETS: &[WidgetId] = &[
    WidgetId::Clock,
    WidgetId::DayProgress,
    WidgetId::Stopwatch,
    WidgetId::Countdown,
    WidgetId::Focus,
    WidgetId::Media,
];

const MEDIUM_WIDGETS: &[WidgetId] = &[
    WidgetId::SystemStats,
    WidgetId::NetSpeed,
    WidgetId::Audio,
    WidgetId::KeyboardLayout,
    WidgetId::Battery,
    WidgetId::QuickSettings,
    WidgetId::Tray,
    WidgetId::Screenshot,
];

const SLOW_WIDGETS: &[WidgetId] = &[WidgetId::Storage, WidgetId::BluetoothBattery];

/// Shared handle to the background widget polling thread.
pub struct WidgetWorker {
    snapshots: Arc<Mutex<HashMap<WidgetId, WidgetSnapshot>>>,
    action_tx: Sender<(WidgetId, WidgetAction)>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl WidgetWorker {
    /// Spawns the background widget polling thread using [`WidgetRegistry::with_system_defaults`].
    pub fn start() -> Self {
        Self::start_with_weather_city(None)
    }

    /// Spawns the background widget polling thread with an optional Weather widget city override.
    pub fn start_with_weather_city(city: Option<String>) -> Self {
        let snapshots = Arc::new(Mutex::new(HashMap::new()));
        let (action_tx, action_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));

        let snap_clone = Arc::clone(&snapshots);
        let stop_clone = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("iskele-widgets".to_owned())
            .spawn(move || run_worker(city.as_deref(), &snap_clone, &action_rx, &stop_clone))
            .ok();

        Self {
            snapshots,
            action_tx,
            stop,
            join,
        }
    }

    /// Returns a cloned snapshot map for the GTK main thread.
    pub fn snapshot_map(&self) -> HashMap<WidgetId, WidgetSnapshot> {
        self.snapshots
            .lock()
            .map_or_else(|_| HashMap::new(), |guard| guard.clone())
    }

    /// Dispatches an interactive [`WidgetAction`] asynchronously.
    pub fn dispatch(&self, id: WidgetId, action: WidgetAction) {
        let _ = self.action_tx.send((id, action));
    }
}

impl Drop for WidgetWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

fn run_worker(
    weather_city: Option<&str>,
    snapshots: &Arc<Mutex<HashMap<WidgetId, WidgetSnapshot>>>,
    action_rx: &Receiver<(WidgetId, WidgetAction)>,
    stop: &AtomicBool,
) {
    let mut registry = match WidgetRegistry::with_weather_city(weather_city) {
        Ok(reg) => reg,
        Err(err) => {
            warn!("failed to initialize widget registry: {err}");
            return;
        }
    };

    poll_group(&mut registry, FAST_WIDGETS, snapshots);
    poll_group(&mut registry, MEDIUM_WIDGETS, snapshots);
    poll_group(&mut registry, SLOW_WIDGETS, snapshots);
    poll_group(&mut registry, &[WidgetId::Weather], snapshots);

    let mut last_fast = Instant::now();
    let mut last_medium = Instant::now();
    let mut last_slow = Instant::now();
    let mut last_weather = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        match action_rx.recv_timeout(Duration::from_millis(250)) {
            Ok((id, action)) => {
                if let Err(err) = registry.dispatch(id, action) {
                    warn!(?id, "widget action failed: {err}");
                }
                poll_group(&mut registry, &[id], snapshots);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        let now = Instant::now();
        if now.duration_since(last_fast) >= Duration::from_secs(1) {
            poll_group(&mut registry, FAST_WIDGETS, snapshots);
            last_fast = now;
        }
        if now.duration_since(last_medium) >= Duration::from_secs(2) {
            poll_group(&mut registry, MEDIUM_WIDGETS, snapshots);
            last_medium = now;
        }
        if now.duration_since(last_slow) >= Duration::from_secs(10) {
            poll_group(&mut registry, SLOW_WIDGETS, snapshots);
            last_slow = now;
        }
        if now.duration_since(last_weather) >= Duration::from_secs(300) {
            poll_group(&mut registry, &[WidgetId::Weather], snapshots);
            last_weather = now;
        }
    }
}

fn poll_group(
    registry: &mut WidgetRegistry,
    ids: &[WidgetId],
    snapshots: &Arc<Mutex<HashMap<WidgetId, WidgetSnapshot>>>,
) {
    let mut updates = Vec::with_capacity(ids.len());
    for &id in ids {
        if let Ok(snap) = registry.poll(id) {
            updates.push((id, snap));
        }
    }
    if updates.is_empty() {
        return;
    }
    if let Ok(mut guard) = snapshots.lock() {
        for (id, snap) in updates {
            guard.insert(id, snap);
        }
    }
}
