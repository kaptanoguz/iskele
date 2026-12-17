//! Compact and full widget chips rendered inside the dock and optional top strip.

use crate::flyouts::show_widget_flyout;
use crate::widget_worker::WidgetWorker;
use gtk4::prelude::*;
use iskele_core::{MediaPlaybackStatus, WidgetId, WidgetPlacement, WidgetSnapshot};
use std::collections::HashMap;
use std::rc::Rc;

/// Interactive container holding widget chips driven by [`WidgetWorker`].
pub struct WidgetsBar {
    container: gtk4::Box,
    flyout_position: gtk4::PositionType,
    chips: Vec<(
        WidgetPlacement,
        gtk4::Button,
        gtk4::Label,
        Option<gtk4::Box>,
    )>,
}

impl WidgetsBar {
    /// Creates a new widget bar for `placements` with orientation matching the dock/strip.
    pub fn new(
        placements: &[WidgetPlacement],
        orientation: gtk4::Orientation,
        flyout_position: gtk4::PositionType,
        worker: &Rc<WidgetWorker>,
    ) -> Self {
        let container = gtk4::Box::builder()
            .orientation(orientation)
            .spacing(6)
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::Center)
            .build();
        let mut bar = Self {
            container,
            flyout_position,
            chips: Vec::new(),
        };
        bar.set_placements(placements, worker);
        bar
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn set_flyout_position(&mut self, position: gtk4::PositionType) {
        self.flyout_position = position;
    }

    /// Rebuilds the chip widgets when `WidgetPlacement` configuration changes.
    pub fn set_placements(&mut self, placements: &[WidgetPlacement], worker: &Rc<WidgetWorker>) {
        while let Some(child) = self.container.first_child() {
            self.container.remove(&child);
        }
        self.chips.clear();

        for placement in placements.iter().filter(|p| p.enabled) {
            let btn = gtk4::Button::new();
            btn.add_css_class("iskele-chip");
            let row = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(4)
                .build();

            let wave_box = if placement.id == WidgetId::Media {
                let wb = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(2)
                    .valign(gtk4::Align::Center)
                    .build();
                for h in [6, 12, 9, 14] {
                    let b = gtk4::Box::builder()
                        .width_request(3)
                        .height_request(h)
                        .build();
                    b.add_css_class("iskele-wave-bar");
                    wb.append(&b);
                }
                row.append(&wb);
                Some(wb)
            } else {
                None
            };

            let label = gtk4::Label::new(Some(default_label(placement.id)));
            row.append(&label);
            btn.set_child(Some(&row));

            let wid = placement.id;
            let worker_click = Rc::clone(worker);
            let pos = self.flyout_position;
            btn.connect_clicked(move |b| {
                let snaps = worker_click.snapshot_map();
                show_widget_flyout(b, None, pos, wid, &snaps, &worker_click);
            });

            self.container.append(&btn);
            self.chips.push((placement.clone(), btn, label, wave_box));
        }
    }

    /// Refreshes chip text and compact media waveform bars from latest snapshots.
    pub fn update_snapshots<S: std::hash::BuildHasher>(
        &self,
        snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    ) {
        for (placement, _btn, label, wave_box) in &self.chips {
            let text = format_chip_text(
                placement.id,
                placement.compact,
                snapshots.get(&placement.id),
            );
            label.set_text(&text);

            if let Some(wb) = wave_box
                && let Some(WidgetSnapshot::Media(m)) = snapshots.get(&WidgetId::Media)
            {
                let playing = m.status == MediaPlaybackStatus::Playing;
                wb.set_visible(playing || !m.waveform_bars.is_empty());
                let mut child = wb.first_child();
                let mut idx = 0_usize;
                while let Some(c) = child {
                    let level = m.waveform_bars.get(idx).copied().unwrap_or(0.35);
                    let px = if playing {
                        (4.0 + level.clamp(0.0, 1.0) * 12.0).round() as i32
                    } else {
                        4
                    };
                    c.set_height_request(px);
                    child = c.next_sibling();
                    idx += 1;
                }
            }
        }
    }
}

fn default_label(id: WidgetId) -> &'static str {
    match id {
        WidgetId::Clock => "--:--",
        WidgetId::Weather => "--°",
        WidgetId::DayProgress => "Day",
        WidgetId::Stopwatch => "00:00",
        WidgetId::Countdown => "Timer",
        WidgetId::Focus => "Focus",
        WidgetId::SystemStats => "CPU",
        WidgetId::NetSpeed => "Net",
        WidgetId::Battery => "Bat",
        WidgetId::BluetoothBattery => "BT",
        WidgetId::Storage => "Disk",
        WidgetId::Media => "♪",
        WidgetId::Audio => "🔊",
        WidgetId::QuickSettings => "⚙",
        WidgetId::KeyboardLayout => "KB",
        WidgetId::Screenshot => "📷",
        WidgetId::Tray => "Tray",
    }
}

/// Formats compact or standard summary text for a widget chip.
pub fn format_chip_text(id: WidgetId, compact: bool, snapshot: Option<&WidgetSnapshot>) -> String {
    let Some(snap) = snapshot else {
        return default_label(id).to_owned();
    };
    match snap {
        WidgetSnapshot::Clock(c) => {
            if compact {
                c.formatted_time.clone()
            } else {
                format!("{} · {}", c.formatted_time, c.formatted_date)
            }
        }
        WidgetSnapshot::Weather(w) => {
            if compact {
                format!("{:.0}°", w.temperature_c)
            } else {
                format!("{:.0}° {}", w.temperature_c, w.summary)
            }
        }
        WidgetSnapshot::DayProgress(d) => format!("{:.0}%", d.day_progress_ratio * 100.0),
        WidgetSnapshot::Stopwatch(s) => {
            let sec = s.elapsed_ms / 1000;
            format!("{:02}:{:02}", sec / 60, sec % 60)
        }
        WidgetSnapshot::Countdown(c) => {
            format!("{:02}:{:02}", c.remaining_secs / 60, c.remaining_secs % 60)
        }
        WidgetSnapshot::Focus(f) => {
            format!("{:02}:{:02}", f.remaining_secs / 60, f.remaining_secs % 60)
        }
        WidgetSnapshot::SystemStats(s) => format!("CPU {:.0}%", s.cpu_percent),
        WidgetSnapshot::NetSpeed(n) => {
            format!("↓{:.0}K", n.rx_bytes_per_sec as f64 / 1024.0)
        }
        WidgetSnapshot::Battery(b) => {
            if b.present {
                format!("🔋{:.0}%", b.percentage)
            } else {
                "AC".to_owned()
            }
        }
        WidgetSnapshot::BluetoothBattery(bt) => {
            let count = bt.devices.iter().filter(|d| d.connected).count();
            format!("BT {count}")
        }
        WidgetSnapshot::Storage(st) => st.mounts.first().map_or_else(
            || "Disk".to_owned(),
            |m| {
                let pct = if m.total_bytes > 0 {
                    (m.used_bytes as f64 / m.total_bytes as f64) * 100.0
                } else {
                    0.0
                };
                format!("{pct:.0}%")
            },
        ),
        WidgetSnapshot::Media(m) => {
            if m.title.is_empty() {
                "♪".to_owned()
            } else if compact {
                let short: String = m.title.chars().take(12).collect();
                short
            } else {
                let short: String = format!("{} — {}", m.title, m.artist)
                    .chars()
                    .take(24)
                    .collect();
                short
            }
        }
        WidgetSnapshot::Audio(a) => {
            if a.muted {
                "🔇".to_owned()
            } else {
                format!("🔊{:.0}%", a.volume_percent)
            }
        }
        WidgetSnapshot::QuickSettings(q) => if q.wifi_enabled { "📶 ⚙" } else { "⚙" }.to_owned(),
        WidgetSnapshot::KeyboardLayout(k) => k.current_short.to_uppercase(),
        WidgetSnapshot::Screenshot(_) => "📷".to_owned(),
        WidgetSnapshot::Tray(t) => format!("Tray {}", t.items.len()),
    }
}
