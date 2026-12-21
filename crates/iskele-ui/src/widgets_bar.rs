//! CoolDock-style modular widget cards rendered inside the dock and compact chips for the top strip.

use crate::flyouts::{WidgetFlyoutContext, show_widget_flyout_with_context};
use crate::theme_runtime::ThemeCairoColors;
use crate::widget_worker::WidgetWorker;
use gtk4::cairo;
use gtk4::gdk;
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::prelude::*;
use iskele_core::{
    BatteryStatus, FocusPhase, MediaPlaybackStatus, ScreenshotMode, WidgetAction, WidgetId,
    WidgetPlacement, WidgetSnapshot,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;

const HISTORY_LEN: usize = 24;

#[derive(Default)]
struct TelemetryHistory {
    cpu: VecDeque<f32>,
    rx: VecDeque<u64>,
    tx: VecDeque<u64>,
}

impl TelemetryHistory {
    fn push_cpu(&mut self, value: f32) {
        if self.cpu.len() >= HISTORY_LEN {
            self.cpu.pop_front();
        }
        self.cpu.push_back(value.clamp(0.0, 100.0));
    }

    fn push_net(&mut self, rx: u64, tx: u64) {
        if self.rx.len() >= HISTORY_LEN {
            self.rx.pop_front();
        }
        if self.tx.len() >= HISTORY_LEN {
            self.tx.pop_front();
        }
        self.rx.push_back(rx);
        self.tx.push_back(tx);
    }
}

#[derive(Clone)]
enum CardHandle {
    Chip {
        placement: WidgetPlacement,
        label: gtk4::Label,
        wave_box: Option<gtk4::Box>,
    },
    Clock {
        compact: bool,
        time_lbl: gtk4::Label,
        date_lbl: Option<gtk4::Label>,
    },
    Weather {
        compact: bool,
        icon_lbl: gtk4::Label,
        temp_lbl: gtk4::Label,
        sub_lbl: Option<gtk4::Label>,
    },
    SystemStats {
        state: Rc<RefCell<SystemStatsRender>>,
        area: gtk4::DrawingArea,
    },
    NetSpeed {
        state: Rc<RefCell<NetSpeedRender>>,
        area: gtk4::DrawingArea,
    },
    Battery {
        state: Rc<RefCell<BatteryRender>>,
        area: gtk4::DrawingArea,
    },
    Storage {
        state: Rc<RefCell<f32>>,
        area: gtk4::DrawingArea,
    },
    DayProgress {
        state: Rc<RefCell<f32>>,
        area: gtk4::DrawingArea,
    },
    MediaFull {
        art_pic: gtk4::Picture,
        art_badge: gtk4::Box,
        cached_art: Rc<RefCell<Option<PathBuf>>>,
        title_lbl: gtk4::Label,
        artist_lbl: gtk4::Label,
        progress_ratio: Rc<RefCell<f32>>,
        progress_area: gtk4::DrawingArea,
        play_btn: gtk4::Button,
    },
    MediaCompact {
        wave_box: gtk4::Box,
        title_lbl: gtk4::Label,
        play_btn: gtk4::Button,
    },
    QuickSettings {
        wifi_btn: gtk4::Button,
        bt_btn: gtk4::Button,
        dnd_btn: gtk4::Button,
        more_btn: gtk4::Button,
    },
    Focus {
        phase_lbl: gtk4::Label,
        time_lbl: gtk4::Label,
        toggle_btn: gtk4::Button,
    },
    Stopwatch {
        time_lbl: gtk4::Label,
        toggle_btn: gtk4::Button,
    },
    Countdown {
        time_lbl: gtk4::Label,
        toggle_btn: gtk4::Button,
    },
    Audio {
        icon_img: gtk4::Image,
        pct_lbl: gtk4::Label,
    },
    KeyboardLayout {
        code_lbl: gtk4::Label,
    },
    BluetoothBattery {
        text_lbl: gtk4::Label,
    },
    Tray {
        text_lbl: gtk4::Label,
    },
    Static,
}

#[derive(Default)]
struct SystemStatsRender {
    cpu_pct: f32,
    ram_pct: f32,
    history: Vec<f32>,
}

#[derive(Default)]
struct NetSpeedRender {
    rx_bps: u64,
    tx_bps: u64,
    rx_hist: Vec<u64>,
    tx_hist: Vec<u64>,
}

#[derive(Default)]
struct BatteryRender {
    present: bool,
    pct: f32,
    charging: bool,
}

type OptionalActionSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type OptionalCitySlot = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

#[derive(Clone)]
struct FlyoutEnv {
    colors: Rc<Cell<ThemeCairoColors>>,
    history: Rc<RefCell<TelemetryHistory>>,
    on_open_settings: OptionalActionSlot,
    on_open_setup: OptionalActionSlot,
    on_set_weather_city: OptionalCitySlot,
}

impl FlyoutEnv {
    fn snapshot_context(&self) -> WidgetFlyoutContext {
        let hist = self.history.borrow();
        let colors = self.colors.get();
        WidgetFlyoutContext {
            is_dark: colors.is_dark,
            colors,
            cpu_history: hist.cpu.iter().copied().collect(),
            rx_history: hist.rx.iter().copied().collect(),
            tx_history: hist.tx.iter().copied().collect(),
            on_open_settings: self.on_open_settings.borrow().clone(),
            on_open_setup: self.on_open_setup.borrow().clone(),
            on_set_weather_city: self.on_set_weather_city.borrow().clone(),
        }
    }
}

/// Interactive container holding CoolDock-style modular cards (or compact chips for the top strip).
pub struct WidgetsBar {
    container: gtk4::Box,
    orientation: gtk4::Orientation,
    flyout_position: gtk4::PositionType,
    strip_mode: bool,
    colors: Rc<Cell<ThemeCairoColors>>,
    on_open_settings: OptionalActionSlot,
    on_open_setup: OptionalActionSlot,
    on_set_weather_city: OptionalCitySlot,
    history: Rc<RefCell<TelemetryHistory>>,
    cards: Vec<CardHandle>,
    built_placements: Vec<WidgetPlacement>,
    built_orientation: gtk4::Orientation,
    built_flyout_position: gtk4::PositionType,
    has_built: bool,
}

impl WidgetsBar {
    /// Creates a CoolDock-style modular widget bar for the floating dock.
    pub fn new(
        placements: &[WidgetPlacement],
        orientation: gtk4::Orientation,
        flyout_position: gtk4::PositionType,
        worker: &Rc<WidgetWorker>,
    ) -> Self {
        let container = gtk4::Box::builder()
            .orientation(orientation)
            .spacing(4)
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::Center)
            .build();
        let mut bar = Self {
            container,
            orientation,
            flyout_position,
            strip_mode: false,
            colors: Rc::new(Cell::new(ThemeCairoColors::default())),
            on_open_settings: Rc::new(RefCell::new(None)),
            on_open_setup: Rc::new(RefCell::new(None)),
            on_set_weather_city: Rc::new(RefCell::new(None)),
            history: Rc::new(RefCell::new(TelemetryHistory::default())),
            cards: Vec::new(),
            built_placements: Vec::new(),
            built_orientation: orientation,
            built_flyout_position: flyout_position,
            has_built: false,
        };
        bar.set_placements(placements, worker);
        bar
    }

    /// Creates a compact inline chip bar suitable for the narrow 30px top status strip.
    pub fn new_strip(
        placements: &[WidgetPlacement],
        flyout_position: gtk4::PositionType,
        worker: &Rc<WidgetWorker>,
    ) -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::Center)
            .build();
        let mut bar = Self {
            container,
            orientation: gtk4::Orientation::Horizontal,
            flyout_position,
            strip_mode: true,
            colors: Rc::new(Cell::new(ThemeCairoColors::default())),
            on_open_settings: Rc::new(RefCell::new(None)),
            on_open_setup: Rc::new(RefCell::new(None)),
            on_set_weather_city: Rc::new(RefCell::new(None)),
            history: Rc::new(RefCell::new(TelemetryHistory::default())),
            cards: Vec::new(),
            built_placements: Vec::new(),
            built_orientation: gtk4::Orientation::Horizontal,
            built_flyout_position: flyout_position,
            has_built: false,
        };
        bar.set_placements(placements, worker);
        bar
    }

    /// Sets optional callbacks wired into QuickSettings flyout footer buttons.
    pub fn set_shell_actions(
        &self,
        on_open_settings: Option<Rc<dyn Fn()>>,
        on_open_setup: Option<Rc<dyn Fn()>>,
    ) {
        *self.on_open_settings.borrow_mut() = on_open_settings;
        *self.on_open_setup.borrow_mut() = on_open_setup;
    }

    /// Sets an optional callback wired into the Weather flyout city selector.
    pub fn set_weather_city_handler(&self, on_set_weather_city: Option<Rc<dyn Fn(String)>>) {
        *self.on_set_weather_city.borrow_mut() = on_set_weather_city;
    }

    fn flyout_env(&self) -> FlyoutEnv {
        FlyoutEnv {
            colors: Rc::clone(&self.colors),
            history: Rc::clone(&self.history),
            on_open_settings: Rc::clone(&self.on_open_settings),
            on_open_setup: Rc::clone(&self.on_open_setup),
            on_set_weather_city: Rc::clone(&self.on_set_weather_city),
        }
    }

    /// Updates theme polarity for Cairo-rendered gauges, sparklines, and dot-matrix grids.
    pub fn set_dark_mode(&self, is_dark: bool) {
        let mut next = self.colors.get();
        next.is_dark = is_dark;
        self.set_theme_colors(next);
    }

    /// Updates full active theme palette for Cairo-rendered gauges, sparklines, and flyouts.
    pub fn set_theme_colors(&self, colors: ThemeCairoColors) {
        if self.colors.get() != colors {
            self.colors.set(colors);
            for card in &self.cards {
                match card {
                    CardHandle::SystemStats { area, .. }
                    | CardHandle::NetSpeed { area, .. }
                    | CardHandle::Battery { area, .. }
                    | CardHandle::Storage { area, .. }
                    | CardHandle::DayProgress { area, .. }
                    | CardHandle::MediaFull {
                        progress_area: area,
                        ..
                    } => area.queue_draw(),
                    _ => {}
                }
            }
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn set_flyout_position(&mut self, position: gtk4::PositionType) {
        self.flyout_position = position;
    }

    pub fn set_orientation(&mut self, orientation: gtk4::Orientation) {
        self.orientation = orientation;
        self.container.set_orientation(orientation);
    }

    /// Rebuilds widget cards when `WidgetPlacement` configuration changes.
    pub fn set_placements(&mut self, placements: &[WidgetPlacement], worker: &Rc<WidgetWorker>) {
        let enabled: Vec<WidgetPlacement> =
            placements.iter().filter(|p| p.enabled).cloned().collect();
        if self.has_built
            && self.built_placements == enabled
            && self.built_orientation == self.orientation
            && self.built_flyout_position == self.flyout_position
        {
            return;
        }

        while let Some(child) = self.container.first_child() {
            unparent_descendant_popovers(&child);
            self.container.remove(&child);
        }
        self.cards.clear();

        let is_horizontal = self.orientation == gtk4::Orientation::Horizontal;
        for placement in &enabled {
            let (root, handle) = if self.strip_mode || !is_horizontal {
                self.build_compact_chip(placement, worker)
            } else {
                self.build_modular_card(placement, worker)
            };
            self.container.append(&root);
            self.cards.push(handle);
        }

        self.built_placements = enabled;
        self.built_orientation = self.orientation;
        self.built_flyout_position = self.flyout_position;
        self.has_built = true;
    }

    /// Refreshes all cards/chips and updates telemetry sparkline histories from latest snapshots.
    pub fn update_snapshots<S: std::hash::BuildHasher>(
        &self,
        snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    ) {
        {
            let mut hist = self.history.borrow_mut();
            if let Some(WidgetSnapshot::SystemStats(s)) = snapshots.get(&WidgetId::SystemStats) {
                hist.push_cpu(s.cpu_percent);
            }
            if let Some(WidgetSnapshot::NetSpeed(n)) = snapshots.get(&WidgetId::NetSpeed) {
                hist.push_net(n.rx_bytes_per_sec, n.tx_bytes_per_sec);
            }
        }

        for card in &self.cards {
            match card {
                CardHandle::Chip {
                    placement,
                    label,
                    wave_box,
                } => {
                    let text = format_chip_text(
                        placement.id,
                        placement.compact,
                        snapshots.get(&placement.id),
                    );
                    label.set_text(&text);
                    if let Some(wb) = wave_box
                        && let Some(WidgetSnapshot::Media(m)) = snapshots.get(&WidgetId::Media)
                    {
                        update_wave_bars(
                            wb,
                            m.status == MediaPlaybackStatus::Playing,
                            &m.waveform_bars,
                        );
                    }
                }
                CardHandle::Clock {
                    compact,
                    time_lbl,
                    date_lbl,
                } => {
                    if let Some(WidgetSnapshot::Clock(c)) = snapshots.get(&WidgetId::Clock) {
                        time_lbl.set_text(&c.formatted_time);
                        if !*compact && let Some(dl) = date_lbl {
                            let day_short: String = c.weekday.chars().take(3).collect();
                            dl.set_text(&format!("{day_short} · {}", c.formatted_date));
                        }
                    }
                }
                CardHandle::Weather {
                    compact,
                    icon_lbl,
                    temp_lbl,
                    sub_lbl,
                } => {
                    if let Some(WidgetSnapshot::Weather(w)) = snapshots.get(&WidgetId::Weather) {
                        icon_lbl.set_text(weather_icon_symbol(w.weather_code));
                        temp_lbl.set_text(&format!("{:.0}°", w.temperature_c));
                        if !*compact && let Some(sl) = sub_lbl {
                            sl.set_text(&format!("{:.0} km/h", w.wind_kmh));
                        }
                    }
                }
                CardHandle::SystemStats { state, area } => {
                    if let Some(WidgetSnapshot::SystemStats(s)) =
                        snapshots.get(&WidgetId::SystemStats)
                    {
                        let ram_pct = if s.memory_total_bytes > 0 {
                            (s.memory_used_bytes as f64 / s.memory_total_bytes as f64 * 100.0)
                                as f32
                        } else {
                            0.0
                        };
                        let mut render = state.borrow_mut();
                        render.cpu_pct = s.cpu_percent.clamp(0.0, 100.0);
                        render.ram_pct = ram_pct.clamp(0.0, 100.0);
                        render.history = self.history.borrow().cpu.iter().copied().collect();
                        area.queue_draw();
                    }
                }
                CardHandle::NetSpeed { state, area } => {
                    if let Some(WidgetSnapshot::NetSpeed(n)) = snapshots.get(&WidgetId::NetSpeed) {
                        let mut render = state.borrow_mut();
                        render.rx_bps = n.rx_bytes_per_sec;
                        render.tx_bps = n.tx_bytes_per_sec;
                        let hist = self.history.borrow();
                        render.rx_hist = hist.rx.iter().copied().collect();
                        render.tx_hist = hist.tx.iter().copied().collect();
                        area.queue_draw();
                    }
                }
                CardHandle::Battery { state, area } => {
                    if let Some(WidgetSnapshot::Battery(b)) = snapshots.get(&WidgetId::Battery) {
                        let mut render = state.borrow_mut();
                        render.present = b.present;
                        render.pct = b.percentage.clamp(0.0, 100.0);
                        render.charging = b.status == BatteryStatus::Charging;
                        area.queue_draw();
                    }
                }
                CardHandle::Storage { state, area } => {
                    if let Some(WidgetSnapshot::Storage(st)) = snapshots.get(&WidgetId::Storage)
                        && let Some(m) = st.mounts.first()
                    {
                        let pct = if m.total_bytes > 0 {
                            (m.used_bytes as f64 / m.total_bytes as f64 * 100.0) as f32
                        } else {
                            0.0
                        };
                        *state.borrow_mut() = pct.clamp(0.0, 100.0);
                        area.queue_draw();
                    }
                }
                CardHandle::DayProgress { state, area } => {
                    if let Some(WidgetSnapshot::DayProgress(d)) =
                        snapshots.get(&WidgetId::DayProgress)
                    {
                        *state.borrow_mut() = d.day_progress_ratio.clamp(0.0, 1.0);
                        area.queue_draw();
                    }
                }
                CardHandle::MediaFull {
                    art_pic,
                    art_badge,
                    cached_art,
                    title_lbl,
                    artist_lbl,
                    progress_ratio,
                    progress_area,
                    play_btn,
                } => {
                    if let Some(WidgetSnapshot::Media(m)) = snapshots.get(&WidgetId::Media) {
                        let playing = m.status == MediaPlaybackStatus::Playing;
                        if m.title.is_empty() {
                            title_lbl.set_text("Nothing playing");
                            artist_lbl.set_text("Media");
                        } else {
                            title_lbl.set_text(&m.title);
                            artist_lbl.set_text(if m.artist.is_empty() {
                                &m.player_name
                            } else {
                                &m.artist
                            });
                        }
                        let ratio = if m.duration_secs > 0 {
                            (m.position_secs as f32 / m.duration_secs as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        *progress_ratio.borrow_mut() = ratio;
                        progress_area.queue_draw();

                        play_btn.set_icon_name(if playing {
                            "media-playback-pause-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        });

                        if *cached_art.borrow() != m.art_path {
                            cached_art.borrow_mut().clone_from(&m.art_path);
                            let loaded = m.art_path.as_deref().and_then(|path| {
                                Pixbuf::from_file_at_scale(path, 60, 60, true)
                                    .ok()
                                    .map(|pb| gdk::Texture::for_pixbuf(&pb))
                            });
                            if let Some(tex) = loaded {
                                art_pic.set_paintable(Some(&tex));
                                art_pic.set_visible(true);
                                art_badge.set_visible(false);
                            } else {
                                art_pic.set_visible(false);
                                art_badge.set_visible(true);
                            }
                        }
                    }
                }
                CardHandle::MediaCompact {
                    wave_box,
                    title_lbl,
                    play_btn,
                } => {
                    if let Some(WidgetSnapshot::Media(m)) = snapshots.get(&WidgetId::Media) {
                        let playing = m.status == MediaPlaybackStatus::Playing;
                        update_wave_bars(wb_ref(wave_box), playing, &m.waveform_bars);
                        let text = if m.title.is_empty() {
                            "Media".to_owned()
                        } else {
                            m.title.chars().take(12).collect()
                        };
                        title_lbl.set_text(&text);
                        play_btn.set_icon_name(if playing {
                            "media-playback-pause-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        });
                    }
                }
                CardHandle::QuickSettings {
                    wifi_btn,
                    bt_btn,
                    dnd_btn,
                    more_btn,
                } => {
                    if let Some(WidgetSnapshot::QuickSettings(q)) =
                        snapshots.get(&WidgetId::QuickSettings)
                    {
                        toggle_class(wifi_btn, "iskele-toggle-blue", q.wifi_enabled);
                        toggle_class(bt_btn, "iskele-toggle-blue", q.bluetooth_enabled);
                        toggle_class(dnd_btn, "iskele-toggle-amber", q.dnd_enabled);
                        if let Some(ssid) = &q.wifi_ssid {
                            wifi_btn.set_tooltip_text(Some(&format!("Wi-Fi: {ssid}")));
                        } else {
                            wifi_btn.set_tooltip_text(Some(if q.wifi_enabled {
                                "Wi-Fi: On"
                            } else {
                                "Wi-Fi: Off"
                            }));
                        }
                        more_btn.set_tooltip_text(Some("Quick Settings & Brightness"));
                    }
                }
                CardHandle::Focus {
                    phase_lbl,
                    time_lbl,
                    toggle_btn,
                } => {
                    if let Some(WidgetSnapshot::Focus(f)) = snapshots.get(&WidgetId::Focus) {
                        let active = f.phase != FocusPhase::Idle;
                        let p_text = match f.phase {
                            FocusPhase::Idle => format!("Focus · #{}", f.completed_sessions),
                            FocusPhase::Work => format!("Focus · {}", f.completed_sessions + 1),
                            FocusPhase::ShortBreak => "Break".to_owned(),
                            FocusPhase::LongBreak => "Long break".to_owned(),
                        };
                        phase_lbl.set_text(&p_text);
                        time_lbl.set_text(&format!(
                            "{:02}:{:02}",
                            f.remaining_secs / 60,
                            f.remaining_secs % 60
                        ));
                        toggle_btn.set_icon_name(if active {
                            "media-playback-stop-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        });
                        toggle_class(toggle_btn, "iskele-toggle-red", active);
                        toggle_class(toggle_btn, "iskele-toggle-green", !active);
                    }
                }
                CardHandle::Stopwatch {
                    time_lbl,
                    toggle_btn,
                } => {
                    if let Some(WidgetSnapshot::Stopwatch(s)) = snapshots.get(&WidgetId::Stopwatch)
                    {
                        let total_s = s.elapsed_ms / 1000;
                        let tenths = (s.elapsed_ms % 1000) / 100;
                        time_lbl.set_text(&format!(
                            "{:02}:{:02}.{tenths}",
                            total_s / 60,
                            total_s % 60
                        ));
                        toggle_btn.set_icon_name(if s.running {
                            "media-playback-pause-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        });
                        toggle_class(toggle_btn, "iskele-toggle-amber", s.running);
                        toggle_class(toggle_btn, "iskele-toggle-blue", !s.running);
                    }
                }
                CardHandle::Countdown {
                    time_lbl,
                    toggle_btn,
                } => {
                    if let Some(WidgetSnapshot::Countdown(c)) = snapshots.get(&WidgetId::Countdown)
                    {
                        time_lbl.set_text(&format!(
                            "{:02}:{:02}",
                            c.remaining_secs / 60,
                            c.remaining_secs % 60
                        ));
                        toggle_btn.set_icon_name(if c.running {
                            "media-playback-pause-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        });
                        toggle_class(toggle_btn, "iskele-toggle-amber", c.running);
                        toggle_class(toggle_btn, "iskele-toggle-blue", !c.running);
                    }
                }
                CardHandle::Audio { icon_img, pct_lbl } => {
                    if let Some(WidgetSnapshot::Audio(a)) = snapshots.get(&WidgetId::Audio) {
                        if a.muted {
                            icon_img.set_icon_name(Some("audio-volume-muted-symbolic"));
                            pct_lbl.set_text("Mute");
                        } else {
                            let icon = if a.volume_percent >= 66.0 {
                                "audio-volume-high-symbolic"
                            } else if a.volume_percent >= 33.0 {
                                "audio-volume-medium-symbolic"
                            } else {
                                "audio-volume-low-symbolic"
                            };
                            icon_img.set_icon_name(Some(icon));
                            pct_lbl.set_text(&format!("{:.0}%", a.volume_percent));
                        }
                    }
                }
                CardHandle::KeyboardLayout { code_lbl } => {
                    if let Some(WidgetSnapshot::KeyboardLayout(k)) =
                        snapshots.get(&WidgetId::KeyboardLayout)
                    {
                        code_lbl.set_text(&k.current_short.to_uppercase());
                    }
                }
                CardHandle::BluetoothBattery { text_lbl } => {
                    if let Some(WidgetSnapshot::BluetoothBattery(bt)) =
                        snapshots.get(&WidgetId::BluetoothBattery)
                    {
                        let connected: Vec<_> = bt.devices.iter().filter(|d| d.connected).collect();
                        if let Some(pct) = connected.iter().find_map(|d| d.percentage) {
                            text_lbl.set_text(&format!("{pct}%"));
                        } else {
                            text_lbl.set_text(&format!("{}", connected.len()));
                        }
                    }
                }
                CardHandle::Tray { text_lbl } => {
                    if let Some(WidgetSnapshot::Tray(t)) = snapshots.get(&WidgetId::Tray) {
                        text_lbl.set_text(&format!("{}", t.items.len()));
                    }
                }
                CardHandle::Static => {}
            }
        }
    }

    fn build_compact_chip(
        &self,
        placement: &WidgetPlacement,
        worker: &Rc<WidgetWorker>,
    ) -> (gtk4::Widget, CardHandle) {
        let btn = gtk4::Button::new();
        btn.add_css_class("iskele-chip");
        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .build();

        let wave_box = if placement.id == WidgetId::Media {
            let wb = make_wave_box();
            row.append(&wb);
            Some(wb)
        } else {
            None
        };

        let label = gtk4::Label::new(Some(default_label(placement.id)));
        row.append(&label);
        btn.set_child(Some(&row));

        wire_flyout(
            &btn,
            placement.id,
            self.flyout_position,
            worker,
            self.flyout_env(),
        );
        (
            btn.upcast(),
            CardHandle::Chip {
                placement: placement.clone(),
                label,
                wave_box,
            },
        )
    }

    fn build_modular_card(
        &self,
        placement: &WidgetPlacement,
        worker: &Rc<WidgetWorker>,
    ) -> (gtk4::Widget, CardHandle) {
        let pos = self.flyout_position;
        let colors = Rc::clone(&self.colors);
        let env = self.flyout_env();
        match placement.id {
            WidgetId::Clock => build_clock_card(placement.compact, pos, worker, env),
            WidgetId::Weather => build_weather_card(placement.compact, pos, worker, env),
            WidgetId::SystemStats => {
                build_system_stats_card(placement.compact, pos, worker, colors, env)
            }
            WidgetId::NetSpeed => build_net_speed_card(pos, worker, colors, env),
            WidgetId::Battery => build_battery_card(pos, worker, colors, env),
            WidgetId::Storage => build_storage_card(pos, worker, colors, env),
            WidgetId::DayProgress => build_day_progress_card(pos, worker, colors, env),
            WidgetId::Media => {
                if placement.compact {
                    build_media_compact_card(pos, worker, env)
                } else {
                    build_media_full_card(pos, worker, colors, env)
                }
            }
            WidgetId::QuickSettings => build_quick_settings_card(pos, worker, env),
            WidgetId::Screenshot => build_screenshot_card(worker),
            WidgetId::Focus => build_focus_card(pos, worker, env),
            WidgetId::Stopwatch => build_stopwatch_card(pos, worker, env),
            WidgetId::Countdown => build_countdown_card(pos, worker, env),
            WidgetId::Audio => build_audio_card(pos, worker, env),
            WidgetId::KeyboardLayout => build_keyboard_card(worker),
            WidgetId::BluetoothBattery => build_bt_battery_card(pos, worker, env),
            WidgetId::Tray => build_tray_card(pos, worker, env),
        }
    }
}

fn unparent_descendant_popovers(root: &gtk4::Widget) {
    let mut child = root.first_child();
    while let Some(c) = child {
        let next = c.next_sibling();
        if let Some(pop) = c.downcast_ref::<gtk4::Popover>() {
            pop.popdown();
            if pop.parent().is_some() {
                pop.unparent();
            }
        } else {
            unparent_descendant_popovers(&c);
        }
        child = next;
    }
}

fn wb_ref(wb: &gtk4::Box) -> &gtk4::Box {
    wb
}

fn make_wave_box() -> gtk4::Box {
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
    wb
}

fn update_wave_bars(wb: &gtk4::Box, playing: bool, bars: &[f32]) {
    wb.set_visible(playing || !bars.is_empty());
    let mut child = wb.first_child();
    let mut idx = 0_usize;
    while let Some(c) = child {
        let level = bars.get(idx).copied().unwrap_or(0.35);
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

fn toggle_class(widget: &impl IsA<gtk4::Widget>, class: &str, active: bool) {
    if active {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn wire_flyout(
    btn: &gtk4::Button,
    wid: WidgetId,
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) {
    let w = Rc::clone(worker);
    btn.connect_clicked(move |b| {
        let snaps = w.snapshot_map();
        let ctx = env.snapshot_context();
        show_widget_flyout_with_context(b, None, pos, wid, &snaps, &w, &ctx);
    });
}

fn make_card_button() -> gtk4::Button {
    let btn = gtk4::Button::new();
    btn.add_css_class("iskele-wcard");
    btn.set_valign(gtk4::Align::Center);
    btn
}

fn make_card_box(spacing: i32) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(spacing)
        .valign(gtk4::Align::Center)
        .build();
    b.add_css_class("iskele-wcard");
    b
}

fn make_pill_icon_btn(icon_name: &str, tooltip: &str) -> gtk4::Button {
    let btn = gtk4::Button::from_icon_name(icon_name);
    btn.add_css_class("iskele-pill-btn");
    btn.set_valign(gtk4::Align::Center);
    btn.set_tooltip_text(Some(tooltip));
    btn
}

fn build_clock_card(
    compact: bool,
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Clock & Calendar"));
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(0)
        .valign(gtk4::Align::Center)
        .build();

    let time_lbl = gtk4::Label::new(Some("--:--"));
    time_lbl.add_css_class("iskele-wcard-big");
    time_lbl.set_xalign(0.5);
    col.append(&time_lbl);

    let date_lbl = if compact {
        None
    } else {
        let dl = gtk4::Label::new(Some("Today"));
        dl.add_css_class("iskele-wcard-sub");
        dl.set_xalign(0.5);
        col.append(&dl);
        Some(dl)
    };

    btn.set_child(Some(&col));
    wire_flyout(&btn, WidgetId::Clock, pos, worker, env);
    (
        btn.upcast(),
        CardHandle::Clock {
            compact,
            time_lbl,
            date_lbl,
        },
    )
}

fn build_weather_card(
    compact: bool,
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Weather Forecast"));
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk4::Align::Center)
        .build();

    let icon_lbl = gtk4::Label::new(Some("⛅"));
    row.append(&icon_lbl);

    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(0)
        .valign(gtk4::Align::Center)
        .build();
    let temp_lbl = gtk4::Label::new(Some("--°"));
    temp_lbl.add_css_class("iskele-wcard-big");
    temp_lbl.set_xalign(0.0);
    col.append(&temp_lbl);

    let sub_lbl = if compact {
        None
    } else {
        let sl = gtk4::Label::new(Some("-- km/h"));
        sl.add_css_class("iskele-wcard-sub");
        sl.set_xalign(0.0);
        col.append(&sl);
        Some(sl)
    };

    row.append(&col);
    btn.set_child(Some(&row));
    wire_flyout(&btn, WidgetId::Weather, pos, worker, env);
    (
        btn.upcast(),
        CardHandle::Weather {
            compact,
            icon_lbl,
            temp_lbl,
            sub_lbl,
        },
    )
}

fn build_system_stats_card(
    compact: bool,
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    colors: Rc<Cell<ThemeCairoColors>>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("System & Telemetry (CPU, RAM, Network, Disk)"));
    let state = Rc::new(RefCell::new(SystemStatsRender::default()));
    let width = if compact { 62 } else { 98 };
    let area = gtk4::DrawingArea::builder()
        .content_width(width)
        .content_height(30)
        .build();

    let st_draw = Rc::clone(&state);
    area.set_draw_func(move |_da, cr, w, h| {
        let st = st_draw.borrow();
        let pal = colors.get();
        let wf = f64::from(w);
        let hf = f64::from(h);
        let cpu_col = if st.cpu_pct >= 85.0 {
            pal.urgent
        } else {
            pal.accent
        };
        if compact {
            draw_ring_gauge(
                cr,
                14.5,
                hf * 0.5,
                12.0,
                st.cpu_pct / 100.0,
                cpu_col,
                &format!("{:.0}", st.cpu_pct),
                "CPU",
                &pal,
            );
            draw_ring_gauge(
                cr,
                wf - 14.5,
                hf * 0.5,
                12.0,
                st.ram_pct / 100.0,
                pal.secondary,
                &format!("{:.0}", st.ram_pct),
                "RAM",
                &pal,
            );
        } else {
            let spark_w = (wf - 34.0).max(36.0);
            draw_sparkline_area(
                cr,
                0.0,
                0.0,
                spark_w,
                hf,
                &st.history,
                cpu_col,
                "CPU",
                &format!("{:.0}%", st.cpu_pct),
                &pal,
            );
            draw_ring_gauge(
                cr,
                wf - 14.5,
                hf * 0.5,
                12.0,
                st.ram_pct / 100.0,
                pal.secondary,
                &format!("{:.0}", st.ram_pct),
                "RAM",
                &pal,
            );
        }
    });

    btn.set_child(Some(&area));
    wire_flyout(&btn, WidgetId::SystemStats, pos, worker, env);
    (btn.upcast(), CardHandle::SystemStats { state, area })
}

fn build_net_speed_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    colors: Rc<Cell<ThemeCairoColors>>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Network Speed"));
    let state = Rc::new(RefCell::new(NetSpeedRender::default()));
    let area = gtk4::DrawingArea::builder()
        .content_width(90)
        .content_height(34)
        .build();

    let st_draw = Rc::clone(&state);
    area.set_draw_func(move |_da, cr, w, h| {
        let st = st_draw.borrow();
        let wf = f64::from(w);
        let hf = f64::from(h);
        let pal = colors.get();
        draw_net_sparkline(
            cr,
            wf,
            hf,
            &st.rx_hist,
            &st.tx_hist,
            st.rx_bps,
            st.tx_bps,
            &pal,
        );
    });

    btn.set_child(Some(&area));
    wire_flyout(&btn, WidgetId::NetSpeed, pos, worker, env);
    (btn.upcast(), CardHandle::NetSpeed { state, area })
}

fn build_battery_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    colors: Rc<Cell<ThemeCairoColors>>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Battery Status"));
    let state = Rc::new(RefCell::new(BatteryRender {
        present: false,
        pct: 100.0,
        charging: false,
    }));
    let area = gtk4::DrawingArea::builder()
        .content_width(34)
        .content_height(34)
        .build();

    let st_draw = Rc::clone(&state);
    area.set_draw_func(move |_da, cr, w, h| {
        let st = st_draw.borrow();
        let pal = colors.get();
        let color = if st.present && st.pct <= 15.0 {
            pal.urgent
        } else {
            pal.accent
        };
        let center_text = if st.present {
            format!("{:.0}", st.pct)
        } else {
            "AC".to_owned()
        };
        let sub = if st.charging { "CHG" } else { "BAT" };
        draw_ring_gauge(
            cr,
            f64::from(w) * 0.5,
            f64::from(h) * 0.5,
            13.5,
            if st.present { st.pct / 100.0 } else { 1.0 },
            color,
            &center_text,
            sub,
            &pal,
        );
    });

    btn.set_child(Some(&area));
    wire_flyout(&btn, WidgetId::Battery, pos, worker, env);
    (btn.upcast(), CardHandle::Battery { state, area })
}

fn build_storage_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    colors: Rc<Cell<ThemeCairoColors>>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Disk Usage"));
    let state = Rc::new(RefCell::new(0.0_f32));
    let area = gtk4::DrawingArea::builder()
        .content_width(34)
        .content_height(34)
        .build();

    let st_draw = Rc::clone(&state);
    area.set_draw_func(move |_da, cr, w, h| {
        let pct = *st_draw.borrow();
        let pal = colors.get();
        let col = if pct >= 90.0 { pal.urgent } else { pal.accent };
        draw_ring_gauge(
            cr,
            f64::from(w) * 0.5,
            f64::from(h) * 0.5,
            13.5,
            pct / 100.0,
            col,
            &format!("{pct:.0}"),
            "DSK",
            &pal,
        );
    });

    btn.set_child(Some(&area));
    wire_flyout(&btn, WidgetId::Storage, pos, worker, env);
    (btn.upcast(), CardHandle::Storage { state, area })
}

fn build_day_progress_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    colors: Rc<Cell<ThemeCairoColors>>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Day & Year Progress — elapsed portion of today"));
    let state = Rc::new(RefCell::new(0.5_f32));
    let area = gtk4::DrawingArea::builder()
        .content_width(64)
        .content_height(30)
        .build();

    let st_draw = Rc::clone(&state);
    area.set_draw_func(move |_da, cr, w, h| {
        let ratio = *st_draw.borrow();
        let pal = colors.get();
        draw_dot_matrix(cr, f64::from(w), f64::from(h), ratio, &pal);
    });

    btn.set_child(Some(&area));
    wire_flyout(&btn, WidgetId::DayProgress, pos, worker, env);
    (btn.upcast(), CardHandle::DayProgress { state, area })
}

fn build_media_full_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    colors: Rc<Cell<ThemeCairoColors>>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(5);

    let info_btn = gtk4::Button::new();
    info_btn.add_css_class("iskele-wcard-flat");
    info_btn.set_tooltip_text(Some("Now Playing"));

    let info_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(5)
        .valign(gtk4::Align::Center)
        .build();

    let art_stack = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .valign(gtk4::Align::Center)
        .build();
    let art_pic = gtk4::Picture::builder()
        .width_request(26)
        .height_request(26)
        .can_shrink(true)
        .visible(false)
        .build();
    let art_badge = gtk4::Box::builder()
        .width_request(26)
        .height_request(26)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    art_badge.add_css_class("iskele-art-badge");
    let note_lbl = gtk4::Label::new(Some("♪"));
    note_lbl.set_hexpand(true);
    note_lbl.set_halign(gtk4::Align::Center);
    note_lbl.set_valign(gtk4::Align::Center);
    art_badge.append(&note_lbl);
    art_stack.append(&art_pic);
    art_stack.append(&art_badge);
    info_row.append(&art_stack);

    let text_col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(0)
        .valign(gtk4::Align::Center)
        .width_request(72)
        .build();
    let title_lbl = gtk4::Label::builder()
        .label("Media")
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(10)
        .build();
    title_lbl.add_css_class("iskele-wcard-title");
    let artist_lbl = gtk4::Label::builder()
        .label("Ready")
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(11)
        .build();
    artist_lbl.add_css_class("iskele-wcard-sub");

    let progress_ratio = Rc::new(RefCell::new(0.0_f32));
    let progress_area = gtk4::DrawingArea::builder()
        .content_width(68)
        .content_height(2)
        .margin_top(2)
        .build();
    let pr_draw = Rc::clone(&progress_ratio);
    progress_area.set_draw_func(move |_da, cr, w, h| {
        let ratio = f64::from(*pr_draw.borrow()).clamp(0.0, 1.0);
        let wf = f64::from(w);
        let hf = f64::from(h);
        let pal = colors.get();
        if pal.is_dark {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
        } else {
            cr.set_source_rgba(
                pal.text_primary.0,
                pal.text_primary.1,
                pal.text_primary.2,
                0.16,
            );
        }
        cr.rectangle(0.0, 0.0, wf, hf);
        let _ = cr.fill();
        if ratio > 0.0 {
            cr.set_source_rgba(pal.accent.0, pal.accent.1, pal.accent.2, 0.96);
            cr.rectangle(0.0, 0.0, wf * ratio, hf);
            let _ = cr.fill();
        }
    });

    text_col.append(&title_lbl);
    text_col.append(&artist_lbl);
    text_col.append(&progress_area);
    info_row.append(&text_col);
    info_btn.set_child(Some(&info_row));
    wire_flyout(&info_btn, WidgetId::Media, pos, worker, env);
    card.append(&info_btn);

    let prev_btn = make_pill_icon_btn("media-skip-backward-symbolic", "Previous track");
    let play_btn = make_pill_icon_btn("media-playback-start-symbolic", "Play / Pause");
    let next_btn = make_pill_icon_btn("media-skip-forward-symbolic", "Next track");

    let w_prev = Rc::clone(worker);
    prev_btn
        .connect_clicked(move |_| w_prev.dispatch(WidgetId::Media, WidgetAction::MediaPrevious));
    let w_play = Rc::clone(worker);
    play_btn
        .connect_clicked(move |_| w_play.dispatch(WidgetId::Media, WidgetAction::MediaPlayPause));
    let w_next = Rc::clone(worker);
    next_btn.connect_clicked(move |_| w_next.dispatch(WidgetId::Media, WidgetAction::MediaNext));

    card.append(&prev_btn);
    card.append(&play_btn);
    card.append(&next_btn);

    (
        card.upcast(),
        CardHandle::MediaFull {
            art_pic,
            art_badge,
            cached_art: Rc::new(RefCell::new(None)),
            title_lbl,
            artist_lbl,
            progress_ratio,
            progress_area,
            play_btn,
        },
    )
}

fn build_media_compact_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(6);
    let info_btn = gtk4::Button::new();
    info_btn.add_css_class("iskele-wcard-flat");
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk4::Align::Center)
        .build();
    let wave_box = make_wave_box();
    let title_lbl = gtk4::Label::builder()
        .label("Media")
        .max_width_chars(12)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    title_lbl.add_css_class("iskele-wcard-title");
    row.append(&wave_box);
    row.append(&title_lbl);
    info_btn.set_child(Some(&row));
    wire_flyout(&info_btn, WidgetId::Media, pos, worker, env);

    let play_btn = make_pill_icon_btn("media-playback-start-symbolic", "Play / Pause");
    let w_play = Rc::clone(worker);
    play_btn
        .connect_clicked(move |_| w_play.dispatch(WidgetId::Media, WidgetAction::MediaPlayPause));

    card.append(&info_btn);
    card.append(&play_btn);
    (
        card.upcast(),
        CardHandle::MediaCompact {
            wave_box,
            title_lbl,
            play_btn,
        },
    )
}

fn build_quick_settings_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(5);

    let wifi_btn = make_pill_icon_btn("network-wireless-symbolic", "Toggle Wi-Fi");
    let bt_btn = make_pill_icon_btn("bluetooth-symbolic", "Toggle Bluetooth");
    let dnd_btn = make_pill_icon_btn("weather-clear-night-symbolic", "Toggle Do Not Disturb");
    let more_btn = make_pill_icon_btn("display-brightness-symbolic", "Quick Settings & Brightness");

    let w_wifi = Rc::clone(worker);
    wifi_btn.connect_clicked(move |_| {
        w_wifi.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleWifi);
    });
    let w_bt = Rc::clone(worker);
    bt_btn.connect_clicked(move |_| {
        w_bt.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleBluetooth);
    });
    let w_dnd = Rc::clone(worker);
    dnd_btn.connect_clicked(move |_| {
        w_dnd.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleDnd);
    });
    wire_flyout(&more_btn, WidgetId::QuickSettings, pos, worker, env);

    card.append(&wifi_btn);
    card.append(&bt_btn);
    card.append(&dnd_btn);
    card.append(&more_btn);

    (
        card.upcast(),
        CardHandle::QuickSettings {
            wifi_btn,
            bt_btn,
            dnd_btn,
            more_btn,
        },
    )
}

fn build_screenshot_card(worker: &Rc<WidgetWorker>) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(5);

    let region_btn = make_pill_icon_btn("edit-cut-symbolic", "Capture Region");
    region_btn.add_css_class("iskele-toggle-green");
    let win_btn = make_pill_icon_btn("window-new-symbolic", "Capture Active Window");
    win_btn.add_css_class("iskele-toggle-blue");
    let full_btn = make_pill_icon_btn("camera-photo-symbolic", "Capture Fullscreen");
    full_btn.add_css_class("iskele-toggle-purple");

    let w_reg = Rc::clone(worker);
    region_btn.connect_clicked(move |_| {
        w_reg.dispatch(
            WidgetId::Screenshot,
            WidgetAction::CaptureScreenshot(ScreenshotMode::Region),
        );
    });
    let w_win = Rc::clone(worker);
    win_btn.connect_clicked(move |_| {
        w_win.dispatch(
            WidgetId::Screenshot,
            WidgetAction::CaptureScreenshot(ScreenshotMode::ActiveWindow),
        );
    });
    let w_full = Rc::clone(worker);
    full_btn.connect_clicked(move |_| {
        w_full.dispatch(
            WidgetId::Screenshot,
            WidgetAction::CaptureScreenshot(ScreenshotMode::Fullscreen),
        );
    });

    card.append(&region_btn);
    card.append(&win_btn);
    card.append(&full_btn);

    (card.upcast(), CardHandle::Static)
}

fn build_focus_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(7);
    let info_btn = gtk4::Button::new();
    info_btn.add_css_class("iskele-wcard-flat");
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(0)
        .valign(gtk4::Align::Center)
        .build();
    let phase_lbl = gtk4::Label::new(Some("Focus"));
    phase_lbl.add_css_class("iskele-wcard-sub");
    phase_lbl.set_xalign(0.0);
    let time_lbl = gtk4::Label::new(Some("25:00"));
    time_lbl.add_css_class("iskele-wcard-mono");
    time_lbl.set_xalign(0.0);
    col.append(&phase_lbl);
    col.append(&time_lbl);
    info_btn.set_child(Some(&col));
    wire_flyout(&info_btn, WidgetId::Focus, pos, worker, env);

    let toggle_btn = make_pill_icon_btn("media-playback-start-symbolic", "Start / Stop Focus");
    toggle_btn.add_css_class("iskele-toggle-green");
    let w_tog = Rc::clone(worker);
    toggle_btn.connect_clicked(move |_| {
        let active = matches!(
            w_tog.snapshot_map().get(&WidgetId::Focus),
            Some(WidgetSnapshot::Focus(f)) if f.phase != FocusPhase::Idle
        );
        if active {
            w_tog.dispatch(WidgetId::Focus, WidgetAction::FocusStop);
        } else {
            w_tog.dispatch(WidgetId::Focus, WidgetAction::FocusStartWorkSecs(25 * 60));
        }
    });

    card.append(&info_btn);
    card.append(&toggle_btn);
    (
        card.upcast(),
        CardHandle::Focus {
            phase_lbl,
            time_lbl,
            toggle_btn,
        },
    )
}

fn build_stopwatch_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(5);
    let info_btn = gtk4::Button::new();
    info_btn.add_css_class("iskele-wcard-flat");
    let time_lbl = gtk4::Label::new(Some("00:00.0"));
    time_lbl.add_css_class("iskele-wcard-mono");
    info_btn.set_child(Some(&time_lbl));
    wire_flyout(&info_btn, WidgetId::Stopwatch, pos, worker, env);

    let reset_btn = make_pill_icon_btn("view-refresh-symbolic", "Reset Stopwatch");
    let toggle_btn = make_pill_icon_btn("media-playback-start-symbolic", "Start / Pause Stopwatch");
    toggle_btn.add_css_class("iskele-toggle-blue");

    let w_rst = Rc::clone(worker);
    reset_btn.connect_clicked(move |_| {
        w_rst.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchReset);
    });
    let w_tog = Rc::clone(worker);
    toggle_btn.connect_clicked(move |_| {
        w_tog.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchStartPause);
    });

    card.append(&info_btn);
    card.append(&reset_btn);
    card.append(&toggle_btn);
    (
        card.upcast(),
        CardHandle::Stopwatch {
            time_lbl,
            toggle_btn,
        },
    )
}

fn build_countdown_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let card = make_card_box(5);
    let info_btn = gtk4::Button::new();
    info_btn.add_css_class("iskele-wcard-flat");
    let time_lbl = gtk4::Label::new(Some("05:00"));
    time_lbl.add_css_class("iskele-wcard-mono");
    info_btn.set_child(Some(&time_lbl));
    wire_flyout(&info_btn, WidgetId::Countdown, pos, worker, env);

    let reset_btn = make_pill_icon_btn("view-refresh-symbolic", "Reset Countdown");
    let toggle_btn = make_pill_icon_btn("media-playback-start-symbolic", "Start / Pause Countdown");
    toggle_btn.add_css_class("iskele-toggle-blue");

    let w_rst = Rc::clone(worker);
    reset_btn.connect_clicked(move |_| {
        w_rst.dispatch(WidgetId::Countdown, WidgetAction::CountdownReset);
    });
    let w_tog = Rc::clone(worker);
    toggle_btn.connect_clicked(move |_| {
        let running = matches!(
            w_tog.snapshot_map().get(&WidgetId::Countdown),
            Some(WidgetSnapshot::Countdown(c)) if c.running
        );
        if running {
            w_tog.dispatch(WidgetId::Countdown, WidgetAction::CountdownPause);
        } else {
            w_tog.dispatch(WidgetId::Countdown, WidgetAction::CountdownStartSecs(300));
        }
    });

    card.append(&info_btn);
    card.append(&reset_btn);
    card.append(&toggle_btn);
    (
        card.upcast(),
        CardHandle::Countdown {
            time_lbl,
            toggle_btn,
        },
    )
}

fn build_audio_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Audio Volume & Output"));
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(5)
        .valign(gtk4::Align::Center)
        .build();
    let icon_img = gtk4::Image::from_icon_name("audio-volume-high-symbolic");
    let pct_lbl = gtk4::Label::new(Some("--%"));
    pct_lbl.add_css_class("iskele-wcard-title");
    row.append(&icon_img);
    row.append(&pct_lbl);
    btn.set_child(Some(&row));
    wire_flyout(&btn, WidgetId::Audio, pos, worker, env);
    (btn.upcast(), CardHandle::Audio { icon_img, pct_lbl })
}

fn build_keyboard_card(worker: &Rc<WidgetWorker>) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Switch Keyboard Layout"));
    let code_lbl = gtk4::Label::new(Some("KB"));
    code_lbl.add_css_class("iskele-keycap");
    btn.set_child(Some(&code_lbl));
    let w = Rc::clone(worker);
    btn.connect_clicked(move |_| {
        w.dispatch(WidgetId::KeyboardLayout, WidgetAction::NextKeyboardLayout);
    });
    (btn.upcast(), CardHandle::KeyboardLayout { code_lbl })
}

fn build_bt_battery_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("Bluetooth Devices"));
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk4::Align::Center)
        .build();
    row.append(&gtk4::Image::from_icon_name("bluetooth-symbolic"));
    let text_lbl = gtk4::Label::new(Some("0"));
    text_lbl.add_css_class("iskele-wcard-title");
    row.append(&text_lbl);
    btn.set_child(Some(&row));
    wire_flyout(&btn, WidgetId::BluetoothBattery, pos, worker, env);
    (btn.upcast(), CardHandle::BluetoothBattery { text_lbl })
}

fn build_tray_card(
    pos: gtk4::PositionType,
    worker: &Rc<WidgetWorker>,
    env: FlyoutEnv,
) -> (gtk4::Widget, CardHandle) {
    let btn = make_card_button();
    btn.set_tooltip_text(Some("System Tray"));
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk4::Align::Center)
        .build();
    row.append(&gtk4::Image::from_icon_name("open-menu-symbolic"));
    let text_lbl = gtk4::Label::new(Some("0"));
    text_lbl.add_css_class("iskele-wcard-title");
    row.append(&text_lbl);
    btn.set_child(Some(&row));
    wire_flyout(&btn, WidgetId::Tray, pos, worker, env);
    (btn.upcast(), CardHandle::Tray { text_lbl })
}

#[allow(clippy::too_many_arguments)]
fn draw_ring_gauge(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    radius: f64,
    ratio: f32,
    rgb: (f64, f64, f64),
    value_text: &str,
    sub_label: &str,
    pal: &ThemeCairoColors,
) {
    let clamped = f64::from(ratio.clamp(0.0, 1.0));
    let start = -std::f64::consts::FRAC_PI_2;

    cr.set_line_width(2.6);
    cr.set_line_cap(cairo::LineCap::Round);
    if pal.is_dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
    } else {
        cr.set_source_rgba(
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.16,
        );
    }
    cr.new_path();
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();

    if clamped > 0.01 {
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.96);
        cr.new_path();
        cr.arc(
            cx,
            cy,
            radius,
            start,
            start + clamped * std::f64::consts::TAU,
        );
        let _ = cr.stroke();
    }

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(8.8);
    if let Ok(ext) = cr.text_extents(value_text) {
        cr.set_source_rgba(
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.96,
        );
        cr.move_to(cx - ext.width() * 0.5 - ext.x_bearing(), cy + 1.5);
        let _ = cr.show_text(value_text);
        cr.new_path();
    }

    cr.set_font_size(5.0);
    if let Ok(ext) = cr.text_extents(sub_label) {
        cr.set_source_rgba(
            pal.text_secondary.0,
            pal.text_secondary.1,
            pal.text_secondary.2,
            0.85,
        );
        cr.move_to(cx - ext.width() * 0.5 - ext.x_bearing(), cy + 7.5);
        let _ = cr.show_text(sub_label);
        cr.new_path();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sparkline_area(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    samples: &[f32],
    rgb: (f64, f64, f64),
    label: &str,
    value_text: &str,
    pal: &ThemeCairoColors,
) {
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(8.5);
    cr.set_source_rgba(
        pal.text_secondary.0,
        pal.text_secondary.1,
        pal.text_secondary.2,
        0.85,
    );
    cr.move_to(x + 1.0, y + 9.0);
    let _ = cr.show_text(label);
    cr.new_path();

    if let Ok(ext) = cr.text_extents(value_text) {
        cr.set_source_rgba(
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.96,
        );
        cr.move_to(x + w - ext.width() - ext.x_bearing() - 1.0, y + 9.0);
        let _ = cr.show_text(value_text);
        cr.new_path();
    }

    let plot_top = y + 13.0;
    let plot_h = (h - 14.0).max(8.0);
    let count = samples.len();
    if count < 2 {
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.35);
        cr.set_line_width(1.4);
        cr.move_to(x, plot_top + plot_h * 0.85);
        cr.line_to(x + w, plot_top + plot_h * 0.85);
        let _ = cr.stroke();
        return;
    }

    let step_x = w / (count - 1) as f64;
    let pts: Vec<(f64, f64)> = samples
        .iter()
        .enumerate()
        .map(|(i, val)| {
            let norm = (f64::from(*val) / 100.0).clamp(0.0, 1.0);
            (x + i as f64 * step_x, plot_top + plot_h * (1.0 - norm))
        })
        .collect();

    cr.new_path();
    cr.move_to(x, plot_top + plot_h);
    for (px, py) in &pts {
        cr.line_to(*px, *py);
    }
    cr.line_to(x + w, plot_top + plot_h);
    cr.close_path();

    let grad = cairo::LinearGradient::new(x, plot_top, x, plot_top + plot_h);
    grad.add_color_stop_rgba(0.0, rgb.0, rgb.1, rgb.2, 0.42);
    grad.add_color_stop_rgba(1.0, rgb.0, rgb.1, rgb.2, 0.03);
    let _ = cr.set_source(&grad);
    let _ = cr.fill();

    cr.new_path();
    for (i, (px, py)) in pts.iter().enumerate() {
        if i == 0 {
            cr.move_to(*px, *py);
        } else {
            cr.line_to(*px, *py);
        }
    }
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.96);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_net_sparkline(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    rx_hist: &[u64],
    tx_hist: &[u64],
    rx_bps: u64,
    tx_bps: u64,
    pal: &ThemeCairoColors,
) {
    let rx_str = format!("↓{}", format_rate_compact(rx_bps));
    let tx_str = format!("↑{}", format_rate_compact(tx_bps));

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(8.2);
    cr.set_source_rgba(pal.accent.0, pal.accent.1, pal.accent.2, 0.96);
    cr.move_to(0.0, 9.0);
    let _ = cr.show_text(&rx_str);
    cr.new_path();

    if let Ok(ext) = cr.text_extents(&tx_str) {
        cr.set_source_rgba(pal.secondary.0, pal.secondary.1, pal.secondary.2, 0.96);
        cr.move_to(w - ext.width() - ext.x_bearing(), 9.0);
        let _ = cr.show_text(&tx_str);
        cr.new_path();
    }

    let max_val = rx_hist
        .iter()
        .chain(tx_hist.iter())
        .copied()
        .max()
        .unwrap_or(1)
        .max(1024) as f64;
    let plot_top = 13.0;
    let plot_h = (h - 14.0).max(8.0);

    for (samples, rgb) in [(rx_hist, pal.accent), (tx_hist, pal.secondary)] {
        if samples.len() < 2 {
            continue;
        }
        let step_x = w / (samples.len() - 1) as f64;
        cr.new_path();
        for (i, val) in samples.iter().enumerate() {
            let norm = (*val as f64 / max_val).clamp(0.0, 1.0);
            let px = i as f64 * step_x;
            let py = plot_top + plot_h * (1.0 - norm);
            if i == 0 {
                cr.move_to(px, py);
            } else {
                cr.line_to(px, py);
            }
        }
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.90);
        cr.set_line_width(1.4);
        let _ = cr.stroke();
    }
}

fn draw_dot_matrix(cr: &cairo::Context, w: f64, h: f64, ratio: f32, pal: &ThemeCairoColors) {
    let cols = 10_usize;
    let rows = 3_usize;
    let total = cols * rows;
    let filled = dot_matrix_filled_count(ratio, total);

    let grid_w = w - 2.0;
    let dot_r = 1.95;
    let step_x = (grid_w - dot_r * 2.0) / (cols - 1) as f64;
    let step_y = 5.6;
    let start_x = 1.0 + dot_r;
    let start_y = 4.5;

    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            let cx = start_x + c as f64 * step_x;
            let cy = start_y + r as f64 * step_y;
            if idx < filled {
                cr.set_source_rgba(pal.accent.0, pal.accent.1, pal.accent.2, 0.96);
            } else if pal.is_dark {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.20);
            } else {
                cr.set_source_rgba(
                    pal.text_primary.0,
                    pal.text_primary.1,
                    pal.text_primary.2,
                    0.18,
                );
            }
            cr.new_path();
            cr.arc(cx, cy, dot_r, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    }

    let pct_str = format!("{:.0}%", ratio.clamp(0.0, 1.0) * 100.0);
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(7.5);
    cr.set_source_rgba(
        pal.text_secondary.0,
        pal.text_secondary.1,
        pal.text_secondary.2,
        0.85,
    );
    cr.move_to(1.0, h - 1.5);
    let _ = cr.show_text("Day");
    cr.new_path();
    if let Ok(ext) = cr.text_extents(&pct_str) {
        cr.set_source_rgba(
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.96,
        );
        cr.move_to(w - ext.width() - ext.x_bearing() - 1.0, h - 1.5);
        let _ = cr.show_text(&pct_str);
        cr.new_path();
    }
}

/// Formats bytes/sec into compact CoolDock-style strings like `1.2M` or `84K`.
pub fn format_rate_compact(bps: u64) -> String {
    let f = bps as f64;
    if f >= 1_048_576.0 {
        format!("{:.1}M", f / 1_048_576.0)
    } else if f >= 1024.0 {
        format!("{:.0}K", f / 1024.0)
    } else {
        format!("{bps}B")
    }
}

/// Maps WMO weather codes to clean weather glyphs.
pub fn weather_icon_symbol(code: u16) -> &'static str {
    match code {
        0 => "☀",
        1..=3 => "⛅",
        45 | 48 => "🌫",
        51..=67 | 80..=82 => "🌧",
        71..=77 | 85 | 86 => "❄",
        95..=99 => "⛈",
        _ => "☁",
    }
}

/// Returns RGB tint for battery ring gauge (green healthy, amber low, red critical).
pub fn ring_color_for_battery(pct: f32) -> (f64, f64, f64) {
    if pct <= 15.0 {
        (1.0, 0.27, 0.23)
    } else if pct <= 30.0 {
        (1.0, 0.62, 0.04)
    } else {
        (0.19, 0.82, 0.35)
    }
}

/// Computes how many dots are filled in the dot-matrix progress grid.
pub fn dot_matrix_filled_count(ratio: f32, total_dots: usize) -> usize {
    ((ratio.clamp(0.0, 1.0) * total_dots as f32).round() as usize).min(total_dots)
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

/// Formats compact or standard summary text for a widget chip (used by TopStrip and Vertical docks).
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
            format!("↓{}", format_rate_compact(n.rx_bytes_per_sec))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_formatting_scales_units() {
        assert_eq!(format_rate_compact(512), "512B");
        assert_eq!(format_rate_compact(84 * 1024), "84K");
        assert_eq!(format_rate_compact(1_572_864), "1.5M");
    }

    #[test]
    fn weather_symbols_and_battery_colors_map_correctly() {
        assert_eq!(weather_icon_symbol(0), "☀");
        assert_eq!(weather_icon_symbol(61), "🌧");
        assert_eq!(weather_icon_symbol(95), "⛈");
        assert!(ring_color_for_battery(10.0).0 > ring_color_for_battery(10.0).1);
        assert!(ring_color_for_battery(25.0).0 > ring_color_for_battery(25.0).2);
        assert!(ring_color_for_battery(80.0).1 > ring_color_for_battery(80.0).0);
    }

    #[test]
    fn dot_matrix_clamps_bounds() {
        assert_eq!(dot_matrix_filled_count(-0.2, 30), 0);
        assert_eq!(dot_matrix_filled_count(0.6, 30), 18);
        assert_eq!(dot_matrix_filled_count(1.5, 30), 30);
    }
}
