//! Floating GTK4 + `gdk4-x11` dock window, glass rendering, magnification, and interactions.

use crate::flyouts::{
    AppMenuCallbacks, DockMenuContext, show_app_group, show_app_jump_list, show_dock_context_menu,
    show_folder_stack, show_trash_popover, show_window_previews,
};
use crate::hover_panel::{
    HoverAnchor, HoverFill, HoverPanelCallbacks, HoverPanelHost, OwnedPinnedKind,
    hover_panel_is_open,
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
    DesktopApp, DesktopRepository, DockLayoutOutput, DockPosition, DockShell, FolderStackViewMode,
    GlassMode, HideMode, IconResolver, IconSlotInput, IskeleConfig, MagnificationConfig,
    MagnificationEngine, MonitorInfo, MultiMonitorMode, PinnedItem, Rect, SpringState,
    TrashService, WidgetAction, WidgetId, WidgetSnapshot, WindowId, WindowInfo, WindowTracker,
};
use iskele_desktop::matcher::desktop_ids_match;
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
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

const ICON_AREA_PADDING_X: f64 = 16.0;
const EXTRA_LIFT_HEADROOM: f64 = 44.0;
const WIDGET_DIVIDER_GAP: f64 = 8.0;
const HIDE_STIFFNESS: f64 = 650.0;
const HIDE_DAMPING: f64 = 1.0;
const LEAVE_GRACE_MS: u64 = 250;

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
    icon_candidates: Vec<String>,
    kind: DockItemKind,
    windows: Vec<WindowInfo>,
    is_pinned: bool,
    is_separator: bool,
    is_active: bool,
    is_urgent: bool,
}

#[derive(Default)]
struct IconCache {
    cache: HashMap<(String, String, i32), Option<Pixbuf>>,
}

impl IconCache {
    fn clear(&mut self) {
        self.cache.clear();
    }

    fn get_or_load(
        &mut self,
        candidates: &[String],
        logical_size: i32,
        scale: i32,
        icon_pack: Option<&str>,
        system_theme: Option<&str>,
        resolver: &FreedesktopIconResolver,
    ) -> Option<Pixbuf> {
        let first = candidates.first()?.trim();
        if first.is_empty() {
            return None;
        }
        let scale = scale.max(1);
        let phys_size = (logical_size * scale).max(16);
        let active_pack = icon_pack.or(system_theme);
        let cache_key = (
            first.to_owned(),
            active_pack.unwrap_or("").to_owned(),
            phys_size,
        );
        if let Some(cached) = self.cache.get(&cache_key) {
            return cached.clone();
        }

        let size_u32 = u32::try_from(phys_size).unwrap_or(64);
        let gtk_theme = gdk::Display::default().map(|d| gtk4::IconTheme::for_display(&d));
        let mut loaded: Option<Pixbuf> = None;

        for candidate in candidates {
            let name = candidate.trim();
            if name.is_empty() {
                continue;
            }
            if let Some(path) = resolver.resolve_icon(name, size_u32, active_pack)
                && let Ok(pb) = Pixbuf::from_file_at_scale(&path, phys_size, phys_size, true)
            {
                loaded = Some(pb);
                break;
            }
            if let Some(ref theme) = gtk_theme {
                let paintable = theme.lookup_icon(
                    name,
                    &[],
                    logical_size.max(16),
                    scale,
                    gtk4::TextDirection::None,
                    gtk4::IconLookupFlags::empty(),
                );
                if let Some(file) = paintable.file()
                    && let Some(path) = file.path()
                    && let Ok(pb) = Pixbuf::from_file_at_scale(&path, phys_size, phys_size, true)
                {
                    loaded = Some(pb);
                    break;
                }
            }
        }

        self.cache.insert(cache_key, loaded.clone());
        loaded
    }
}

struct PackedSlot {
    center_main: f64,
    width: f64,
    lift: f64,
}

struct PackedDock {
    pill_x: f64,
    pill_y: f64,
    pill_w: f64,
    pill_h: f64,
    icons_len: f64,
    effective_base: f64,
    slots: Vec<PackedSlot>,
    widget_x: i32,
    widget_y: i32,
}

struct SharedState {
    config: IskeleConfig,
    desktop_repo: LocalDesktopRepository,
    icon_resolver: FreedesktopIconResolver,
    system_icon_theme: Option<String>,
    icon_cache: IconCache,
    wallpaper_cache: WallpaperGlassCache,
    theme_runtime: ThemeRuntime,
    tracker: Option<X11WindowTracker>,
    shell: Rc<X11Shell>,
    worker: Rc<WidgetWorker>,
    windows: Vec<WindowInfo>,
    workspace_windows: Vec<WindowInfo>,
    monitors: Vec<MonitorInfo>,
    slots: Vec<DockSlotModel>,
    springs: HashMap<String, SpringState>,
    bounce_times: HashMap<String, Instant>,
    pointer_local: Option<(f64, f64)>,
    hovered_slot_id: Option<String>,
    dock_hidden: bool,
    leave_grace_started: Option<Instant>,
    last_hide_spring: SpringState,
    last_frame_us: Option<i64>,
    last_dock_rect: Rect,
    last_pill_height_logical: f64,
    last_widgets_w: f64,
    last_widgets_h: f64,
    last_anchor_pos: (i32, i32),
    last_shape_hidden: Option<bool>,
    scale_factor: i32,
    last_monitor: Option<MonitorInfo>,
    top_strip: Option<TopStripWindow>,
    settings_win: Option<gtk4::ApplicationWindow>,
    setup_win: Option<gtk4::ApplicationWindow>,
}

/// Normalizes `(stiffness, damping_ratio)` so legacy raw damping values (e.g. `26.0`)
/// map cleanly onto the `ζ ~ 1.0` critically-damped range expected by `iskele-physics`.
pub fn effective_spring_params(cfg: &MagnificationConfig) -> (f64, f64) {
    let stiffness = cfg.spring_stiffness.clamp(120.0, 1200.0);
    let damping = if cfg.spring_damping > 2.5 {
        // Legacy configs stored raw c ≈ 2*sqrt(k) (e.g. 26.0); convert to damping ratio ζ.
        (cfg.spring_damping / (2.0 * stiffness.sqrt())).clamp(0.85, 1.15)
    } else {
        cfg.spring_damping.clamp(0.5, 1.8)
    };
    (stiffness, damping)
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
    let workspace_windows = tracker.as_ref().map_or_else(
        || windows.clone(),
        X11WindowTracker::current_workspace_windows,
    );

    let mut desktop_repo = LocalDesktopRepository::default();
    if let Err(err) = desktop_repo.refresh() {
        warn!("desktop scan error: {err}");
    }

    let theme_runtime = ThemeRuntime::install(&initial_config.appearance);
    let worker = Rc::new(WidgetWorker::start_with_weather_city(Some(
        initial_config.weather_city.clone(),
    )));
    let primary_monitor = select_target_monitor(initial_config, &monitors, &windows, &shell)
        .unwrap_or_else(fallback_monitor);
    let system_icon_theme = read_cinnamon_icon_theme();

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
        system_icon_theme,
        icon_cache: IconCache::default(),
        wallpaper_cache: WallpaperGlassCache::default(),
        theme_runtime,
        tracker,
        shell: Rc::clone(&shell),
        worker: Rc::clone(&worker),
        windows,
        workspace_windows,
        monitors,
        slots: Vec::new(),
        springs: HashMap::new(),
        bounce_times: HashMap::new(),
        pointer_local: None,
        hovered_slot_id: None,
        dock_hidden: initial_config.hide_mode == HideMode::AutoHide,
        leave_grace_started: None,
        last_hide_spring: SpringState {
            value: if initial_config.hide_mode == HideMode::AutoHide {
                1.0
            } else {
                0.0
            },
            velocity: 0.0,
        },
        last_frame_us: None,
        last_dock_rect: Rect::default(),
        last_pill_height_logical: initial_config.geometry.icon_size
            + initial_config.geometry.padding_cross * 2.0,
        last_widgets_w: 0.0,
        last_widgets_h: 0.0,
        last_anchor_pos: (-1, -1),
        last_shape_hidden: None,
        scale_factor: 1,
        last_monitor: Some(primary_monitor),
        top_strip,
        settings_win: None,
        setup_win: None,
    }));

    rebuild_slots(&mut state.borrow_mut());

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
        flyout_position(initial_config.position),
        &worker,
    )));
    widgets_bar
        .borrow()
        .set_theme_colors(state.borrow().theme_runtime.cairo_colors());

    // Position widget chips explicitly via margin_start/margin_top so they move in lockstep with the pill.
    let anchor_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Start)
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
        .default_width(480)
        .default_height(112)
        .child(&overlay)
        .build();
    dock_window.add_css_class("iskele-window");

    // Wire Settings / Setup callbacks into QuickSettings flyout footer buttons.
    {
        let app_s = app.clone();
        let dw_s = dock_window.clone();
        let da_s = drawing_area.clone();
        let st_s = Rc::clone(&state);
        let wb_s = Rc::clone(&widgets_bar);
        let ab_s = anchor_box.clone();

        let app_w = app.clone();
        let dw_w = dock_window.clone();
        let da_w = drawing_area.clone();
        let st_w = Rc::clone(&state);
        let wb_w = Rc::clone(&widgets_bar);
        let ab_w = anchor_box.clone();

        widgets_bar.borrow().set_shell_actions(
            Some(Rc::new(move || {
                open_settings_dialog(&app_s, &dw_s, &da_s, &st_s, &wb_s, &ab_s);
            })),
            Some(Rc::new(move || {
                open_setup_wizard(&app_w, &dw_w, &da_w, &st_w, &wb_w, &ab_w);
            })),
        );

        let dw_c = dock_window.clone();
        let da_c = drawing_area.clone();
        let st_c = Rc::clone(&state);
        let wb_c = Rc::clone(&widgets_bar);
        let ab_c = anchor_box.clone();
        widgets_bar
            .borrow()
            .set_weather_city_handler(Some(Rc::new(move |city: String| {
                let trimmed = city.trim();
                if trimmed.is_empty() {
                    return;
                }
                let mut updated = st_c.borrow().config.clone();
                trimmed.clone_into(&mut updated.weather_city);
                let _ = save_config(&default_config_path(), &updated);
                apply_updated_config(&updated, &st_c, &dw_c, &da_c, &wb_c, &ab_c);
            })));
    }

    // Allow right-clicking anywhere on the widget bar to open the rich Dock Context Menu.
    {
        let ab_rclick = gtk4::GestureClick::builder()
            .button(3)
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        let app_rc = app.clone();
        let dw_rc = dock_window.clone();
        let da_rc = drawing_area.clone();
        let st_rc = Rc::clone(&state);
        let wb_rc = Rc::clone(&widgets_bar);
        let ab_rc = anchor_box.clone();
        ab_rclick.connect_pressed(move |g, _n, x, y| {
            let (ox, oy) = (
                f64::from(ab_rc.margin_start()),
                f64::from(ab_rc.margin_top()),
            );
            g.set_state(gtk4::EventSequenceState::Claimed);
            show_bg_context_menu(
                &app_rc,
                &dw_rc,
                &da_rc,
                &st_rc,
                &wb_rc,
                &ab_rc,
                ox + x,
                oy + y,
            );
        });
        anchor_box.add_controller(ab_rclick);
    }

    // Configure X11 dock window properties and geometry on realize and map.
    let st_realize = Rc::clone(&state);
    let wb_realize = Rc::clone(&widgets_bar);
    let da_realize = drawing_area.clone();
    let ab_realize = anchor_box.clone();
    dock_window.connect_realize(move |win| {
        if let Some(xid) = window_xid(win) {
            let mut st = st_realize.borrow_mut();
            let _ = st.shell.configure_dock_window(xid);
            sync_window_geometry(
                win,
                xid,
                &mut st,
                &wb_realize.borrow(),
                &da_realize,
                &ab_realize,
            );
        }
    });

    let st_map = Rc::clone(&state);
    let wb_map = Rc::clone(&widgets_bar);
    let da_map = drawing_area.clone();
    let ab_map = anchor_box.clone();
    dock_window.connect_map(move |win| {
        if let Some(xid) = window_xid(win) {
            let mut st = st_map.borrow_mut();
            let _ = st.shell.configure_dock_window(xid);
            sync_window_geometry(win, xid, &mut st, &wb_map.borrow(), &da_map, &ab_map);
            let _ = st.shell.raise_dock_window(xid);
        }
        let win_idle = win.clone();
        let st_idle = Rc::clone(&st_map);
        let wb_idle = Rc::clone(&wb_map);
        let da_idle = da_map.clone();
        let ab_idle = ab_map.clone();
        glib::idle_add_local_once(move || {
            if let Some(xid) = window_xid(&win_idle) {
                let mut st = st_idle.borrow_mut();
                sync_window_geometry(
                    &win_idle,
                    xid,
                    &mut st,
                    &wb_idle.borrow(),
                    &da_idle,
                    &ab_idle,
                );
                let _ = st.shell.raise_dock_window(xid);
                da_idle.queue_draw();
            }
        });
    });

    // Draw background glass pill, blurred wallpaper, icons, indicators, and hover tooltip.
    let st_draw = Rc::clone(&state);
    let wb_draw = Rc::clone(&widgets_bar);
    drawing_area.set_draw_func(move |_area, cr, width, height| {
        let mut st = st_draw.borrow_mut();
        draw_dock(cr, width, height, &mut st, &wb_draw.borrow());
    });

    let da_redraw = drawing_area.clone();
    crate::hover_panel::set_dock_redraw(Rc::new(move || {
        da_redraw.queue_draw();
    }));

    let hover_panel = Rc::new(HoverPanelHost::new(
        app,
        Rc::clone(&shell),
        Rc::clone(&worker),
        HoverPanelCallbacks {
            on_open_settings: {
                let app_s = app.clone();
                let dw_s = dock_window.clone();
                let da_s = drawing_area.clone();
                let st_s = Rc::clone(&state);
                let wb_s = Rc::clone(&widgets_bar);
                let ab_s = anchor_box.clone();
                Rc::new(move || {
                    open_settings_dialog(&app_s, &dw_s, &da_s, &st_s, &wb_s, &ab_s);
                })
            },
            on_toggle_show_desktop: {
                let st_s = Rc::clone(&state);
                Rc::new(move || {
                    let _ = st_s.borrow().shell.toggle_show_desktop();
                })
            },
            on_launcher: {
                let st_s = Rc::clone(&state);
                Rc::new(move || {
                    st_s.borrow().shell.trigger_cinnamon_launcher();
                })
            },
            on_expo: {
                let st_s = Rc::clone(&state);
                Rc::new(move || {
                    st_s.borrow().shell.trigger_cinnamon_expo();
                })
            },
        },
    ));
    hover_panel.set_apps(state.borrow().desktop_repo.apps().to_vec());

    // Pointer motion for smooth magnification + hover panels.
    let motion = gtk4::EventControllerMotion::new();
    let st_move = Rc::clone(&state);
    let da_move = drawing_area.clone();
    let hp_move = Rc::clone(&hover_panel);
    motion.connect_motion(move |_ctrl, x, y| {
        let mut st = st_move.borrow_mut();
        st.pointer_local = Some((x, y));
        st.leave_grace_started = None;
        let win_w = f64::from(da_move.width().max(1));
        let win_h = f64::from(da_move.height().max(1));
        let hit_slot = hit_test_slot(&st, win_w, win_h, x, y);
        let hit = hit_slot.as_ref().map(|s| s.id.clone());
        if hit != st.hovered_slot_id {
            st.hovered_slot_id = hit;
        }
        hp_move.cancel_close();
        if crate::flyouts::has_open_popover() || !st.config.animations.hover_panel {
            hp_move.hide_now();
        } else if let Some(slot) = hit_slot.filter(|slot| !slot.is_separator) {
            if let (Some(fill), Some(anchor)) = (
                hover_fill_for_slot(&st, &slot),
                hover_anchor_for_slot(&st, &da_move, &slot.id),
            ) {
                hp_move.hover_slot(fill, anchor);
            } else {
                hp_move.schedule_close();
            }
        } else {
            hp_move.schedule_close();
        }
        da_move.queue_draw();
    });

    let st_leave = Rc::clone(&state);
    let da_leave = drawing_area.clone();
    let hp_leave = Rc::clone(&hover_panel);
    motion.connect_leave(move |_| {
        let mut st = st_leave.borrow_mut();
        st.pointer_local = None;
        st.hovered_slot_id = None;
        hp_leave.schedule_close();
        da_leave.queue_draw();
    });
    drawing_area.add_controller(motion);

    // Left click: focus/minimize single window, previews for multi-window, or launch/open item.
    let left_click = gtk4::GestureClick::builder().button(1).build();
    let st_lclick = Rc::clone(&state);
    let da_lclick = drawing_area.clone();
    let hp_lclick = Rc::clone(&hover_panel);
    left_click.connect_pressed(move |_g, _n, x, y| {
        hp_lclick.hide_now();
        handle_left_click(&st_lclick, &da_lclick, x, y);
    });
    drawing_area.add_controller(left_click);

    // Middle click: open a fresh instance of the clicked app.
    let middle_click = gtk4::GestureClick::builder().button(2).build();
    let st_mclick = Rc::clone(&state);
    let da_mclick = drawing_area.clone();
    middle_click.connect_pressed(move |_g, _n, x, y| {
        let mut st = st_mclick.borrow_mut();
        let win_w = f64::from(da_mclick.width().max(1));
        let win_h = f64::from(da_mclick.height().max(1));
        let Some(slot) = hit_test_slot(&st, win_w, win_h, x, y) else {
            return;
        };
        let desktop_id = match &slot.kind {
            DockItemKind::Pinned(PinnedItem::App { desktop_id }) => Some(desktop_id.as_str()),
            DockItemKind::RunningApp { desktop_id } => desktop_id.as_deref(),
            DockItemKind::Pinned(_) => None,
        };
        if let Some(id) = desktop_id
            && let Some(app) = st.desktop_repo.find_by_id(id).cloned()
        {
            st.bounce_times.insert(slot.id, Instant::now());
            let _ = launch_desktop_app(&app);
            da_mclick.queue_draw();
        }
    });
    drawing_area.add_controller(middle_click);

    // Right click: Jump List on slot, or Dock context menu on background.
    let right_click = gtk4::GestureClick::builder().button(3).build();
    let st_rclick = Rc::clone(&state);
    let da_rclick = drawing_area.clone();
    let win_rclick = dock_window.clone();
    let wb_rclick = Rc::clone(&widgets_bar);
    let ab_rclick = anchor_box.clone();
    let app_rclick = app.clone();
    let hp_rclick = Rc::clone(&hover_panel);
    right_click.connect_pressed(move |_g, _n, x, y| {
        hp_rclick.hide_now();
        handle_right_click(
            &app_rclick,
            &win_rclick,
            &da_rclick,
            &st_rclick,
            &wb_rclick,
            &ab_rclick,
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
    let ab_drop = anchor_box.clone();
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
                        sync_window_geometry(
                            &win_drop,
                            xid,
                            &mut st,
                            &wb_drop.borrow(),
                            &da_drop,
                            &ab_drop,
                        );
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

    // VSync frame-clock animation callback (~60/90Hz synchronized with monitor refresh).
    let st_anim = Rc::clone(&state);
    let win_anim = dock_window.clone();
    let ab_anim = anchor_box.clone();
    let wb_anim = Rc::clone(&widgets_bar);
    drawing_area.add_tick_callback(move |da, clock| {
        let now_us = clock.frame_time();
        let mut st = st_anim.borrow_mut();
        let dt = st.last_frame_us.map_or(1.0 / 60.0, |prev| {
            let delta = (now_us.saturating_sub(prev)) as f64 / 1_000_000.0;
            delta.clamp(0.001, 0.05)
        });
        st.last_frame_us = Some(now_us);

        let win_w = f64::from(da.width().max(1));
        let win_h = f64::from(da.height().max(1));
        let dirty = step_animations(&mut st, dt, win_w, win_h);

        let vis = (1.0 - st.last_hide_spring.value).clamp(0.0, 1.0);
        ab_anim.set_opacity(vis);
        ab_anim.set_visible(vis > 0.04);

        // Sync lockstep widget position and XShape click-through when slide completes.
        if dirty {
            let packed = pack_sprung_slots(&st, win_w, win_h, st.last_widgets_w);
            sync_anchor_box_position(&mut st, &packed, &ab_anim);
            da.queue_draw();
        }
        let shape_hidden = st.dock_hidden && st.last_hide_spring.value > 0.9;
        if st.last_shape_hidden != Some(shape_hidden)
            && let Some(xid) = window_xid(&win_anim)
        {
            update_input_shape(&st, xid, &wb_anim.borrow(), win_w, win_h);
            st.last_shape_hidden = Some(shape_hidden);
        }

        glib::ControlFlow::Continue
    });

    // Responsive 30ms X11 EWMH + edge-hover / IntelliHide visibility check.
    let st_vis = Rc::clone(&state);
    let win_vis = dock_window.clone();
    let da_vis = drawing_area.clone();
    let wb_vis = Rc::clone(&widgets_bar);
    let ab_vis = anchor_box.clone();
    glib::timeout_add_local(Duration::from_millis(30), move || {
        poll_visibility(&win_vis, &da_vis, &st_vis, &wb_vis, &ab_vis);
        glib::ControlFlow::Continue
    });

    // Periodic widget chip text refresh (~250ms).
    let st_widgets = Rc::clone(&state);
    let win_widgets = dock_window.clone();
    let da_widgets = drawing_area.clone();
    let wb_widgets = Rc::clone(&widgets_bar);
    let ab_widgets = anchor_box.clone();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let mut st = st_widgets.borrow_mut();
        let snaps = st.worker.snapshot_map();
        wb_widgets.borrow().update_snapshots(&snaps);
        if let Some(strip) = &st.top_strip {
            strip.update_snapshots(&snaps);
        }
        let (w_new, h_new) = measure_widgets(&wb_widgets.borrow(), st.config.position);
        if !crate::flyouts::has_open_popover()
            && !hover_panel_is_open()
            && ((w_new - st.last_widgets_w).abs() > 2.0 || (h_new - st.last_widgets_h).abs() > 2.0)
            && let Some(xid) = window_xid(&win_widgets)
        {
            sync_window_geometry(
                &win_widgets,
                xid,
                &mut st,
                &wb_widgets.borrow(),
                &da_widgets,
                &ab_widgets,
            );
            da_widgets.queue_draw();
        }
        glib::ControlFlow::Continue
    });

    dock_window.present();
    info!(
        monitor = %state.borrow().last_monitor.as_ref().map_or("default", |m| m.name.as_str()),
        "İskele dock window presented"
    );
}

fn read_cinnamon_icon_theme() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.cinnamon.desktop.interface", "icon-theme"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout)
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .to_owned();
    if val.is_empty() { None } else { Some(val) }
}

fn flyout_position(pos: DockPosition) -> gtk4::PositionType {
    match pos {
        DockPosition::Bottom => gtk4::PositionType::Top,
        DockPosition::Left => gtk4::PositionType::Right,
        DockPosition::Right => gtk4::PositionType::Left,
    }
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

fn is_trailing_pinned_item(item: &PinnedItem) -> bool {
    matches!(
        item,
        PinnedItem::FolderStack { .. } | PinnedItem::ShowDesktop | PinnedItem::Trash
    )
}

fn icon_candidates_for_app(app: Option<&DesktopApp>, fallback: &str) -> Vec<String> {
    let mut list = Vec::new();
    if let Some(icon) = app.and_then(|a| a.icon.as_deref())
        && !icon.trim().is_empty()
    {
        list.push(icon.trim().to_owned());
    }
    if !fallback.trim().is_empty() {
        list.push(fallback.trim().to_owned());
    }
    list.push("application-x-executable".to_owned());
    list
}

fn pinned_item_to_slot(
    idx: usize,
    item: &PinnedItem,
    st: &SharedState,
    grouped_windows: &mut HashMap<String, Vec<WindowInfo>>,
    matched_desktop_ids: &mut HashSet<String>,
) -> DockSlotModel {
    match item {
        PinnedItem::App { desktop_id } => {
            let app = st.desktop_repo.find_by_id(desktop_id);
            let canonical_id = app.map_or(desktop_id.as_str(), |a| a.desktop_id.as_str());
            matched_desktop_ids.insert(desktop_id.clone());
            matched_desktop_ids.insert(canonical_id.to_owned());
            let mut wins = grouped_windows.remove(canonical_id).unwrap_or_default();
            if canonical_id != desktop_id
                && let Some(extra) = grouped_windows.remove(desktop_id)
            {
                wins.extend(extra);
            }
            let is_active = wins.iter().any(|w| w.is_active);
            let is_urgent = wins.iter().any(|w| w.state.urgent);
            DockSlotModel {
                id: desktop_id.clone(),
                label: app.map_or_else(|| desktop_id.clone(), |a| a.name.clone()),
                icon_candidates: icon_candidates_for_app(app, desktop_id),
                kind: DockItemKind::Pinned(item.clone()),
                windows: wins,
                is_pinned: true,
                is_separator: false,
                is_active,
                is_urgent,
            }
        }
        PinnedItem::FolderStack { label, .. } => DockSlotModel {
            id: format!("stack-{idx}"),
            label: label.clone(),
            icon_candidates: vec!["folder".to_owned(), "inode-directory".to_owned()],
            kind: DockItemKind::Pinned(item.clone()),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: false,
            is_active: false,
            is_urgent: false,
        },
        PinnedItem::AppGroup { id, label, .. } => DockSlotModel {
            id: id.clone(),
            label: label.clone(),
            icon_candidates: vec![
                "folder-visiting".to_owned(),
                "folder".to_owned(),
                "view-app-grid-symbolic".to_owned(),
            ],
            kind: DockItemKind::Pinned(item.clone()),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: false,
            is_active: false,
            is_urgent: false,
        },
        PinnedItem::Separator => DockSlotModel {
            id: format!("sep-{idx}"),
            label: String::new(),
            icon_candidates: Vec::new(),
            kind: DockItemKind::Pinned(item.clone()),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: true,
            is_active: false,
            is_urgent: false,
        },
        PinnedItem::Trash => {
            let empty = FreedesktopTrash::default()
                .state()
                .map_or(true, |s| s.is_empty);
            DockSlotModel {
                id: "trash".to_owned(),
                label: "Trash".to_owned(),
                icon_candidates: if empty {
                    vec!["user-trash".to_owned(), "trash-empty".to_owned()]
                } else {
                    vec![
                        "user-trash-full".to_owned(),
                        "trash-full".to_owned(),
                        "user-trash".to_owned(),
                    ]
                },
                kind: DockItemKind::Pinned(item.clone()),
                windows: Vec::new(),
                is_pinned: true,
                is_separator: false,
                is_active: false,
                is_urgent: false,
            }
        }
        PinnedItem::ShowDesktop => DockSlotModel {
            id: "show-desktop".to_owned(),
            label: "Show Desktop".to_owned(),
            icon_candidates: vec![
                "show-desktop".to_owned(),
                "user-desktop".to_owned(),
                "desktop".to_owned(),
            ],
            kind: DockItemKind::Pinned(item.clone()),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: false,
            is_active: false,
            is_urgent: false,
        },
        PinnedItem::Launcher => DockSlotModel {
            id: "launcher".to_owned(),
            label: "Applications".to_owned(),
            icon_candidates: vec![
                "linuxmint-logo-filled-ring".to_owned(),
                "linuxmint-logo-ring".to_owned(),
                "linuxmint-logo-badge".to_owned(),
                "linuxmint-logo".to_owned(),
                "distributor-logo-linux-mint".to_owned(),
                "view-app-grid-symbolic".to_owned(),
                "applications-other".to_owned(),
            ],
            kind: DockItemKind::Pinned(item.clone()),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: false,
            is_active: false,
            is_urgent: false,
        },
        PinnedItem::Expo => DockSlotModel {
            id: "expo".to_owned(),
            label: "Expo".to_owned(),
            icon_candidates: vec![
                "preferences-desktop-workspaces".to_owned(),
                "view-paged-symbolic".to_owned(),
            ],
            kind: DockItemKind::Pinned(item.clone()),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: false,
            is_active: false,
            is_urgent: false,
        },
    }
}

fn rebuild_slots(st: &mut SharedState) {
    let mut grouped_windows: HashMap<String, Vec<WindowInfo>> = HashMap::new();
    let mut ungrouped_windows: HashMap<String, Vec<WindowInfo>> = HashMap::new();

    let pinned_ids: Vec<String> = st
        .config
        .pinned_items
        .iter()
        .filter_map(|item| match item {
            PinnedItem::App { desktop_id } => Some(desktop_id.clone()),
            _ => None,
        })
        .collect();

    for win in &st.windows {
        if win.state.skip_taskbar {
            continue;
        }
        if let Some(app) = st
            .desktop_repo
            .match_window_preferring_pinned(win, &pinned_ids)
        {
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
    let mut leading_slots = Vec::new();
    let mut trailing_slots = Vec::new();

    for (idx, item) in st.config.pinned_items.iter().enumerate() {
        let slot = pinned_item_to_slot(
            idx,
            item,
            st,
            &mut grouped_windows,
            &mut matched_desktop_ids,
        );
        if is_trailing_pinned_item(item) {
            trailing_slots.push(slot);
        } else {
            leading_slots.push(slot);
        }
    }

    let mut running_slots = Vec::new();
    let mut running_matched: Vec<(String, Vec<WindowInfo>)> = grouped_windows.into_iter().collect();
    running_matched.sort_by(|a, b| a.0.cmp(&b.0));
    for (desktop_id, wins) in running_matched {
        if matched_desktop_ids.contains(&desktop_id) {
            continue;
        }
        let app = st.desktop_repo.find_by_id(&desktop_id);
        // Merge duplicate alias desktop entries that share the same StartupWMClass with a pinned slot.
        if let Some(wm_class) = app
            .and_then(|a| a.startup_wm_class.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(pinned_slot) = leading_slots.iter_mut().find(|slot| {
                matches!(&slot.kind, DockItemKind::Pinned(PinnedItem::App { desktop_id: pid })
                    if st
                        .desktop_repo
                        .find_by_id(pid)
                        .and_then(|pa| pa.startup_wm_class.as_deref())
                        .is_some_and(|pw| pw.eq_ignore_ascii_case(wm_class)))
            })
        {
            pinned_slot.windows.extend(wins);
            pinned_slot.is_active = pinned_slot.windows.iter().any(|w| w.is_active);
            pinned_slot.is_urgent = pinned_slot.windows.iter().any(|w| w.state.urgent);
            continue;
        }
        let is_active = wins.iter().any(|w| w.is_active);
        let is_urgent = wins.iter().any(|w| w.state.urgent);
        running_slots.push(DockSlotModel {
            id: desktop_id.clone(),
            label: app.map_or_else(|| desktop_id.clone(), |a| a.name.clone()),
            icon_candidates: icon_candidates_for_app(app, &desktop_id),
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
        let candidates = vec![
            key.clone(),
            wm_class.to_lowercase(),
            "application-x-executable".to_owned(),
        ];
        running_slots.push(DockSlotModel {
            id: format!("wm:{key}"),
            label: wm_class,
            icon_candidates: candidates,
            kind: DockItemKind::RunningApp { desktop_id: None },
            windows: wins,
            is_pinned: false,
            is_separator: false,
            is_active,
            is_urgent,
        });
    }

    let mut slots = leading_slots;
    if slots.last().is_some_and(|s| s.is_separator) && running_slots.is_empty() {
        // Avoid double separator before trailing items when no running apps exist.
    } else if !running_slots.is_empty()
        && !slots.is_empty()
        && !slots.last().is_some_and(|s| s.is_separator)
    {
        slots.push(DockSlotModel {
            id: "sep-running".to_owned(),
            label: String::new(),
            icon_candidates: Vec::new(),
            kind: DockItemKind::Pinned(PinnedItem::Separator),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: true,
            is_active: false,
            is_urgent: false,
        });
    }
    slots.extend(running_slots);

    if !trailing_slots.is_empty()
        && !slots.is_empty()
        && !slots.last().is_some_and(|s| s.is_separator)
    {
        slots.push(DockSlotModel {
            id: "sep-trailing".to_owned(),
            label: String::new(),
            icon_candidates: Vec::new(),
            kind: DockItemKind::Pinned(PinnedItem::Separator),
            windows: Vec::new(),
            is_pinned: true,
            is_separator: true,
            is_active: false,
            is_urgent: false,
        });
    }
    slots.extend(trailing_slots);

    st.slots = slots;
}

fn compute_target_layout(st: &SharedState, pointer_pill_main: Option<f64>) -> DockLayoutOutput {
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

    DefaultMagnificationEngine.compute_layout(
        &inputs,
        pointer_pill_main,
        st.config.geometry.icon_spacing,
        st.config.geometry.padding_main,
        st.config.geometry.padding_cross,
        &st.config.magnification,
    )
}

/// Computes resting `(eff_base, eff_spacing, eff_pad_main)` for `avail_for_icons` so
/// icons stay as large as possible before scaling down cleanly to avoid clipping.
fn solve_icon_fit(
    icon_count: f64,
    sep_count: f64,
    total_slots: usize,
    scale_sum: f64,
    base: f64,
    spacing: f64,
    pad_main: f64,
    avail_for_icons: f64,
) -> (f64, f64, f64) {
    let gaps = total_slots.saturating_sub(1) as f64;
    let natural = pad_main * 2.0 + scale_sum * base + sep_count * SEPARATOR_WIDTH + gaps * spacing;
    if natural <= avail_for_icons || icon_count <= 0.0 {
        return (base, spacing, pad_main);
    }

    // First trim padding and spacing so icons remain full-sized as long as possible.
    let eff_pad_main = pad_main.min(8.0);
    let eff_spacing = spacing.min(4.0);
    let trimmed =
        eff_pad_main * 2.0 + scale_sum * base + sep_count * SEPARATOR_WIDTH + gaps * eff_spacing;
    if trimmed <= avail_for_icons {
        return (base, eff_spacing, eff_pad_main);
    }

    // Still tight: tighten spacing/padding minimally and solve directly for effective icon size.
    let min_pad = pad_main.min(6.0);
    let min_sp = spacing.min(3.0);
    let fixed = min_pad * 2.0 + sep_count * SEPARATOR_WIDTH + gaps * min_sp;
    let eff_base = ((avail_for_icons - fixed) / scale_sum.max(1.0)).clamp(30.0, base);
    (eff_base, min_sp, min_pad)
}

/// Packs slots in lockstep with their current sprung `scale` values and centers the
/// unified pill (icons + inline widgets) horizontally inside `(win_w, win_h)`.
fn pack_sprung_slots(st: &SharedState, win_w: f64, win_h: f64, widget_w: f64) -> PackedDock {
    let base = st.config.geometry.icon_size;
    let spacing = st.config.geometry.icon_spacing;
    let pad_main = st.config.geometry.padding_main;
    let pad_cross = st.config.geometry.padding_cross;

    let widget_section_w = if widget_w > 0.0 {
        widget_w + WIDGET_DIVIDER_GAP + 10.0
    } else {
        0.0
    };
    let window_main = match st.config.position {
        DockPosition::Bottom => win_w,
        DockPosition::Left | DockPosition::Right => win_h,
    };
    let avail_for_icons = (window_main - widget_section_w).max(160.0);

    let mut icon_count = 0.0;
    let mut sep_count = 0.0;
    let mut scale_sum = 0.0;
    for slot in &st.slots {
        if slot.is_separator {
            sep_count += 1.0;
        } else {
            icon_count += 1.0;
            let sc = st
                .springs
                .get(&slot.id)
                .map_or(1.0, |sp| sp.value.clamp(0.8, 2.5));
            scale_sum += sc;
        }
    }

    // Pill height depends ONLY on resting icon fit (never jumps during hover magnification!).
    let (rest_base, _, _) = solve_icon_fit(
        icon_count,
        sep_count,
        st.slots.len(),
        icon_count,
        base,
        spacing,
        pad_main,
        avail_for_icons,
    );
    let pad_c = if rest_base < base {
        pad_cross.min(8.0)
    } else {
        pad_cross
    };
    let pill_h = (rest_base + pad_c * 2.0).max(st.last_widgets_h + 12.0);

    let (eff_base, eff_spacing, eff_pad_main) = solve_icon_fit(
        icon_count,
        sep_count,
        st.slots.len(),
        scale_sum,
        base,
        spacing,
        pad_main,
        avail_for_icons,
    );

    let mut cursor = eff_pad_main;
    let mut local_slots = Vec::with_capacity(st.slots.len());
    for (idx, slot) in st.slots.iter().enumerate() {
        let scale = if slot.is_separator {
            1.0
        } else {
            st.springs
                .get(&slot.id)
                .map_or(1.0, |sp| sp.value.clamp(0.8, 2.5))
        };
        let width = if slot.is_separator {
            SEPARATOR_WIDTH
        } else {
            eff_base * scale
        };
        let lift = if slot.is_separator || !st.config.animations.hover_lift {
            0.0
        } else {
            ((scale - 1.0) * eff_base * 0.5).max(0.0)
        };
        let center_local = cursor + width * 0.5;
        local_slots.push((center_local, width, lift));
        cursor += width;
        if idx + 1 < st.slots.len() {
            cursor += eff_spacing;
        }
    }
    let icons_len = cursor + eff_pad_main;

    let (pill_x, pill_y, pill_w, pill_draw_h) = match st.config.position {
        DockPosition::Bottom => {
            let pw = (icons_len + widget_section_w).min(win_w);
            let px = ((win_w - pw) * 0.5).max(0.0);
            let py = (win_h - pill_h).max(0.0);
            (px, py, pw, pill_h)
        }
        DockPosition::Left => {
            let ph = (icons_len + widget_section_w).min(win_h);
            let py = ((win_h - ph) * 0.5).max(0.0);
            (0.0, py, pill_h.min(win_w), ph)
        }
        DockPosition::Right => {
            let ph = (icons_len + widget_section_w).min(win_h);
            let py = ((win_h - ph) * 0.5).max(0.0);
            ((win_w - pill_h).max(0.0), py, pill_h.min(win_w), ph)
        }
    };

    let pill_origin_main = match st.config.position {
        DockPosition::Bottom => pill_x,
        DockPosition::Left | DockPosition::Right => pill_y,
    };

    let slots = local_slots
        .into_iter()
        .map(|(center_local, width, lift)| PackedSlot {
            center_main: pill_origin_main + center_local,
            width,
            lift,
        })
        .collect();

    let hide_progress = st.last_hide_spring.value;
    let (hide_dx, hide_dy) = match st.config.position {
        DockPosition::Bottom => (0.0, hide_progress * (win_h * 0.98)),
        DockPosition::Left => (-hide_progress * (win_w * 0.98), 0.0),
        DockPosition::Right => (hide_progress * (win_w * 0.98), 0.0),
    };

    let (widget_x, widget_y) = match st.config.position {
        DockPosition::Bottom => {
            let wx = pill_x + icons_len + WIDGET_DIVIDER_GAP * 0.5;
            let wh = st.last_widgets_h.max(26.0);
            let wy = pill_y + (pill_h - wh) * 0.5 + hide_dy;
            (wx.round() as i32, wy.round() as i32)
        }
        DockPosition::Left | DockPosition::Right => {
            let wx = pill_x + (pill_h - st.last_widgets_w.max(26.0)) * 0.5 + hide_dx;
            let wy = pill_y + icons_len + WIDGET_DIVIDER_GAP * 0.5;
            (wx.round() as i32, wy.round() as i32)
        }
    };

    PackedDock {
        pill_x,
        pill_y,
        pill_w,
        pill_h: pill_draw_h,
        icons_len,
        effective_base: rest_base,
        slots,
        widget_x,
        widget_y,
    }
}

fn measure_widgets(bar: &WidgetsBar, _position: DockPosition) -> (f64, f64) {
    let w = bar.widget();
    let (_, nat_w, _, _) = w.measure(gtk4::Orientation::Horizontal, -1);
    let (_, nat_h, _, _) = w.measure(gtk4::Orientation::Vertical, -1);
    let mw = if nat_w > 0 { f64::from(nat_w) } else { 0.0 };
    let mh = if nat_h > 0 { f64::from(nat_h) } else { 0.0 };
    (mw, mh)
}

fn sync_anchor_box_position(st: &mut SharedState, packed: &PackedDock, anchor_box: &gtk4::Box) {
    let pos = (packed.widget_x.max(0), packed.widget_y.max(0));
    if st.last_anchor_pos != pos {
        anchor_box.set_margin_start(pos.0);
        anchor_box.set_margin_top(pos.1);
        st.last_anchor_pos = pos;
    }
}

fn sync_window_geometry(
    win: &gtk4::ApplicationWindow,
    xid: WindowId,
    st: &mut SharedState,
    bar: &WidgetsBar,
    da: &gtk4::DrawingArea,
    anchor_box: &gtk4::Box,
) {
    let Some(monitor) = st.last_monitor.clone() else {
        return;
    };
    let scale = win.scale_factor().max(1);
    st.scale_factor = scale;
    let scale_f = f64::from(scale);

    let rest_layout = compute_target_layout(st, None);
    let mag_extra = if st.config.magnification.enabled && !st.slots.is_empty() {
        (st.config.geometry.icon_size * (st.config.magnification.max_scale - 1.0)).max(0.0) * 2.2
    } else {
        0.0
    };
    let (widget_w, widget_h) = measure_widgets(bar, st.config.position);
    st.last_widgets_w = widget_w;
    st.last_widgets_h = widget_h;
    let widget_reserve = if widget_w > 0.0 {
        match st.config.position {
            DockPosition::Bottom => widget_w + WIDGET_DIVIDER_GAP + 10.0,
            DockPosition::Left | DockPosition::Right => widget_h + WIDGET_DIVIDER_GAP + 10.0,
        }
    } else {
        0.0
    };

    let mon_logical_main = match st.config.position {
        DockPosition::Bottom => f64::from(monitor.geometry.width) / scale_f,
        DockPosition::Left | DockPosition::Right => f64::from(monitor.geometry.height) / scale_f,
    };
    let main_len = (rest_layout.total_length + mag_extra + widget_reserve + ICON_AREA_PADDING_X)
        .max(180.0)
        .min((mon_logical_main - 16.0).max(240.0));

    let icon_count = st.slots.iter().filter(|s| !s.is_separator).count() as f64;
    let sep_count = st.slots.iter().filter(|s| s.is_separator).count() as f64;
    let (rest_base, _, _) = solve_icon_fit(
        icon_count,
        sep_count,
        st.slots.len(),
        icon_count,
        st.config.geometry.icon_size,
        st.config.geometry.icon_spacing,
        st.config.geometry.padding_main,
        (main_len - widget_reserve).max(160.0),
    );
    let pad_c = if rest_base < st.config.geometry.icon_size {
        st.config.geometry.padding_cross.min(8.0)
    } else {
        st.config.geometry.padding_cross
    };
    let pill_h = (rest_base + pad_c * 2.0).max(widget_h + 12.0);
    st.last_pill_height_logical = pill_h;
    let cross_size = pill_h + EXTRA_LIFT_HEADROOM;

    let logical_main = main_len.ceil() as i32;
    let logical_cross = cross_size.ceil() as i32;
    let (win_logical_w, win_logical_h) = match st.config.position {
        DockPosition::Bottom => (logical_main, logical_cross),
        DockPosition::Left | DockPosition::Right => (logical_cross, logical_main),
    };

    da.set_content_width(win_logical_w);
    da.set_content_height(win_logical_h);
    win.set_default_size(win_logical_w, win_logical_h);
    win.set_size_request(win_logical_w, win_logical_h);

    let packed = pack_sprung_slots(
        st,
        f64::from(win_logical_w),
        f64::from(win_logical_h),
        widget_w,
    );
    sync_anchor_box_position(st, &packed, anchor_box);

    let phys_main = f64::from(logical_main * scale);
    let phys_cross = f64::from(logical_cross * scale);
    let phys_margin = st.config.geometry.margin_edge.saturating_mul(scale);

    let rect = dock_bounds(
        &monitor,
        st.config.position,
        phys_margin,
        phys_main,
        phys_cross,
    );
    st.last_dock_rect = rect;

    let _ = st.shell.move_resize_window(xid, rect);

    // Reserve strut ONLY in AlwaysVisible mode; AutoHide/IntelliHide never shrink window work-area.
    let thickness = if st.config.hide_mode == HideMode::AlwaysVisible
        && st.config.geometry.reserve_strut
        && !st.dock_hidden
    {
        let pill_phys = (pill_h.round() as i32).saturating_mul(scale);
        u32::try_from(pill_phys.saturating_add(phys_margin.max(0))).unwrap_or(0)
    } else {
        0
    };
    let _ = st
        .shell
        .set_dock_strut(xid, &monitor, st.config.position, thickness);

    update_input_shape(
        st,
        xid,
        bar,
        f64::from(win_logical_w),
        f64::from(win_logical_h),
    );
}

fn update_input_shape(st: &SharedState, xid: WindowId, bar: &WidgetsBar, win_w: f64, win_h: f64) {
    if st.dock_hidden && st.last_hide_spring.value > 0.9 {
        // Empty input shape makes the hidden dock 100% click-through; edge reveal uses root pointer polling.
        let _ = st.shell.set_input_rects(xid, &[]);
        return;
    }

    let (widget_w, _) = measure_widgets(bar, st.config.position);
    let packed = pack_sprung_slots(st, win_w, win_h, widget_w);
    let scale = f64::from(st.scale_factor.max(1));

    let pad_top = if st.hovered_slot_id.is_some() {
        26.0
    } else {
        8.0
    };
    let (rx, ry, rw, rh) = match st.config.position {
        DockPosition::Bottom => (
            packed.pill_x,
            (packed.pill_y - pad_top).max(0.0),
            packed.pill_w,
            (win_h - (packed.pill_y - pad_top).max(0.0)).max(1.0),
        ),
        DockPosition::Left => (
            0.0,
            packed.pill_y,
            (packed.pill_h + pad_top).min(win_w),
            packed.pill_h,
        ),
        DockPosition::Right => (
            (packed.pill_x - pad_top).max(0.0),
            packed.pill_y,
            (win_w - (packed.pill_x - pad_top).max(0.0)).max(1.0),
            packed.pill_h,
        ),
    };

    let input_rect = Rect {
        x: (rx * scale).floor() as i32,
        y: (ry * scale).floor() as i32,
        width: ((rw * scale).ceil() as u32).max(1),
        height: ((rh * scale).ceil() as u32).max(1),
    };
    let _ = st.shell.set_input_rects(xid, &[input_rect]);
}

fn step_animations(st: &mut SharedState, dt: f64, win_w: f64, win_h: f64) -> bool {
    let mut dirty = false;
    let engine = DefaultMagnificationEngine;

    // Compute pointer position relative to the current pill origin for smooth symmetric magnification.
    let pointer_pill_main = st.pointer_local.map(|(px, py)| {
        let (widget_w, _) = (st.last_widgets_w, st.last_widgets_h);
        let packed = pack_sprung_slots(st, win_w, win_h, widget_w);
        match st.config.position {
            DockPosition::Bottom => px - packed.pill_x,
            DockPosition::Left | DockPosition::Right => py - packed.pill_y,
        }
    });
    let layout = compute_target_layout(st, pointer_pill_main);
    let (stiffness, damping) = effective_spring_params(&st.config.magnification);

    for slot in &layout.slots {
        let state = st.springs.entry(slot.id.clone()).or_insert(SpringState {
            value: 1.0,
            velocity: 0.0,
        });
        let mut next = engine.step_spring(*state, slot.scale, dt, stiffness, damping);
        if (next.value - slot.scale).abs() < 0.002 && next.velocity.abs() < 0.01 {
            next = SpringState {
                value: slot.scale,
                velocity: 0.0,
            };
        }
        if (next.value - state.value).abs() > 0.0008 || next.velocity.abs() > 0.003 {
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
    let mut next_hide = engine.step_spring(
        st.last_hide_spring,
        hide_target,
        dt,
        HIDE_STIFFNESS,
        HIDE_DAMPING,
    );
    if (next_hide.value - hide_target).abs() < 0.004 && next_hide.velocity.abs() < 0.02 {
        next_hide = SpringState {
            value: hide_target,
            velocity: 0.0,
        };
    }
    if (next_hide.value - st.last_hide_spring.value).abs() > 0.001
        || next_hide.velocity.abs() > 0.003
    {
        dirty = true;
    }
    st.last_hide_spring = next_hide;

    dirty
}

fn draw_dock(cr: &cairo::Context, width: i32, height: i32, st: &mut SharedState, bar: &WidgetsBar) {
    let w = f64::from(width.max(1));
    let h = f64::from(height.max(1));
    let scale = st.scale_factor.max(1);
    let scale_f = f64::from(scale);

    let (widget_w, widget_h) = measure_widgets(bar, st.config.position);
    st.last_widgets_w = widget_w;
    st.last_widgets_h = widget_h;
    let packed = pack_sprung_slots(st, w, h, widget_w);

    if st.last_hide_spring.value >= 0.98 {
        return;
    }

    // Slide entire dock (pill + icons) together with WidgetsBar.
    let hide_offset_x = match st.config.position {
        DockPosition::Bottom => 0.0,
        DockPosition::Left => -st.last_hide_spring.value * (w * 0.98),
        DockPosition::Right => st.last_hide_spring.value * (w * 0.98),
    };
    let hide_offset_y = match st.config.position {
        DockPosition::Bottom => st.last_hide_spring.value * (h * 0.98),
        DockPosition::Left | DockPosition::Right => 0.0,
    };
    cr.save().ok();
    cr.translate(hide_offset_x, hide_offset_y);

    let pill_x = packed.pill_x;
    let pill_y = packed.pill_y;
    let pill_w = packed.pill_w;
    let pill_draw_h = packed.pill_h;
    let radius = st
        .config
        .geometry
        .corner_radius
        .min(pill_draw_h * 0.5)
        .min(pill_w * 0.5);

    // Draw Glass (blurred wallpaper + specular sheen), Semi-Matte (satin translucent), or Matte (solid opaque) pill.
    cr.save().ok();
    rounded_rect_path(cr, pill_x, pill_y, pill_w, pill_draw_h, radius);
    cr.clip();

    let theme = st.theme_runtime.theme();
    let is_dark = theme.is_dark;
    let (r, g, b, _) = parse_hex_rgba(&theme.palette.dock_bg).unwrap_or((0.08, 0.1, 0.13, 1.0));
    let opacity = st.config.appearance.opacity.clamp(0.0, 1.0);

    match st.config.appearance.glass_mode {
        GlassMode::Glass => {
            if let Some(mon) = &st.last_monitor {
                let pill_phys_rect = Rect {
                    x: st.last_dock_rect.x + (pill_x * scale_f).round() as i32,
                    y: st.last_dock_rect.y + (pill_y * scale_f).round() as i32,
                    width: ((pill_w * scale_f).round() as u32).max(1),
                    height: ((pill_draw_h * scale_f).round() as u32).max(1),
                };
                if let Some(pb) = st.wallpaper_cache.pixbuf_for(
                    mon.geometry,
                    pill_phys_rect,
                    st.config.appearance.blur_radius.max(16),
                ) {
                    cr.save().ok();
                    cr.translate(pill_x, pill_y);
                    cr.scale(1.0 / scale_f, 1.0 / scale_f);
                    cr.set_source_pixbuf(&pb, 0.0, 0.0);
                    let _ = cr.paint();
                    cr.restore().ok();
                }
            }
            let tint_alpha = (opacity * 0.34).clamp(0.14, 0.44);
            cr.set_source_rgba(r, g, b, tint_alpha);
            let _ = cr.paint();

            let sheen = cairo::LinearGradient::new(pill_x, pill_y, pill_x, pill_y + pill_draw_h);
            sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, if is_dark { 0.26 } else { 0.52 });
            sheen.add_color_stop_rgba(0.32, 1.0, 1.0, 1.0, 0.05);
            sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.01);
            let _ = cr.set_source(&sheen);
            let _ = cr.paint();
        }
        GlassMode::SemiMatte => {
            let alpha = opacity.clamp(0.58, 0.86);
            cr.set_source_rgba(r, g, b, alpha);
            let _ = cr.paint();

            let satin = cairo::LinearGradient::new(pill_x, pill_y, pill_x, pill_y + pill_draw_h);
            satin.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, if is_dark { 0.11 } else { 0.26 });
            satin.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, 0.0);
            let _ = cr.set_source(&satin);
            let _ = cr.paint();
        }
        GlassMode::Matte => {
            cr.set_source_rgba(r, g, b, 1.0);
            let _ = cr.paint();
        }
    }
    cr.restore().ok();

    // Outer border. Clip first: cairo_clip clears the current path.
    let (br, bg, bb, ba) =
        parse_hex_rgba(&theme.palette.dock_border).unwrap_or((1.0, 1.0, 1.0, 0.18));
    let clipped_join = clip_hover_join_border(cr, st, pill_y, w, h);
    rounded_rect_path(
        cr,
        pill_x + 0.5,
        pill_y + 0.5,
        (pill_w - 1.0).max(1.0),
        (pill_draw_h - 1.0).max(1.0),
        radius,
    );
    cr.set_source_rgba(br, bg, bb, ba);
    cr.set_line_width(theme.tokens.border_width_px.max(1.0));
    let _ = cr.stroke();
    if clipped_join {
        cr.restore().ok();
    }

    // Inner specular glass rim for Glass and subtle top hairline for SemiMatte.
    match st.config.appearance.glass_mode {
        GlassMode::Glass => {
            let clipped_join = clip_hover_join_border(cr, st, pill_y, w, h);
            rounded_rect_path(
                cr,
                pill_x + 1.5,
                pill_y + 1.5,
                (pill_w - 3.0).max(1.0),
                (pill_draw_h - 3.0).max(1.0),
                (radius - 1.0).max(1.0),
            );
            cr.set_source_rgba(1.0, 1.0, 1.0, if is_dark { 0.26 } else { 0.72 });
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            if clipped_join {
                cr.restore().ok();
            }
        }
        GlassMode::SemiMatte => {
            let clipped_join = clip_hover_join_border(cr, st, pill_y, w, h);
            rounded_rect_path(
                cr,
                pill_x + 1.5,
                pill_y + 1.5,
                (pill_w - 3.0).max(1.0),
                (pill_draw_h - 3.0).max(1.0),
                (radius - 1.0).max(1.0),
            );
            cr.set_source_rgba(1.0, 1.0, 1.0, if is_dark { 0.10 } else { 0.35 });
            cr.set_line_width(0.8);
            let _ = cr.stroke();
            if clipped_join {
                cr.restore().ok();
            }
        }
        GlassMode::Matte => {}
    }

    // Subtle theme-aware divider before widget chips when widgets are present.
    let (div_r, div_g, div_b, div_a) = if is_dark {
        (1.0, 1.0, 1.0, 0.18)
    } else {
        (0.10, 0.14, 0.22, 0.22)
    };
    if widget_w > 0.0 && st.config.position == DockPosition::Bottom {
        let div_x = pill_x + packed.icons_len;
        cr.set_source_rgba(div_r, div_g, div_b, div_a);
        cr.rectangle(div_x, pill_y + 12.0, 1.0, (pill_draw_h - 24.0).max(8.0));
        let _ = cr.fill();
    }

    let icon_pack = st.config.appearance.icon_pack.clone();
    let sys_theme = st.system_icon_theme.clone();
    let dur_ms = st.config.animations.duration_ms;

    let mut hovered_tooltip: Option<(String, f64, f64)> = None;

    for (idx, slot_model) in st.slots.iter().enumerate() {
        let Some(pslot) = packed.slots.get(idx) else {
            continue;
        };

        if slot_model.is_separator {
            let (sx, sy, sw, sh) = match st.config.position {
                DockPosition::Bottom => (
                    pslot.center_main - 0.5,
                    pill_y + 14.0,
                    1.0,
                    (pill_draw_h - 28.0).max(8.0),
                ),
                DockPosition::Left | DockPosition::Right => (
                    pill_x + 14.0,
                    pslot.center_main - 0.5,
                    (pill_w - 28.0).max(8.0),
                    1.0,
                ),
            };
            cr.set_source_rgba(div_r, div_g, div_b, (div_a + 0.04).min(1.0));
            cr.rectangle(sx, sy, sw, sh);
            let _ = cr.fill();
            continue;
        }

        let icon_px = pslot.width;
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

        let (ix, iy) = match st.config.position {
            DockPosition::Bottom => {
                let rest_y = pill_y + (pill_draw_h - packed.effective_base) * 0.5;
                let grow_up = (icon_px - packed.effective_base).max(0.0);
                let mut icon_y = rest_y - grow_up - pslot.lift - bounce;
                // The joined panel sits on the dock top. Keep magnified icons
                // inside the pill so they stay visible under that join.
                if hover_panel_is_open() {
                    icon_y = icon_y.max(pill_y);
                }
                (pslot.center_main - icon_px * 0.5, icon_y)
            }
            DockPosition::Left => {
                let rest_x = pill_x + (pill_w - packed.effective_base) * 0.5;
                let grow_out = (icon_px - packed.effective_base).max(0.0);
                (
                    rest_x + grow_out + pslot.lift + bounce,
                    pslot.center_main - icon_px * 0.5,
                )
            }
            DockPosition::Right => {
                let rest_x = pill_x + (pill_w - packed.effective_base) * 0.5;
                let grow_out = (icon_px - packed.effective_base).max(0.0);
                (
                    rest_x - grow_out - pslot.lift - bounce,
                    pslot.center_main - icon_px * 0.5,
                )
            }
        };

        if st.hovered_slot_id.as_deref() == Some(slot_model.id.as_str()) {
            hovered_tooltip = Some((slot_model.label.clone(), ix + icon_px * 0.5, iy));
        }

        // Load icon at base * max_scale Retina resolution or current logical size; scale smoothly if needed.
        let logical_i32 = icon_px.round() as i32;
        if let Some(pb) = st.icon_cache.get_or_load(
            &slot_model.icon_candidates,
            logical_i32,
            scale,
            icon_pack.as_deref(),
            sys_theme.as_deref(),
            &st.icon_resolver,
        ) {
            cr.save().ok();
            cr.translate(ix, iy);
            cr.scale(1.0 / scale_f, 1.0 / scale_f);
            cr.set_source_pixbuf(&pb, 0.0, 0.0);
            let _ = cr.paint();
            cr.restore().ok();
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
            let dot_r = if slot_model.is_active { 2.8 } else { 2.1 };
            let (dx, dy) = match st.config.position {
                DockPosition::Bottom => (pslot.center_main, pill_y + pill_draw_h - 3.5),
                DockPosition::Left => (pill_x + 3.5, pslot.center_main),
                DockPosition::Right => (pill_x + pill_w - 3.5, pslot.center_main),
            };
            cr.new_path();
            cr.set_source_rgba(ir, ig, ib, ia);
            cr.arc(dx, dy, dot_r, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    }

    // Crisp hover tooltip pill above hovered icon (Bottom dock).
    if !st.dock_hidden
        && st.config.position == DockPosition::Bottom
        && let Some((label, cx, icon_top_y)) = hovered_tooltip
        && !label.is_empty()
        && !hover_panel_is_open()
    {
        draw_hover_tooltip(cr, &label, cx, icon_top_y - 8.0, w);
    }

    cr.restore().ok();
}

fn clip_hover_join_border(
    cr: &cairo::Context,
    st: &SharedState,
    pill_y: f64,
    width: f64,
    height: f64,
) -> bool {
    if st.config.position != DockPosition::Bottom {
        return false;
    }
    let Some((left, right)) = crate::hover_panel::hover_join_span() else {
        return false;
    };
    let scale = f64::from(st.scale_factor.max(1));
    let local_left = f64::from(left - st.last_dock_rect.x) / scale;
    let local_right = f64::from(right - st.last_dock_rect.x) / scale;
    if local_right <= local_left {
        return false;
    }
    cr.save().ok();
    cr.rectangle(0.0, 0.0, width, height);
    cr.rectangle(
        local_left + 1.0,
        pill_y - 4.0,
        (local_right - local_left - 2.0).max(1.0),
        10.0,
    );
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.clip();
    true
}

fn draw_hover_tooltip(cr: &cairo::Context, label: &str, cx: f64, bottom_y: f64, max_w: f64) {
    cr.save().ok();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(12.0);
    let Ok(ext) = cr.text_extents(label) else {
        let _ = cr.restore();
        return;
    };
    let pad_x = 10.0;
    let tip_w = (ext.width() + pad_x * 2.0).min(max_w - 8.0);
    let tip_h = 22.0;
    let tip_x = (cx - tip_w * 0.5).clamp(4.0, (max_w - tip_w - 4.0).max(4.0));
    let tip_y = (bottom_y - tip_h).max(2.0);

    rounded_rect_path(cr, tip_x, tip_y, tip_w, tip_h, 8.0);
    cr.set_source_rgba(0.08, 0.10, 0.14, 0.90);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    cr.set_source_rgba(0.96, 0.98, 1.0, 1.0);
    cr.move_to(tip_x + pad_x - ext.x_bearing(), tip_y + 15.0);
    let _ = cr.show_text(label);
    let _ = cr.restore();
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

fn slot_pointing_rect(st: &SharedState, da: &gtk4::DrawingArea, x: f64, y: f64) -> gdk::Rectangle {
    let win_w = f64::from(da.width().max(1));
    let win_h = f64::from(da.height().max(1));
    let packed = pack_sprung_slots(st, win_w, win_h, st.last_widgets_w);
    let coord = match st.config.position {
        DockPosition::Bottom => x,
        DockPosition::Left | DockPosition::Right => y,
    };
    for pslot in &packed.slots {
        let half = pslot.width * 0.5 + st.config.geometry.icon_spacing * 0.5;
        if (coord - pslot.center_main).abs() <= half {
            return match st.config.position {
                DockPosition::Bottom => gdk::Rectangle::new(
                    (pslot.center_main - half).round() as i32,
                    packed.pill_y.round() as i32,
                    (half * 2.0).round() as i32,
                    packed.pill_h.round() as i32,
                ),
                DockPosition::Left | DockPosition::Right => gdk::Rectangle::new(
                    packed.pill_x.round() as i32,
                    (pslot.center_main - half).round() as i32,
                    packed.pill_h.round() as i32,
                    (half * 2.0).round() as i32,
                ),
            };
        }
    }
    gdk::Rectangle::new(x.round() as i32, y.round() as i32, 4, 4)
}

fn hit_test_slot(
    st: &SharedState,
    win_w: f64,
    win_h: f64,
    x: f64,
    y: f64,
) -> Option<DockSlotModel> {
    let packed = pack_sprung_slots(st, win_w, win_h, st.last_widgets_w);
    let coord = match st.config.position {
        DockPosition::Bottom => x,
        DockPosition::Left | DockPosition::Right => y,
    };
    for (idx, pslot) in packed.slots.iter().enumerate() {
        let half = pslot.width * 0.5 + st.config.geometry.icon_spacing * 0.5;
        if (coord - pslot.center_main).abs() <= half {
            return st.slots.get(idx).cloned();
        }
    }
    None
}

fn handle_left_click(st_rc: &Rc<RefCell<SharedState>>, da: &gtk4::DrawingArea, x: f64, y: f64) {
    let mut st = st_rc.borrow_mut();
    let win_w = f64::from(da.width().max(1));
    let win_h = f64::from(da.height().max(1));
    let Some(slot) = hit_test_slot(&st, win_w, win_h, x, y) else {
        return;
    };
    if slot.is_separator {
        return;
    }
    let pointing = Some(slot_pointing_rect(&st, da, x, y));
    let pop_pos = flyout_position(st.config.position);

    match &slot.kind {
        DockItemKind::Pinned(PinnedItem::Trash) => {
            drop(st);
            show_trash_popover(da, pointing, pop_pos);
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
            show_folder_stack(da, pointing, pop_pos, &label, &path, view_mode);
            return;
        }
        DockItemKind::Pinned(PinnedItem::AppGroup {
            label, desktop_ids, ..
        }) => {
            let label = label.clone();
            let ids = desktop_ids.clone();
            show_app_group(da, pointing, pop_pos, &label, &ids, &st.desktop_repo);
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
            if slot.windows.len() > 1 {
                let shell = Rc::clone(&st.shell);
                let wins = slot.windows.clone();
                let label = slot.label.clone();
                drop(st);
                show_window_previews(da, pointing, pop_pos, &label, &wins, &shell);
                return;
            }
            if let Some(win) = slot.windows.first() {
                if win.is_active && !win.state.minimized {
                    let _ = st.shell.minimize_window(win.id);
                } else {
                    let _ = st.shell.focus_window(win.id);
                }
            } else if let Some(app) = st.desktop_repo.find_by_id(desktop_id).cloned() {
                st.bounce_times.insert(slot.id.clone(), Instant::now());
                let _ = launch_desktop_app(&app);
            }
        }
        DockItemKind::RunningApp { .. } => {
            if slot.windows.len() > 1 {
                let shell = Rc::clone(&st.shell);
                let wins = slot.windows.clone();
                let label = slot.label.clone();
                drop(st);
                show_window_previews(da, pointing, pop_pos, &label, &wins, &shell);
                return;
            }
            if let Some(first) = slot.windows.first() {
                if first.is_active && !first.state.minimized {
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
    ab: &gtk4::Box,
    x: f64,
    y: f64,
) {
    let st = st_rc.borrow();
    let pop_pos = flyout_position(st.config.position);
    let pointing = Some(slot_pointing_rect(&st, da, x, y));
    let win_w = f64::from(da.width().max(1));
    let win_h = f64::from(da.height().max(1));

    if let Some(slot) = hit_test_slot(&st, win_w, win_h, x, y)
        && !slot.is_separator
    {
        match &slot.kind {
            DockItemKind::Pinned(PinnedItem::Trash) => {
                drop(st);
                show_trash_popover(da, pointing, pop_pos);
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
                show_folder_stack(da, pointing, pop_pos, &label, &path, view_mode);
                return;
            }
            DockItemKind::Pinned(
                PinnedItem::Launcher | PinnedItem::ShowDesktop | PinnedItem::Expo,
            ) => {
                drop(st);
                show_bg_context_menu(app, dock_win, da, st_rc, wb_rc, ab, x, y);
                return;
            }
            _ => {
                let desktop_id = match &slot.kind {
                    DockItemKind::Pinned(PinnedItem::App { desktop_id }) => {
                        Some(desktop_id.as_str())
                    }
                    DockItemKind::RunningApp { desktop_id } => desktop_id.as_deref(),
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
                let ab_pin = ab.clone();

                let st_ml = Rc::clone(st_rc);
                let da_ml = da.clone();

                let st_mr = Rc::clone(st_rc);
                let da_mr = da.clone();

                let app_open_s = app.clone();
                let dw_open_s = dock_win.clone();
                let da_open_s = da.clone();
                let st_open_s = Rc::clone(st_rc);
                let wb_open_s = Rc::clone(wb_rc);
                let ab_open_s = ab.clone();

                show_app_jump_list(
                    da,
                    pointing,
                    pop_pos,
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
                                sync_window_geometry(
                                    &win_pin,
                                    xid,
                                    &mut s,
                                    &wb_pin.borrow(),
                                    &da_pin,
                                    &ab_pin,
                                );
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
                        on_open_settings: Some(Rc::new(move || {
                            open_settings_dialog(
                                &app_open_s,
                                &dw_open_s,
                                &da_open_s,
                                &st_open_s,
                                &wb_open_s,
                                &ab_open_s,
                            );
                        })),
                    },
                );
                return;
            }
        }
    }
    drop(st);

    show_bg_context_menu(app, dock_win, da, st_rc, wb_rc, ab, x, y);
}

fn show_bg_context_menu(
    app: &gtk4::Application,
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
    ab: &gtk4::Box,
    x: f64,
    y: f64,
) {
    let (pop_pos, glass_mode, theme_id, hide_mode) = {
        let st = st_rc.borrow();
        (
            flyout_position(st.config.position),
            st.config.appearance.glass_mode,
            st.config.appearance.theme_id.clone(),
            st.config.hide_mode,
        )
    };
    let bg_rect = Some(gdk::Rectangle::new(
        x.round() as i32,
        y.round() as i32,
        4,
        4,
    ));

    let st_gm = Rc::clone(st_rc);
    let dw_gm = dock_win.clone();
    let da_gm = da.clone();
    let wb_gm = Rc::clone(wb_rc);
    let ab_gm = ab.clone();

    let st_th = Rc::clone(st_rc);
    let dw_th = dock_win.clone();
    let da_th = da.clone();
    let wb_th = Rc::clone(wb_rc);
    let ab_th = ab.clone();

    let st_hm = Rc::clone(st_rc);
    let dw_hm = dock_win.clone();
    let da_hm = da.clone();
    let wb_hm = Rc::clone(wb_rc);
    let ab_hm = ab.clone();

    let st_setup = Rc::clone(st_rc);
    let app_setup = app.clone();
    let dock_win_w = dock_win.clone();
    let da_w = da.clone();
    let wb_w = Rc::clone(wb_rc);
    let ab_w = ab.clone();

    let st_settings = Rc::clone(st_rc);
    let app_settings = app.clone();
    let dock_win_s = dock_win.clone();
    let da_s = da.clone();
    let wb_s = Rc::clone(wb_rc);
    let ab_s = ab.clone();

    let st_refresh = Rc::clone(st_rc);
    let da_refresh = da.clone();

    let app_quit = app.clone();

    show_dock_context_menu(
        da,
        bg_rect,
        pop_pos,
        &DockMenuContext {
            glass_mode,
            theme_id,
            hide_mode,
            on_set_glass_mode: Rc::new(move |mode| {
                let mut updated = st_gm.borrow().config.clone();
                updated.appearance.glass_mode = mode;
                let _ = save_config(&default_config_path(), &updated);
                apply_updated_config(&updated, &st_gm, &dw_gm, &da_gm, &wb_gm, &ab_gm);
            }),
            on_set_theme: Rc::new(move |tid| {
                let mut updated = st_th.borrow().config.clone();
                updated.appearance.theme_id = tid;
                let _ = save_config(&default_config_path(), &updated);
                apply_updated_config(&updated, &st_th, &dw_th, &da_th, &wb_th, &ab_th);
            }),
            on_set_hide_mode: Rc::new(move |hm| {
                let mut updated = st_hm.borrow().config.clone();
                updated.hide_mode = hm;
                let _ = save_config(&default_config_path(), &updated);
                apply_updated_config(&updated, &st_hm, &dw_hm, &da_hm, &wb_hm, &ab_hm);
            }),
            on_setup: Rc::new(move || {
                open_setup_wizard(&app_setup, &dock_win_w, &da_w, &st_setup, &wb_w, &ab_w);
            }),
            on_settings: Rc::new(move || {
                open_settings_dialog(
                    &app_settings,
                    &dock_win_s,
                    &da_s,
                    &st_settings,
                    &wb_s,
                    &ab_s,
                );
            }),
            on_refresh_apps: Rc::new(move || {
                let mut s = st_refresh.borrow_mut();
                let _ = s.desktop_repo.refresh();
                s.icon_cache.clear();
                rebuild_slots(&mut s);
                da_refresh.queue_draw();
            }),
            on_quit: Rc::new(move || {
                app_quit.quit();
            }),
        },
    );
}

fn apply_updated_config(
    updated: &IskeleConfig,
    st_rc: &Rc<RefCell<SharedState>>,
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
    ab: &gtk4::Box,
) {
    let mut s = st_rc.borrow_mut();
    let prev_city = s.config.weather_city.trim().to_owned();
    let next_city = updated.weather_city.trim().to_owned();
    s.config = updated.clone();
    s.theme_runtime.apply(&updated.appearance);
    let theme_colors = s.theme_runtime.cairo_colors();
    s.icon_cache.clear();
    s.wallpaper_cache.invalidate();
    s.leave_grace_started = None;
    let worker = Rc::clone(&s.worker);
    if prev_city != next_city && !next_city.is_empty() {
        worker.dispatch(WidgetId::Weather, WidgetAction::SetWeatherCity(next_city));
    }
    {
        let mut bar = wb_rc.borrow_mut();
        bar.set_theme_colors(theme_colors);
        bar.set_flyout_position(flyout_position(updated.position));
        bar.set_orientation(match updated.position {
            DockPosition::Bottom => gtk4::Orientation::Horizontal,
            DockPosition::Left | DockPosition::Right => gtk4::Orientation::Vertical,
        });
        bar.set_placements(&updated.dock_widgets, &worker);
    }
    rebuild_slots(&mut s);
    crate::hover_panel::sync_hover_panel_enabled(s.config.animations.hover_panel);
    let shell = Rc::clone(&s.shell);
    if let Some(mon) = s.last_monitor.clone()
        && let Some(strip) = s.top_strip.as_mut()
    {
        strip.apply_config(&updated.top_strip, &worker, &shell, &mon);
    }
    if let Some(xid) = window_xid(dock_win) {
        sync_window_geometry(dock_win, xid, &mut s, &wb_rc.borrow(), da, ab);
    }
    da.queue_draw();
    if let Some(slot_id) = crate::hover_panel::open_hover_slot()
        && let Some(anchor) = hover_anchor_for_slot(&s, da, &slot_id)
    {
        crate::hover_panel::refresh_open_hover_panel(anchor);
    }
}

fn open_setup_wizard(
    app: &gtk4::Application,
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
    ab: &gtk4::Box,
) {
    let mut st = st_rc.borrow_mut();
    if let Some(existing) = &st.setup_win {
        existing.present();
        return;
    }

    let cfg = st.config.clone();
    let st_cb = Rc::clone(st_rc);
    let dock_win_cb = dock_win.clone();
    let da_cb = da.clone();
    let wb_cb = Rc::clone(wb_rc);
    let ab_cb = ab.clone();

    let wizard_win = crate::onboarding::build_onboarding_window(
        app,
        cfg,
        Box::new(move |final_cfg: IskeleConfig| {
            let _ = save_config(&default_config_path(), &final_cfg);
            apply_updated_config(&final_cfg, &st_cb, &dock_win_cb, &da_cb, &wb_cb, &ab_cb);
        }),
    );

    let st_close = Rc::clone(st_rc);
    wizard_win.connect_close_request(move |_| {
        st_close.borrow_mut().setup_win = None;
        glib::Propagation::Proceed
    });
    wizard_win.present();
    st.setup_win = Some(wizard_win);
}

fn open_settings_dialog(
    app: &gtk4::Application,
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
    ab: &gtk4::Box,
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
    let ab_cb = ab.clone();

    let settings_win = build_settings_window_with(
        app,
        cfg,
        Some(Box::new(move |updated: &IskeleConfig| {
            apply_updated_config(updated, &st_cb, &dock_win_cb, &da_cb, &wb_cb, &ab_cb);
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
    if let Some(pos) = st.config.pinned_items.iter().position(|item| {
        matches!(item, PinnedItem::App { desktop_id: id } if desktop_ids_match(id, desktop_id))
    }) {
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
            view_mode: FolderStackViewMode::default(),
        });
        return true;
    }
    if path.extension().and_then(|e| e.to_str()) == Some("desktop")
        && let Some(id) = path.file_name().and_then(|s| s.to_str())
    {
        let already = st.config.pinned_items.iter().any(|item| {
            matches!(item, PinnedItem::App { desktop_id } if desktop_ids_match(desktop_id, id))
        });
        if !already {
            st.config.pinned_items.push(PinnedItem::App {
                desktop_id: id.to_owned(),
            });
            return true;
        }
    }
    false
}

fn poll_visibility(
    dock_win: &gtk4::ApplicationWindow,
    da: &gtk4::DrawingArea,
    st_rc: &Rc<RefCell<SharedState>>,
    wb_rc: &Rc<RefCell<WidgetsBar>>,
    ab: &gtk4::Box,
) {
    let mut st = st_rc.borrow_mut();

    // Poll X11 EWMH / XRandR / window move+resize events.
    let mut changed_windows = false;
    let mut new_windows: Option<Vec<WindowInfo>> = None;
    let mut new_ws_windows: Option<Vec<WindowInfo>> = None;
    let mut new_monitors: Option<Vec<MonitorInfo>> = None;
    if let Some(tracker) = st.tracker.as_mut() {
        match tracker.poll_events() {
            Ok(events) if !events.is_empty() => {
                changed_windows = true;
                if let Ok(wins) = tracker.windows() {
                    new_windows = Some(wins);
                }
                new_ws_windows = Some(tracker.current_workspace_windows());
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
    if let Some(ws) = new_ws_windows {
        st.workspace_windows = ws;
    }
    if let Some(mons) = new_monitors {
        st.monitors = mons;
        st.wallpaper_cache.invalidate();
    }
    let popover_open = crate::flyouts::has_open_popover() || hover_panel_is_open();
    if changed_windows {
        rebuild_slots(&mut st);
        if !popover_open && let Some(xid) = window_xid(dock_win) {
            sync_window_geometry(dock_win, xid, &mut st, &wb_rc.borrow(), da, ab);
        }
        da.queue_draw();
    }

    // Check AutoHide / IntelliHide / Fullscreen hide state (physical root coords).
    let pointer_root = st.shell.query_pointer_root().ok();
    let scale = st.scale_factor.max(1);
    let edge_px = 8 * scale;
    let near_pad = 12 * scale;
    let hovered_dock = st.pointer_local.is_some();

    let at_edge = pointer_root.is_some_and(|(px, py)| {
        st.last_monitor
            .as_ref()
            .is_some_and(|m| match st.config.position {
                DockPosition::Bottom => {
                    py >= m.geometry.bottom() - edge_px
                        && px >= m.geometry.x
                        && px < m.geometry.right()
                }
                DockPosition::Left => {
                    px <= m.geometry.x + edge_px && py >= m.geometry.y && py < m.geometry.bottom()
                }
                DockPosition::Right => {
                    px >= m.geometry.right() - edge_px
                        && py >= m.geometry.y
                        && py < m.geometry.bottom()
                }
            })
    });

    let near_pill = !st.dock_hidden
        && pointer_root.is_some_and(|(px, py)| {
            let expanded = Rect {
                x: st.last_dock_rect.x - near_pad,
                y: st.last_dock_rect.y - near_pad,
                width: st
                    .last_dock_rect
                    .width
                    .saturating_add(u32::try_from(near_pad * 2).unwrap_or(0)),
                height: st
                    .last_dock_rect
                    .height
                    .saturating_add(u32::try_from(near_pad * 2).unwrap_or(0)),
            };
            expanded.contains_point(px, py)
        });

    let raw_hide = if popover_open || hovered_dock || at_edge || near_pill {
        st.leave_grace_started = None;
        false
    } else if st.config.hide_for_fullscreen
        && st.last_monitor.as_ref().is_some_and(|m| {
            st.workspace_windows.iter().any(|w| {
                w.state.fullscreen && !w.state.minimized && w.geometry.intersects(m.geometry)
            })
        })
    {
        true
    } else {
        match st.config.hide_mode {
            HideMode::AlwaysVisible => false,
            HideMode::AutoHide => true,
            HideMode::IntelliHide => st.last_monitor.as_ref().is_some_and(|m| {
                let mut pill_phys = st.last_dock_rect;
                let pill_h_phys = (st.last_pill_height_logical.round() as i32) * scale;
                if st.config.position == DockPosition::Bottom {
                    let headroom_phys = i32::try_from(pill_phys.height).unwrap_or(0) - pill_h_phys;
                    pill_phys.y += headroom_phys.max(0);
                    pill_phys.height =
                        u32::try_from(pill_h_phys.max(1)).unwrap_or(pill_phys.height);
                }
                intellihide_should_hide(pill_phys, m, &st.workspace_windows)
            }),
        }
    };

    let next_hidden = if raw_hide {
        if st.dock_hidden {
            true
        } else {
            let started = *st.leave_grace_started.get_or_insert_with(Instant::now);
            started.elapsed() >= Duration::from_millis(LEAVE_GRACE_MS)
        }
    } else {
        st.leave_grace_started = None;
        false
    };

    if next_hidden != st.dock_hidden {
        st.dock_hidden = next_hidden;
        if let Some(xid) = window_xid(dock_win) {
            let win_w = f64::from(da.width().max(1));
            let win_h = f64::from(da.height().max(1));
            update_input_shape(&st, xid, &wb_rc.borrow(), win_w, win_h);
            st.last_shape_hidden = Some(next_hidden && st.last_hide_spring.value > 0.9);
            if !next_hidden {
                let _ = st.shell.raise_dock_window(xid);
            }
        }
        da.queue_draw();
    }
}

fn hover_fill_for_slot(st: &SharedState, slot: &DockSlotModel) -> Option<HoverFill> {
    if slot.is_separator || matches!(slot.kind, DockItemKind::Pinned(PinnedItem::ShowDesktop)) {
        return None;
    }
    let desktop_id = match &slot.kind {
        DockItemKind::Pinned(PinnedItem::App { desktop_id }) => Some(desktop_id.clone()),
        DockItemKind::RunningApp { desktop_id } => desktop_id.clone(),
        DockItemKind::Pinned(_) => None,
    };
    let app = desktop_id
        .as_deref()
        .and_then(|id| st.desktop_repo.find_by_id(id))
        .cloned();
    let recent = app
        .as_ref()
        .map_or_else(Vec::new, |entry| st.desktop_repo.recent_files_for(entry, 8));
    let media = st
        .worker
        .snapshot_map()
        .get(&WidgetId::Media)
        .and_then(|snap| {
            if let WidgetSnapshot::Media(media) = snap {
                Some(media.clone())
            } else {
                None
            }
        });
    let (pinned_kind, folder_path, group_ids) = match &slot.kind {
        DockItemKind::Pinned(PinnedItem::FolderStack { path, label, .. }) => (
            OwnedPinnedKind::FolderStack {
                label: label.clone(),
            },
            Some(path.clone()),
            Vec::new(),
        ),
        DockItemKind::Pinned(PinnedItem::AppGroup { desktop_ids, .. }) => {
            (OwnedPinnedKind::AppGroup, None, desktop_ids.clone())
        }
        DockItemKind::Pinned(PinnedItem::Trash) => (OwnedPinnedKind::Trash, None, Vec::new()),
        DockItemKind::Pinned(PinnedItem::ShowDesktop) => {
            (OwnedPinnedKind::ShowDesktop, None, Vec::new())
        }
        DockItemKind::Pinned(PinnedItem::Launcher) => (OwnedPinnedKind::Launcher, None, Vec::new()),
        DockItemKind::Pinned(PinnedItem::Expo) => (OwnedPinnedKind::Expo, None, Vec::new()),
        DockItemKind::Pinned(PinnedItem::Separator) => {
            (OwnedPinnedKind::Separator, None, Vec::new())
        }
        DockItemKind::Pinned(PinnedItem::App { .. }) => (OwnedPinnedKind::App, None, Vec::new()),
        DockItemKind::RunningApp { .. } => (OwnedPinnedKind::RunningApp, None, Vec::new()),
    };
    Some(HoverFill {
        slot_id: slot.id.clone(),
        label: slot.label.clone(),
        icon_name: slot
            .icon_candidates
            .first()
            .cloned()
            .unwrap_or_else(|| "application-x-executable".to_owned()),
        desktop_id,
        app,
        windows: slot.windows.clone(),
        recent,
        all_recent: st.desktop_repo.recent_files(24),
        folder_path,
        group_ids,
        pinned_kind,
        media,
    })
}

fn hover_anchor_for_slot(
    st: &SharedState,
    da: &gtk4::DrawingArea,
    slot_id: &str,
) -> Option<HoverAnchor> {
    let monitor = st.last_monitor.as_ref()?.geometry;
    let win_w = f64::from(da.width().max(1));
    let win_h = f64::from(da.height().max(1));
    let packed = pack_sprung_slots(st, win_w, win_h, st.last_widgets_w);
    let idx = st.slots.iter().position(|slot| slot.id == slot_id)?;
    let pslot = packed.slots.get(idx)?;
    let scale = f64::from(st.scale_factor.max(1));
    let icon_center_x = st.last_dock_rect.x + (pslot.center_main * scale).round() as i32;
    let icon_center_y = match st.config.position {
        DockPosition::Bottom => {
            st.last_dock_rect.y + ((packed.pill_y + packed.pill_h * 0.5) * scale).round() as i32
        }
        DockPosition::Left | DockPosition::Right => {
            st.last_dock_rect.y + (pslot.center_main * scale).round() as i32
        }
    };
    let pill_top_y = st.last_dock_rect.y + (packed.pill_y * scale).round() as i32;
    let pill_left_x = st.last_dock_rect.x + (packed.pill_x * scale).round() as i32;
    let pill_right_x =
        st.last_dock_rect.x + ((packed.pill_x + packed.pill_w) * scale).round() as i32;
    let theme = st.theme_runtime.theme();
    let (fr, fg, fb, _) = parse_hex_rgba(&theme.palette.dock_bg).unwrap_or((0.08, 0.10, 0.14, 1.0));
    let (rr, rg, rb, ra) =
        parse_hex_rgba(&theme.palette.dock_border).unwrap_or((1.0, 1.0, 1.0, 0.22));
    let glass = crate::hover_panel::HoverGlass {
        mode: st.config.appearance.glass_mode,
        opacity: st.config.appearance.opacity.clamp(0.0, 1.0),
        blur_radius: st.config.appearance.blur_radius,
        dock_bg: (fr, fg, fb),
        border: (rr, rg, rb, ra),
        border_width: theme.tokens.border_width_px.max(1.0),
        is_dark: theme.is_dark,
        scale: st.scale_factor.max(1),
    };
    Some(HoverAnchor {
        dock_rect: st.last_dock_rect,
        pill_top_y,
        pill_left_x,
        pill_right_x,
        icon_center_x: match st.config.position {
            DockPosition::Bottom => icon_center_x,
            DockPosition::Left | DockPosition::Right => {
                st.last_dock_rect.x + ((packed.pill_x + packed.pill_h * 0.5) * scale).round() as i32
            }
        },
        icon_center_y,
        monitor,
        position: st.config.position,
        glass,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_legacy_and_standard_spring_damping() {
        let legacy = MagnificationConfig {
            spring_stiffness: 320.0,
            spring_damping: 26.0,
            ..MagnificationConfig::default()
        };
        let (k1, z1) = effective_spring_params(&legacy);
        assert_eq!(k1, 320.0);
        assert!((0.85..=1.15).contains(&z1));

        let modern = MagnificationConfig::default();
        let (k2, z2) = effective_spring_params(&modern);
        assert_eq!(k2, 480.0);
        assert_eq!(z2, 1.0);
    }
}
