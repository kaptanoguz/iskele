//! Floating GTK4 + `gdk4-x11` dock window, glass rendering, magnification, and interactions.

use crate::flyouts::{
    AppMenuCallbacks, show_app_group, show_app_jump_list, show_dock_context_menu,
    show_folder_stack, show_trash_popover, show_window_previews,
};
use crate::launcher::launch_desktop_app;
use crate::theme_runtime::ThemeRuntime;
use crate::top_strip::TopStripWindow;
use crate::wallpaper::WallpaperGlassCache;
use crate::widget_worker::WidgetWorker;
use crate::widgets_bar::WidgetsBar;
use gdk4_x11::X11Surface;
use gtk4::cairo;
use gtk4::gdk;
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::glib;
use gtk4::prelude::*;
use iskele_core::config::{default_config_path, save_config};
use iskele_core::{
    DesktopApp, DesktopRepository, DockLayoutOutput, DockPosition, DockShell, GlassMode, HideMode,
    IconResolver, IconSlotInput, IskeleConfig, MagnificationEngine, MonitorInfo, MultiMonitorMode,
    PinnedItem, Rect, SpringState, TrashService, WindowId, WindowInfo, WindowTracker,
};
use iskele_desktop::{FreedesktopIconResolver, FreedesktopTrash, LocalDesktopRepository};
use iskele_physics::{
    DefaultMagnificationEngine, SEPARATOR_WIDTH, bounce_offset, dock_bounds,
    intellihide_should_hide,
};
use iskele_settings_ui::build_settings_window_with;
use iskele_x11::{X11Shell, X11WindowTracker};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

const ICON_AREA_PADDING_X: f64 = 12.0;
const EXTRA_LIFT_HEADROOM: f64 = 28.0;

#[derive(Clone)]
enum DockItemKind {
    Pinned(PinnedItem),
    RunningApp { desktop_id: Option<String> },
}

#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)]
struct DockSlotModel {
    id: String,
    label: String,
    icon_name: Option<String>,
    kind: DockItemKind,
    windows: Vec<WindowInfo>,
    is_pinned: bool,
    is_separator: bool,
    is_active: bool,
    is_urgent: bool,
}

#[derive(Default)]
struct IconCache {
    cache: HashMap<(String, i32), Option<Pixbuf>>,
}

impl IconCache {
    fn clear(&mut self) {
        self.cache.clear();
    }

    fn get_or_load(
        &mut self,
        icon_name: Option<&str>,
        size: i32,
        icon_pack: Option<&str>,
        resolver: &FreedesktopIconResolver,
    ) -> Option<Pixbuf> {
        let name = icon_name?.trim();
        if name.is_empty() {
            return None;
        }
        let key = (format!("{name}@{}", icon_pack.unwrap_or("")), size);
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let size_u32 = u32::try_from(size.max(16)).unwrap_or(48);
        let loaded = resolver
            .resolve_icon(name, size_u32, icon_pack)
            .and_then(|path| Pixbuf::from_file_at_scale(&path, size, size, true).ok());
        self.cache.insert(key, loaded.clone());
        loaded
    }
}

struct SharedState {
    config: IskeleConfig,
    desktop_repo: LocalDesktopRepository,
    icon_resolver: FreedesktopIconResolver,
    icon_cache: IconCache,
    wallpaper_cache: WallpaperGlassCache,
    theme_runtime: ThemeRuntime,
    tracker: Option<X11WindowTracker>,
    shell: Rc<X11Shell>,
    worker: Rc<WidgetWorker>,
    windows: Vec<WindowInfo>,
    monitors: Vec<MonitorInfo>,
    slots: Vec<DockSlotModel>,
    springs: HashMap<String, SpringState>,
    bounce_times: HashMap<String, Instant>,
    pointer_local: Option<(f64, f64)>,
    hovered_slot_id: Option<String>,
    hover_started_at: Option<Instant>,
    preview_shown_for: Option<String>,
    dock_hidden: bool,
    last_hide_spring: SpringState,
    last_dock_rect: Rect,
    last_monitor: Option<MonitorInfo>,
    top_strip: Option<TopStripWindow>,
    settings_win: Option<gtk4::ApplicationWindow>,
}

/// Runs the live floating dock and optional top strip inside `app`.
pub fn activate_dock_shell(app: &gtk4::Application, initial_config: &IskeleConfig) {
    let shell = match X11Shell::connect() {
        Ok(s) => Rc::new(s),
        Err(err) => {
            warn!("failed to connect X11Shell: {err}");
            return;
        }
    };
    let tracker = match X11WindowTracker::connect() {
        Ok(t) => Some(t),
        Err(err) => {
            warn!("failed to connect X11WindowTracker: {err}");
            None
        }
    };

    let monitors = tracker
        .as_ref()
        .and_then(|t| t.monitors().ok())
        .or_else(|| shell.monitors().ok())
        .unwrap_or_default();
    let windows = tracker
        .as_ref()
        .and_then(|t| t.windows().ok())
        .unwrap_or_default();

    let mut desktop_repo = LocalDesktopRepository::default();
    if let Err(err) = desktop_repo.refresh() {
        warn!("desktop scan error: {err}");
    }

    let theme_runtime = ThemeRuntime::install(&initial_config.appearance);
    let worker = Rc::new(WidgetWorker::start());
    let primary_monitor = select_target_monitor(initial_config, &monitors, &windows, &shell)
        .unwrap_or_else(fallback_monitor);

    let top_strip = Some(TopStripWindow::new(
        app,
        &initial_config.top_strip,
        &worker,
        &shell,
        &primary_monitor,
    ));

    let state = Rc::new(RefCell::new(SharedState {
        config: initial_config.clone(),
        desktop_repo,
        icon_resolver: FreedesktopIconResolver::default(),
        icon_cache: IconCache::default(),
        wallpaper_cache: WallpaperGlassCache::default(),
        theme_runtime,
        tracker,
        shell: Rc::clone(&shell),
        worker: Rc::clone(&worker),
        windows,
        monitors,
        slots: Vec::new(),
        springs: HashMap::new(),
        bounce_times: HashMap::new(),
        pointer_local: None,
        hovered_slot_id: None,
        hover_started_at: None,
        preview_shown_for: None,
        dock_hidden: false,
        last_hide_spring: SpringState {
            value: 0.0,
            velocity: 0.0,
        },
        last_dock_rect: Rect::default(),
        last_monitor: Some(primary_monitor),
        top_strip,
        settings_win: None,
    }));

    rebuild_slots(&mut state.borrow_mut());

    // Build floating dock window + canvas + widget bar.
    let drawing_area = gtk4::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .build();

    let widgets_bar = Rc::new(RefCell::new(WidgetsBar::new(
        &initial_config.dock_widgets,
        match initial_config.position {
            DockPosition::Bottom => gtk4::Orientation::Horizontal,
            DockPosition::Left | DockPosition::Right => gtk4::Orientation::Vertical,
        },
        &worker,
    )));

    let anchor_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .halign(gtk4::Align::End)
        .valign(gtk4::Align::Center)
        .margin_end(12)
        .build();
    anchor_box.append(widgets_bar.borrow().widget());

    let overlay = gtk4::Overlay::new();
    overlay.add_css_class("iskele-dock-overlay");
    overlay.set_child(Some(&drawing_area));
    overlay.add_overlay(&anchor_box);

    let dock_window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("İskele")
        .decorated(false)
        .resizable(false)
        .default_width(640)
        .default_height(104)
        .child(&overlay)
        .build();
    dock_window.add_css_class("iskele-window");

    // Configure X11 dock window properties and initial geometry on realize.
    let st_realize = Rc::clone(&state);
    let wb_realize = Rc::clone(&widgets_bar);
    dock_window.connect_realize(move |win| {
        if let Some(xid) = window_xid(win) {
            let mut st = st_realize.borrow_mut();
            let _ = st.shell.configure_dock_window(xid);
            sync_window_geometry(win, xid, &mut st, &wb_realize.borrow());
        }
    });

    // Draw background glass pill, blurred wallpaper, icons, and indicators.
    let st_draw = Rc::clone(&state);
    let wb_draw = Rc::clone(&widgets_bar);
    drawing_area.set_draw_func(move |_area, cr, width, height| {
        let mut st = st_draw.borrow_mut();
        draw_dock(cr, width, height, &mut st, &wb_draw.borrow());
    });

    // Pointer motion for magnification + hover preview timing.
    let motion = gtk4::EventControllerMotion::new();
    let st_move = Rc::clone(&state);
    let da_move = drawing_area.clone();
    motion.connect_motion(move |_ctrl, x, y| {
        let mut st = st_move.borrow_mut();
        st.pointer_local = Some((x, y));
        let hit = hit_test_slot(&st, x, y).map(|s| s.id);
        if hit != st.hovered_slot_id {
            st.hovered_slot_id.clone_from(&hit);
            st.hover_started_at = hit.as_ref().map(|_| Instant::now());
            st.preview_shown_for = None;
        }
        da_move.queue_draw();
    });

    let st_leave = Rc::clone(&state);
    let da_leave = drawing_area.clone();
    motion.connect_leave(move |_| {
        let mut st = st_leave.borrow_mut();
        st.pointer_local = None;
        st.hovered_slot_id = None;
        st.hover_started_at = None;
        da_leave.queue_draw();
    });
    drawing_area.add_controller(motion);

    // Left click: launch/focus/open stack/trash/group/shell action.
    let left_click = gtk4::GestureClick::builder().button(1).build();
    let st_lclick = Rc::clone(&state);
    let da_lclick = drawing_area.clone();
    left_click.connect_pressed(move |_g, _n, x, y| {
        handle_left_click(&st_lclick, &da_lclick, x, y);
    });
    drawing_area.add_controller(left_click);

    // Right click: Jump List on slot, or Dock context menu on background.
    let right_click = gtk4::GestureClick::builder().button(3).build();
    let st_rclick = Rc::clone(&state);
    let da_rclick = drawing_area.clone();
    let win_rclick = dock_window.clone();
    let wb_rclick = Rc::clone(&widgets_bar);
    let app_rclick = app.clone();
    right_click.connect_pressed(move |_g, _n, x, y| {
        handle_right_click(
            &app_rclick,
            &win_rclick,
            &da_rclick,
            &st_rclick,
            &wb_rclick,
            x,
            y,
        );
    });
    drawing_area.add_controller(right_click);

    // Drag-and-drop files/folders onto the dock to pin `.desktop` or `FolderStack`.
    let drop_target = gtk4::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let st_drop = Rc::clone(&state);
    let win_drop = dock_window.clone();
    let wb_drop = Rc::clone(&widgets_bar);
    let da_drop = drawing_area.clone();
    drop_target.connect_drop(move |_dt, val, _x, _y| {
        if let Ok(list) = val.get::<gdk::FileList>() {
            let mut changed = false;
            {
                let mut st = st_drop.borrow_mut();
                for file in list.files() {
                    if let Some(path) = file.path()
                        && pin_dropped_path(&mut st, &path)
                    {
                        changed = true;
                    }
                }
                if changed {
                    let _ = save_config(&default_config_path(), &st.config);
                    rebuild_slots(&mut st);
                    if let Some(xid) = window_xid(&win_drop) {
                        sync_window_geometry(&win_drop, xid, &mut st, &wb_drop.borrow());
                    }
                }
            }
            if changed {
                da_drop.queue_draw();
            }
            return changed;
        }
        false
    });
    drawing_area.add_controller(drop_target);

    // Animation tick (~60 FPS when hovered/bouncing/hiding).
    let st_anim = Rc::clone(&state);
    let da_anim = drawing_area.clone();
    glib::timeout_add_local(Duration::from_millis(16), move || {
        let mut st = st_anim.borrow_mut();
        if step_animations(&mut st, 0.016) {
            da_anim.queue_draw();
        }
        glib::ControlFlow::Continue
    });

    // Periodic X11 EWMH + intellihide + hover preview + widget UI refresh (~120ms).
    let st_poll = Rc::clone(&state);
    let win_poll = dock_window.clone();
    let da_poll = drawing_area.clone();
    let wb_poll = Rc::clone(&widgets_bar);
    glib::timeout_add_local(Duration::from_millis(120), move || {
        poll_tick(&win_poll, &da_poll, &st_poll, &wb_poll);
        glib::ControlFlow::Continue
    });

    dock_window.present();
    info!(
        monitor = %state.borrow().last_monitor.as_ref().map_or("default", |m| m.name.as_str()),
        "İskele dock window presented"
    );
}

fn window_xid(win: &gtk4::ApplicationWindow) -> Option<WindowId> {
    let surface = win.surface()?;
    let x11 = surface.downcast::<X11Surface>().ok()?;
    u32::try_from(x11.xid()).ok().map(WindowId)
}

fn fallback_monitor() -> MonitorInfo {
    let geometry = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    MonitorInfo {
        name: "default".to_owned(),
        geometry,
        work_area: geometry,
        scale_factor: 1.0,
        is_primary: true,
    }
}

fn select_target_monitor(
    config: &IskeleConfig,
    monitors: &[MonitorInfo],
    windows: &[WindowInfo],
    shell: &X11Shell,
) -> Option<MonitorInfo> {
    if monitors.is_empty() {
        return None;
    }
    match config.multi_monitor {
        MultiMonitorMode::PrimaryOnly | MultiMonitorMode::AllMonitors => monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .cloned(),
        MultiMonitorMode::ActiveMonitor => {
            if let Ok((px, py)) = shell.query_pointer_root()
                && let Some(mon) = monitors.iter().find(|m| m.geometry.contains_point(px, py))
            {
                return Some(mon.clone());
            }
            if let Some(active_mon_name) = windows
                .iter()
                .find(|w| w.is_active)
                .and_then(|w| w.monitor_name.as_deref())
                && let Some(mon) = monitors.iter().find(|m| m.name == active_mon_name)
            {
                return Some(mon.clone());
            }
            monitors.first().cloned()
        }
    }
}

fn rebuild_slots(st: &mut SharedState) {
    let mut slots = Vec::new();
    let mut grouped_windows: HashMap<String, Vec<WindowInfo>> = HashMap::new();
    let mut ungrouped_windows: HashMap<String, Vec<WindowInfo>> = HashMap::new();

    for win in &st.windows {
        if win.state.skip_taskbar {
            continue;
        }
        if let Some(app) = st.desktop_repo.match_window(win) {
            grouped_windows
                .entry(app.desktop_id.clone())
                .or_default()
                .push(win.clone());
        } else {
            let key = if win.wm_class.is_empty() {
                format!("win-{}", win.id.0)
            } else {
                win.wm_class.to_lowercase()
            };
            ungrouped_windows.entry(key).or_default().push(win.clone());
        }
    }

    let mut matched_desktop_ids = HashSet::new();
    for (idx, item) in st.config.pinned_items.iter().enumerate() {
        match item {
            PinnedItem::App { desktop_id } => {
                matched_desktop_ids.insert(desktop_id.clone());
                let app = st.desktop_repo.find_by_id(desktop_id);
                let wins = grouped_windows.remove(desktop_id).unwrap_or_default();
                let is_active = wins.iter().any(|w| w.is_active);
                let is_urgent = wins.iter().any(|w| w.state.urgent);
                slots.push(DockSlotModel {
                    id: desktop_id.clone(),
                    label: app.map_or_else(|| desktop_id.clone(), |a| a.name.clone()),
                    icon_name: app.and_then(|a| a.icon.clone()),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: wins,
                    is_pinned: true,
                    is_separator: false,
                    is_active,
                    is_urgent,
                });
            }
            PinnedItem::FolderStack { label, .. } => {
                slots.push(DockSlotModel {
                    id: format!("stack-{idx}"),
                    label: label.clone(),
                    icon_name: Some("folder".to_owned()),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: false,
                    is_active: false,
                    is_urgent: false,
                });
            }
            PinnedItem::AppGroup { id, label, .. } => {
                slots.push(DockSlotModel {
                    id: id.clone(),
                    label: label.clone(),
                    icon_name: Some("view-app-grid-symbolic".to_owned()),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: false,
                    is_active: false,
                    is_urgent: false,
                });
            }
            PinnedItem::Separator => {
                slots.push(DockSlotModel {
                    id: format!("sep-{idx}"),
                    label: String::new(),
                    icon_name: None,
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: true,
                    is_active: false,
                    is_urgent: false,
                });
            }
            PinnedItem::Trash => {
                let empty = FreedesktopTrash::default()
                    .state()
                    .map_or(true, |s| s.is_empty);
                slots.push(DockSlotModel {
                    id: "trash".to_owned(),
                    label: "Trash".to_owned(),
                    icon_name: Some(if empty {
                        "user-trash".to_owned()
                    } else {
                        "user-trash-full".to_owned()
                    }),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: false,
                    is_active: false,
                    is_urgent: false,
                });
            }
            PinnedItem::ShowDesktop => {
                slots.push(DockSlotModel {
                    id: "show-desktop".to_owned(),
                    label: "Show Desktop".to_owned(),
                    icon_name: Some("user-desktop".to_owned()),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: false,
                    is_active: false,
                    is_urgent: false,
                });
            }
            PinnedItem::Launcher => {
                slots.push(DockSlotModel {
                    id: "launcher".to_owned(),
                    label: "Applications".to_owned(),
                    icon_name: Some("view-app-grid-symbolic".to_owned()),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: false,
                    is_active: false,
                    is_urgent: false,
                });
            }
            PinnedItem::Expo => {
                slots.push(DockSlotModel {
                    id: "expo".to_owned(),
                    label: "Expo".to_owned(),
                    icon_name: Some("preferences-desktop-workspaces".to_owned()),
                    kind: DockItemKind::Pinned(item.clone()),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_separator: false,
                    is_active: false,
                    is_urgent: false,
                });
            }
        }
    }

    // Append running apps that are not pinned.
    let mut running_matched: Vec<(String, Vec<WindowInfo>)> = grouped_windows.into_iter().collect();
    running_matched.sort_by(|a, b| a.0.cmp(&b.0));
    for (desktop_id, wins) in running_matched {
        if matched_desktop_ids.contains(&desktop_id) {
            continue;
        }
        let app = st.desktop_repo.find_by_id(&desktop_id);
        let is_active = wins.iter().any(|w| w.is_active);
        let is_urgent = wins.iter().any(|w| w.state.urgent);
        slots.push(DockSlotModel {
            id: desktop_id.clone(),
            label: app.map_or_else(|| desktop_id.clone(), |a| a.name.clone()),
            icon_name: app.and_then(|a| a.icon.clone()),
            kind: DockItemKind::RunningApp {
                desktop_id: Some(desktop_id),
            },
            windows: wins,
            is_pinned: false,
            is_separator: false,
            is_active,
            is_urgent,
        });
    }

    let mut running_unmatched: Vec<(String, Vec<WindowInfo>)> =
        ungrouped_windows.into_iter().collect();
    running_unmatched.sort_by(|a, b| a.0.cmp(&b.0));
    for (key, wins) in running_unmatched {
        let is_active = wins.iter().any(|w| w.is_active);
        let is_urgent = wins.iter().any(|w| w.state.urgent);
        let wm_class = wins
            .first()
            .map_or_else(|| key.clone(), |w| w.wm_class.clone());
        slots.push(DockSlotModel {
            id: format!("wm:{key}"),
            label: wm_class.clone(),
            icon_name: Some(key),
            kind: DockItemKind::RunningApp { desktop_id: None },
            windows: wins,
            is_pinned: false,
            is_separator: false,
            is_active,
            is_urgent,
        });
    }

    st.slots = slots;
}

fn compute_layout_for(st: &SharedState) -> DockLayoutOutput {
    let inputs: Vec<IconSlotInput> = st
        .slots
        .iter()
        .map(|s| IconSlotInput {
            id: s.id.clone(),
            base_size: if s.is_separator {
                SEPARATOR_WIDTH
            } else {
                st.config.geometry.icon_size
            },
            is_separator: s.is_separator,
        })
        .collect();

    let pointer_main = st.pointer_local.map(|(px, py)| match st.config.position {
        DockPosition::Bottom => px,
        DockPosition::Left | DockPosition::Right => py,
    });

    DefaultMagnificationEngine.compute_layout(
        &inputs,
        pointer_main,
        st.config.geometry.icon_spacing,
        st.config.geometry.padding_main,
        st.config.geometry.padding_cross,
        &st.config.magnification,
    )
}

fn widgets_reserve_px(bar: &WidgetsBar, position: DockPosition) -> f64 {
    let w = bar.widget();
    let (_, nat, _, _) = w.measure(
        match position {
            DockPosition::Bottom => gtk4::Orientation::Horizontal,
            DockPosition::Left | DockPosition::Right => gtk4::Orientation::Vertical,
        },
        -1,
    );
    if nat > 0 { f64::from(nat) + 20.0 } else { 0.0 }
}

fn sync_window_geometry(
    win: &gtk4::ApplicationWindow,
    xid: WindowId,
    st: &mut SharedState,
    bar: &WidgetsBar,
) {
    let Some(monitor) = st.last_monitor.clone() else {
        return;
    };
    let layout = compute_layout_for(st);
    let widget_extra = widgets_reserve_px(bar, st.config.position);
    let main_len = (layout.total_length + widget_extra + ICON_AREA_PADDING_X).max(160.0);
    let cross_size = layout.cross_size + EXTRA_LIFT_HEADROOM;

    let rect = dock_bounds(
        &monitor,
        st.config.position,
        st.config.geometry.margin_edge,
        main_len,
        cross_size,
    );
    st.last_dock_rect = rect;

    let w_i32 = i32::try_from(rect.width).unwrap_or(640);
    let h_i32 = i32::try_from(rect.height).unwrap_or(104);
    win.set_default_size(w_i32, h_i32);
    let _ = st.shell.move_resize_window(xid, rect);

    let thickness = if st.config.geometry.reserve_strut && !st.dock_hidden {
        let base_cross = layout.cross_size.round() as u32;
        base_cross.saturating_add(u32::try_from(st.config.geometry.margin_edge.max(0)).unwrap_or(0))
    } else {
        0
    };
    let _ = st
        .shell
        .set_dock_strut(xid, &monitor, st.config.position, thickness);

    // Restrict clickable XShape input region to the dock pill when visible, or thin edge strip when hidden.
    let input_rect = if st.dock_hidden {
        match st.config.position {
            DockPosition::Bottom => Rect {
                x: 0,
                y: h_i32.saturating_sub(4),
                width: rect.width,
                height: 4,
            },
            DockPosition::Left => Rect {
                x: 0,
                y: 0,
                width: 4,
                height: rect.height,
            },
            DockPosition::Right => Rect {
                x: w_i32.saturating_sub(4),
                y: 0,
                width: 4,
                height: rect.height,
            },
        }
    } else {
        Rect {
            x: 0,
            y: 0,
            width: rect.width,
            height: rect.height,
        }
    };
    let _ = st.shell.set_input_rects(xid, &[input_rect]);
}

fn step_animations(st: &mut SharedState, dt: f64) -> bool {
    let mut dirty = false;
    let engine = DefaultMagnificationEngine;
    let layout = compute_layout_for(st);
    let stiffness = st.config.magnification.spring_stiffness;
    let damping = st.config.magnification.spring_damping;

    for slot in &layout.slots {
        let state = st.springs.entry(slot.id.clone()).or_insert(SpringState {
            value: 1.0,
            velocity: 0.0,
        });
        let next = engine.step_spring(*state, slot.scale, dt, stiffness, damping);
        if (next.value - state.value).abs() > 0.002 || next.velocity.abs() > 0.005 {
            dirty = true;
        }
        *state = next;
    }

    let dur = st.config.animations.duration_ms.max(120);
    st.bounce_times
        .retain(|_, started| started.elapsed().as_millis() < u128::from(dur));
    if !st.bounce_times.is_empty() {
        dirty = true;
    }

    let hide_target = if st.dock_hidden { 1.0 } else { 0.0 };
    let next_hide = engine.step_spring(st.last_hide_spring, hide_target, dt, 260.0, 24.0);
    if (next_hide.value - st.last_hide_spring.value).abs() > 0.002 {
        dirty = true;
    }
    st.last_hide_spring = next_hide;

    dirty
}

fn draw_dock(cr: &cairo::Context, width: i32, height: i32, st: &mut SharedState, bar: &WidgetsBar) {
    let w = f64::from(width.max(1));
    let h = f64::from(height.max(1));

    // Slide offset when AutoHide / IntelliHide hides the dock.
    let hide_offset = st.last_hide_spring.value * (h * 0.92);
    if hide_offset > 0.5 {
        match st.config.position {
            DockPosition::Bottom => cr.translate(0.0, hide_offset),
            DockPosition::Left => cr.translate(-hide_offset, 0.0),
            DockPosition::Right => cr.translate(hide_offset, 0.0),
        }
    }

    let layout = compute_layout_for(st);
    let pill_h = layout.cross_size.min(h);
    let pill_y = match st.config.position {
        DockPosition::Bottom => (h - pill_h).max(0.0),
        DockPosition::Left | DockPosition::Right => 0.0,
    };
    let pill_rect = (0.0, pill_y, w, pill_h);
    let radius = st
        .config
        .geometry
        .corner_radius
        .min(pill_h * 0.5)
        .min(w * 0.5);

    // Draw blurred wallpaper or translucent glass pill background.
    cr.save().ok();
    rounded_rect_path(
        cr,
        pill_rect.0,
        pill_rect.1,
        pill_rect.2,
        pill_rect.3,
        radius,
    );
    cr.clip();

    if st.config.appearance.glass_mode == GlassMode::WallpaperBlur
        && let Some(mon) = &st.last_monitor
        && let Some(pb) = st.wallpaper_cache.pixbuf_for(
            mon.geometry,
            st.last_dock_rect,
            st.config.appearance.blur_radius,
        )
    {
        cr.set_source_pixbuf(&pb, 0.0, 0.0);
        let _ = cr.paint();
    }

    let theme = st.theme_runtime.theme();
    let (r, g, b, _) = parse_hex_rgba(&theme.palette.dock_bg).unwrap_or((0.08, 0.1, 0.13, 1.0));
    let alpha = match st.config.appearance.glass_mode {
        GlassMode::WallpaperBlur => (st.config.appearance.opacity * 0.55).clamp(0.18, 0.72),
        GlassMode::Translucent => st.config.appearance.opacity.clamp(0.25, 0.96),
    };
    cr.set_source_rgba(r, g, b, alpha);
    let _ = cr.paint();
    cr.restore().ok();

    // Specular border.
    rounded_rect_path(
        cr,
        pill_rect.0 + 0.5,
        pill_rect.1 + 0.5,
        (pill_rect.2 - 1.0).max(1.0),
        (pill_rect.3 - 1.0).max(1.0),
        radius,
    );
    let (br, bg, bb, ba) =
        parse_hex_rgba(&theme.palette.dock_border).unwrap_or((1.0, 1.0, 1.0, 0.18));
    cr.set_source_rgba(br, bg, bb, ba);
    cr.set_line_width(theme.tokens.border_width_px.max(1.0));
    let _ = cr.stroke();

    // Render icons + separators + indicator dots.
    let _widget_reserve = widgets_reserve_px(bar, st.config.position);
    let icon_pack = st.config.appearance.icon_pack.clone();
    let dur_ms = st.config.animations.duration_ms;

    for (idx, slot_model) in st.slots.iter().enumerate() {
        let Some(slot_layout) = layout.slots.get(idx) else {
            continue;
        };
        let scale = st
            .springs
            .get(&slot_model.id)
            .map_or(slot_layout.scale, |sp| sp.value.max(0.8));

        if slot_model.is_separator {
            let (sx, sy, sw, sh) = match st.config.position {
                DockPosition::Bottom => (
                    slot_layout.center_main - 0.5,
                    pill_y + 12.0,
                    1.0,
                    (pill_h - 24.0).max(8.0),
                ),
                DockPosition::Left | DockPosition::Right => (
                    12.0,
                    slot_layout.center_main - 0.5,
                    (w - 24.0).max(8.0),
                    1.0,
                ),
            };
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
            cr.rectangle(sx, sy, sw, sh);
            let _ = cr.fill();
            continue;
        }

        let base = st.config.geometry.icon_size;
        let icon_px = (base * scale).round();
        let bounce = st.bounce_times.get(&slot_model.id).map_or(0.0, |t| {
            if st.config.animations.launch_bounce {
                bounce_offset(
                    u64::try_from(t.elapsed().as_millis()).unwrap_or(0),
                    u64::from(dur_ms),
                )
            } else {
                0.0
            }
        });
        let lift = if st.config.animations.hover_lift {
            slot_layout.offset_cross
        } else {
            0.0
        };

        let (ix, iy) = match st.config.position {
            DockPosition::Bottom => (
                slot_layout.center_main - icon_px * 0.5,
                h - st.config.geometry.padding_cross - icon_px - lift - bounce,
            ),
            DockPosition::Left => (
                st.config.geometry.padding_cross + lift + bounce,
                slot_layout.center_main - icon_px * 0.5,
            ),
            DockPosition::Right => (
                w - st.config.geometry.padding_cross - icon_px - lift - bounce,
                slot_layout.center_main - icon_px * 0.5,
            ),
        };

        let size_i32 = icon_px.round() as i32;
        if let Some(pb) = st.icon_cache.get_or_load(
            slot_model.icon_name.as_deref(),
            size_i32,
            icon_pack.as_deref(),
            &st.icon_resolver,
        ) {
            cr.set_source_pixbuf(&pb, ix, iy);
            let _ = cr.paint();
        } else {
            rounded_rect_path(cr, ix, iy, icon_px, icon_px, icon_px * 0.22);
            cr.set_source_rgba(0.28, 0.55, 0.95, 0.85);
            let _ = cr.fill();
        }

        // Running / Active / Urgent indicator dot.
        if !slot_model.windows.is_empty() || slot_model.is_active || slot_model.is_urgent {
            let (ir, ig, ib, ia) = if slot_model.is_urgent {
                parse_hex_rgba(&theme.palette.urgent).unwrap_or((1.0, 0.4, 0.4, 1.0))
            } else if slot_model.is_active {
                parse_hex_rgba(&theme.palette.indicator_active).unwrap_or((1.0, 1.0, 1.0, 1.0))
            } else {
                parse_hex_rgba(&theme.palette.indicator_running).unwrap_or((0.55, 0.72, 0.98, 1.0))
            };
            let dot_r = if slot_model.is_active { 3.0 } else { 2.2 };
            let (dx, dy) = match st.config.position {
                DockPosition::Bottom => (slot_layout.center_main, h - 4.5),
                DockPosition::Left => (4.5, slot_layout.center_main),
                DockPosition::Right => (w - 4.5, slot_layout.center_main),
            };
            cr.set_source_rgba(ir, ig, ib, ia);
            cr.arc(dx, dy, dot_r, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    }
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let deg = std::f64::consts::PI / 180.0;
    cr.new_sub_path();
    cr.arc(x + w - rad, y + rad, rad, -90.0 * deg, 0.0);
    cr.arc(x + w - rad, y + h - rad, rad, 0.0, 90.0 * deg);
    cr.arc(x + rad, y + h - rad, rad, 90.0 * deg, 180.0 * deg);
    cr.arc(x + rad, y + rad, rad, 180.0 * deg, 270.0 * deg);
    cr.close_path();
}

fn parse_hex_rgba(spec: &str) -> Option<(f64, f64, f64, f64)> {
    let s = spec.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some((
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                1.0,
            ));
        }
        if hex.len() == 8 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            return Some((
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                f64::from(a) / 255.0,
            ));
        }
    }
    if let Some(inner) = s.strip_prefix("rgba(").and_then(|v| v.strip_suffix(')')) {
        let parts: Vec<f64> = inner
            .split(',')
            .filter_map(|p| p.trim().parse().ok())
            .collect();
        if parts.len() == 4 {
            return Some((
                parts[0] / 255.0,
                parts[1] / 255.0,
                parts[2] / 255.0,
                parts[3],
            ));
        }
    }
    None
}

fn hit_test_slot(st: &SharedState, x: f64, y: f64) -> Option<DockSlotModel> {
    let layout = compute_layout_for(st);
    let coord = match st.config.position {
        DockPosition::Bottom => x,
        DockPosition::Left | DockPosition::Right => y,
    };
    for (idx, slot_layout) in layout.slots.iter().enumerate() {
        let half = slot_layout.size * 0.5 + st.config.geometry.icon_spacing * 0.5;
        if (coord - slot_layout.center_main).abs() <= half {
            return st.slots.get(idx).cloned();
        }
    }
    None
}

fn handle_left_click(st_rc: &Rc<RefCell<SharedState>>, da: &gtk4::DrawingArea, x: f64, y: f64) {
    let mut st = st_rc.borrow_mut();
    let Some(slot) = hit_test_slot(&st, x, y) else {
        return;
    };
    if slot.is_separator {
        return;
    }

    match &slot.kind {
        DockItemKind::Pinned(PinnedItem::Trash) => {
            drop(st);
            show_trash_popover(da);
            return;
        }
        DockItemKind::Pinned(PinnedItem::FolderStack {
            path,
            label,
            view_mode,
        }) => {
            let path = path.clone();
            let label = label.clone();
            let view_mode = *view_mode;
            drop(st);
            show_folder_stack(da, &label, &path, view_mode);
            return;
        }
        DockItemKind::Pinned(PinnedItem::AppGroup {
            label, desktop_ids, ..
        }) => {
            let label = label.clone();
            let ids = desktop_ids.clone();
            show_app_group(da, &label, &ids, &st.desktop_repo);
            return;
        }
        DockItemKind::Pinned(PinnedItem::ShowDesktop) => {
            let _ = st.shell.toggle_show_desktop();
            return;
        }
        DockItemKind::Pinned(PinnedItem::Launcher) => {
            st.shell.trigger_cinnamon_launcher();
            return;
        }
        DockItemKind::Pinned(PinnedItem::Expo) => {
            st.shell.trigger_cinnamon_expo();
            return;
        }
        DockItemKind::Pinned(PinnedItem::App { desktop_id }) => {
            if let Some(active_idx) = slot.windows.iter().position(|w| w.is_active) {
                let next_win = &slot.windows[(active_idx + 1) % slot.windows.len()];
                if slot.windows.len() == 1 {
                    let _ = st.shell.minimize_window(next_win.id);
                } else {
                    let _ = st.shell.focus_window(next_win.id);
                }
            } else if let Some(first) = slot.windows.first() {
                let _ = st.shell.focus_window(first.id);
            } else if let Some(app) = st.desktop_repo.find_by_id(desktop_id).cloned() {
                st.bounce_times.insert(slot.id.clone(), Instant::now());
                let _ = launch_desktop_app(&app);
            }
        }
        DockItemKind::RunningApp { .. } => {
            if let Some(first) = slot.windows.first() {
                if first.is_active && slot.windows.len() == 1 {
                    let _ = st.shell.minimize_window(first.id);
                } else {
                    let _ = st.shell.focus_window(first.id);
                }
            }
        }
        DockItemKind::Pinned(PinnedItem::Separator) => {}
    }
    da.queue_draw();
}

fn handle_right_click(
    app: &gtk4::Application,
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
    x: f64,
    y: f64,
) {
    let st = st_rc.borrow();
    if let Some(slot) = hit_test_slot(&st, x, y)
        && !slot.is_separator
    {
        match &slot.kind {
            DockItemKind::Pinned(PinnedItem::Trash) => {
                drop(st);
                show_trash_popover(da);
                return;
            }
            DockItemKind::Pinned(PinnedItem::FolderStack {
                path,
                label,
                view_mode,
            }) => {
                let path = path.clone();
                let label = label.clone();
                let view_mode = *view_mode;
                drop(st);
                show_folder_stack(da, &label, &path, view_mode);
                return;
            }
            _ => {
                let desktop_id = match &slot.kind {
                    DockItemKind::Pinned(PinnedItem::App { desktop_id }) => {
                        Some(desktop_id.as_str())
                    }
                    DockItemKind::RunningApp { desktop_id, .. } => desktop_id.as_deref(),
                    DockItemKind::Pinned(_) => None,
                };
                let app_entry: Option<DesktopApp> = desktop_id
                    .and_then(|id| st.desktop_repo.find_by_id(id))
                    .cloned();
                let recent = app_entry
                    .as_ref()
                    .map_or_else(Vec::new, |a| st.desktop_repo.recent_files_for(a, 5));
                let shell = Rc::clone(&st.shell);
                let wins = slot.windows.clone();
                let is_pinned = slot.is_pinned;
                let slot_id = slot.id.clone();
                drop(st);

                let st_pin = Rc::clone(st_rc);
                let da_pin = da.clone();
                let win_pin = dock_win.clone();
                let wb_pin = Rc::clone(wb_rc);

                let st_ml = Rc::clone(st_rc);
                let da_ml = da.clone();

                let st_mr = Rc::clone(st_rc);
                let da_mr = da.clone();

                show_app_jump_list(
                    da,
                    &slot_id,
                    app_entry.as_ref(),
                    &wins,
                    &recent,
                    is_pinned,
                    &shell,
                    AppMenuCallbacks {
                        on_toggle_pin: Box::new(move |id| {
                            let mut s = st_pin.borrow_mut();
                            toggle_pin_app(&mut s, id);
                            if let Some(xid) = window_xid(&win_pin) {
                                sync_window_geometry(&win_pin, xid, &mut s, &wb_pin.borrow());
                            }
                            da_pin.queue_draw();
                        }),
                        on_move_left: Box::new(move |id| {
                            let mut s = st_ml.borrow_mut();
                            move_pinned_app(&mut s, id, -1);
                            da_ml.queue_draw();
                        }),
                        on_move_right: Box::new(move |id| {
                            let mut s = st_mr.borrow_mut();
                            move_pinned_app(&mut s, id, 1);
                            da_mr.queue_draw();
                        }),
                    },
                );
                return;
            }
        }
    }
    drop(st);

    // Dock background context menu.
    let st_settings = Rc::clone(st_rc);
    let app_settings = app.clone();
    let dock_win_s = dock_win.clone();
    let da_s = da.clone();
    let wb_s = Rc::clone(wb_rc);

    let st_refresh = Rc::clone(st_rc);
    let da_refresh = da.clone();

    let app_quit = app.clone();

    show_dock_context_menu(
        da,
        Rc::new(move || {
            open_settings_dialog(&app_settings, &dock_win_s, &da_s, &st_settings, &wb_s);
        }),
        Rc::new(move || {
            let mut s = st_refresh.borrow_mut();
            let _ = s.desktop_repo.refresh();
            s.icon_cache.clear();
            rebuild_slots(&mut s);
            da_refresh.queue_draw();
        }),
        Rc::new(move || {
            app_quit.quit();
        }),
    );
}

/// Opens the GTK4 Settings window wired to live dock configuration reload.
fn open_settings_dialog(
    app: &gtk4::Application,
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
) {
    let mut st = st_rc.borrow_mut();
    if let Some(existing) = &st.settings_win {
        existing.present();
        return;
    }

    let cfg = st.config.clone();
    let st_cb = Rc::clone(st_rc);
    let dock_win_cb = dock_win.clone();
    let da_cb = da.clone();
    let wb_cb = Rc::clone(wb_rc);

    let settings_win = build_settings_window_with(
        app,
        cfg,
        Some(Box::new(move |updated: &IskeleConfig| {
            let mut s = st_cb.borrow_mut();
            s.config = updated.clone();
            s.theme_runtime.apply(&updated.appearance);
            s.icon_cache.clear();
            s.wallpaper_cache.invalidate();
            let worker = Rc::clone(&s.worker);
            wb_cb
                .borrow_mut()
                .set_placements(&updated.dock_widgets, &worker);
            rebuild_slots(&mut s);
            let shell = Rc::clone(&s.shell);
            if let Some(mon) = s.last_monitor.clone()
                && let Some(strip) = s.top_strip.as_mut()
            {
                strip.apply_config(&updated.top_strip, &worker, &shell, &mon);
            }
            if let Some(xid) = window_xid(&dock_win_cb) {
                sync_window_geometry(&dock_win_cb, xid, &mut s, &wb_cb.borrow());
            }
            da_cb.queue_draw();
        })),
    );

    let st_close = Rc::clone(st_rc);
    settings_win.connect_close_request(move |_| {
        st_close.borrow_mut().settings_win = None;
        glib::Propagation::Proceed
    });
    settings_win.present();
    st.settings_win = Some(settings_win);
}

fn toggle_pin_app(st: &mut SharedState, desktop_id: &str) {
    if let Some(pos) = st
        .config
        .pinned_items
        .iter()
        .position(|item| matches!(item, PinnedItem::App { desktop_id: id } if id == desktop_id))
    {
        st.config.pinned_items.remove(pos);
    } else {
        st.config.pinned_items.insert(
            st.config.pinned_items.len().min(2),
            PinnedItem::App {
                desktop_id: desktop_id.to_owned(),
            },
        );
    }
    let _ = save_config(&default_config_path(), &st.config);
    rebuild_slots(st);
}

fn move_pinned_app(st: &mut SharedState, desktop_id: &str, delta: isize) {
    let Some(pos) =
        st.config.pinned_items.iter().position(
            |item| matches!(item, PinnedItem::App { desktop_id: id } if id == desktop_id),
        )
    else {
        return;
    };
    let target = pos.saturating_add_signed(delta);
    if target < st.config.pinned_items.len() && target != pos {
        st.config.pinned_items.swap(pos, target);
        let _ = save_config(&default_config_path(), &st.config);
        rebuild_slots(st);
    }
}

fn pin_dropped_path(st: &mut SharedState, path: &Path) -> bool {
    if path.is_dir() {
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Folder")
            .to_owned();
        st.config.pinned_items.push(PinnedItem::FolderStack {
            path: path.to_path_buf(),
            label,
            view_mode: iskele_core::FolderStackViewMode::default(),
        });
        return true;
    }
    if path.extension().and_then(|e| e.to_str()) == Some("desktop")
        && let Some(id) = path.file_name().and_then(|s| s.to_str())
    {
        let already = st
            .config
            .pinned_items
            .iter()
            .any(|item| matches!(item, PinnedItem::App { desktop_id } if desktop_id == id));
        if !already {
            st.config.pinned_items.push(PinnedItem::App {
                desktop_id: id.to_owned(),
            });
            return true;
        }
    }
    false
}

fn poll_tick(
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
) {
    let mut st = st_rc.borrow_mut();

    // Refresh widget chips + top strip.
    let snaps = st.worker.snapshot_map();
    wb_rc.borrow().update_snapshots(&snaps);
    if let Some(strip) = &st.top_strip {
        strip.update_snapshots(&snaps);
    }

    // Poll X11 EWMH / XRandR events.
    let mut changed_windows = false;
    let mut new_windows: Option<Vec<WindowInfo>> = None;
    let mut new_monitors: Option<Vec<MonitorInfo>> = None;
    if let Some(tracker) = st.tracker.as_mut() {
        match tracker.poll_events() {
            Ok(events) if !events.is_empty() => {
                changed_windows = true;
                if let Ok(wins) = tracker.windows() {
                    new_windows = Some(wins);
                }
                if let Ok(mons) = tracker.monitors() {
                    new_monitors = Some(mons);
                }
            }
            Ok(_) => {}
            Err(err) => warn!("X11 poll_events error: {err}"),
        }
    }
    if let Some(wins) = new_windows {
        st.windows = wins;
    }
    if let Some(mons) = new_monitors {
        st.monitors = mons;
        st.wallpaper_cache.invalidate();
    }
    if changed_windows {
        rebuild_slots(&mut st);
        if let Some(xid) = window_xid(dock_win) {
            sync_window_geometry(dock_win, xid, &mut st, &wb_rc.borrow());
        }
        da.queue_draw();
    }

    // Check AutoHide / IntelliHide / Fullscreen hide state.
    let pointer_root = st.shell.query_pointer_root().ok();
    let hovered_dock = st.pointer_local.is_some();
    let at_edge = pointer_root.is_some_and(|(px, py)| {
        st.last_monitor
            .as_ref()
            .is_some_and(|m| match st.config.position {
                DockPosition::Bottom => py >= m.geometry.bottom() - 4,
                DockPosition::Left => px <= m.geometry.x + 4,
                DockPosition::Right => px >= m.geometry.right() - 4,
            })
    });

    let should_hide = if hovered_dock || at_edge {
        false
    } else if st.config.hide_for_fullscreen
        && st.last_monitor.as_ref().is_some_and(|m| {
            st.windows.iter().any(|w| {
                w.state.fullscreen && !w.state.minimized && w.geometry.intersects(m.geometry)
            })
        })
    {
        true
    } else {
        match st.config.hide_mode {
            HideMode::AlwaysVisible => false,
            HideMode::AutoHide => true,
            HideMode::IntelliHide => st
                .last_monitor
                .as_ref()
                .is_some_and(|m| intellihide_should_hide(st.last_dock_rect, m, &st.windows)),
        }
    };

    if should_hide != st.dock_hidden {
        st.dock_hidden = should_hide;
        if let Some(xid) = window_xid(dock_win) {
            sync_window_geometry(dock_win, xid, &mut st, &wb_rc.borrow());
        }
        da.queue_draw();
    }

    // Hover live preview trigger (~320ms dwell).
    if let (Some(slot_id), Some(started)) = (st.hovered_slot_id.clone(), st.hover_started_at)
        && st.preview_shown_for.as_deref() != Some(slot_id.as_str())
        && started.elapsed() >= Duration::from_millis(320)
        && let Some(slot) = st.slots.iter().find(|s| s.id == slot_id).cloned()
        && !slot.windows.is_empty()
    {
        st.preview_shown_for = Some(slot_id);
        let shell = Rc::clone(&st.shell);
        drop(st);
        show_window_previews(da, &slot.label, &slot.windows, &shell);
    }
}
