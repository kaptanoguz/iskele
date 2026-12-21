//! Interactive GTK 4.14 popover flyouts for previews, Jump Lists, stacks, trash, and widgets.

use crate::launcher::{launch_desktop_action, launch_desktop_app, open_path_xdg, open_uri_xdg};
use crate::widget_worker::WidgetWorker;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use iskele_core::{
    DesktopApp, DesktopRepository, DockShell, FolderStackViewMode, GlassMode, HideMode,
    MediaPlaybackStatus, RecentFile, ScreenshotMode, ThemeProvider, TrashService, WidgetAction,
    WidgetId, WidgetSnapshot, WindowId, WindowInfo,
};
use iskele_desktop::{FreedesktopTrash, StackOptions, StackSort, list_folder};
use iskele_theme::DefaultThemeProvider;
use iskele_x11::X11Shell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

fn styled_popover(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
) -> (gtk4::Popover, gtk4::Box) {
    let pop = gtk4::Popover::builder().has_arrow(false).build();
    pop.add_css_class("iskele-popover");
    pop.set_parent(anchor);
    pop.set_position(position);
    if let Some(rect) = pointing_to {
        pop.set_pointing_to(Some(&rect));
    }

    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();
    card.add_css_class("iskele-flyout");

    let inner = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    card.append(&inner);
    pop.set_child(Some(&card));

    pop.connect_closed(|p| {
        p.unparent();
    });

    (pop, inner)
}

/// Shows live `XComposite` window thumbnails for a running dock item.
pub fn show_window_previews(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    title: &str,
    windows: &[WindowInfo],
    shell: &Rc<X11Shell>,
) {
    if windows.is_empty() {
        return;
    }
    let (pop, inner) = styled_popover(anchor, pointing_to, position);

    let header = gtk4::Label::builder().label(title).xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    inner.append(&header);

    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();

    for win in windows.iter().take(6) {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .width_request(180)
            .build();
        card.add_css_class("iskele-preview-card");

        let top_bar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .build();
        let win_label = gtk4::Label::builder()
            .label(if win.title.is_empty() {
                win.wm_class.as_str()
            } else {
                win.title.as_str()
            })
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .hexpand(true)
            .xalign(0.0)
            .max_width_chars(20)
            .build();
        win_label.add_css_class("iskele-flyout-muted");
        top_bar.append(&win_label);

        let close_btn = gtk4::Button::with_label("×");
        close_btn.add_css_class("flat");
        let shell_close = Rc::clone(shell);
        let wid = win.id;
        let pop_close = pop.clone();
        close_btn.connect_clicked(move |_| {
            let _ = shell_close.close_window(wid);
            pop_close.popdown();
        });
        top_bar.append(&close_btn);
        card.append(&top_bar);

        let thumb_btn = gtk4::Button::new();
        thumb_btn.add_css_class("flat");
        if let Ok(preview) = shell.capture_preview(win.id, 172, 108)
            && preview.width > 0
            && preview.height > 0
        {
            let bytes = glib::Bytes::from_owned(preview.rgba);
            let stride = (preview.width as usize) * 4;
            let tex = gdk::MemoryTexture::new(
                i32::try_from(preview.width).unwrap_or(172),
                i32::try_from(preview.height).unwrap_or(108),
                gdk::MemoryFormat::R8g8b8a8,
                &bytes,
                stride,
            );
            let pic = gtk4::Picture::for_paintable(&tex);
            pic.set_size_request(172, 108);
            pic.set_can_shrink(true);
            thumb_btn.set_child(Some(&pic));
        } else {
            let placeholder = gtk4::Label::builder()
                .label(if win.state.minimized {
                    "Minimized"
                } else {
                    "Focus Window"
                })
                .width_request(172)
                .height_request(72)
                .build();
            placeholder.add_css_class("iskele-flyout-muted");
            thumb_btn.set_child(Some(&placeholder));
        }

        let shell_focus = Rc::clone(shell);
        let pop_focus = pop.clone();
        thumb_btn.connect_clicked(move |_| {
            let _ = shell_focus.focus_window(wid);
            pop_focus.popdown();
        });
        card.append(&thumb_btn);
        row.append(&card);
    }

    inner.append(&row);
    pop.popup();
}

/// Callbacks triggered from an application's right-click Jump List menu.
pub struct AppMenuCallbacks {
    pub on_toggle_pin: Box<dyn Fn(&str)>,
    pub on_move_left: Box<dyn Fn(&str)>,
    pub on_move_right: Box<dyn Fn(&str)>,
    pub on_open_settings: Option<Rc<dyn Fn()>>,
}

/// Shows an app's Jump List (`[Desktop Action]`, recent files, windows, and pin/reorder controls).
pub fn show_app_jump_list(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    slot_id: &str,
    app: Option<&DesktopApp>,
    windows: &[WindowInfo],
    recent: &[RecentFile],
    is_pinned: bool,
    shell: &Rc<X11Shell>,
    callbacks: AppMenuCallbacks,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);

    let title = app.map_or_else(
        || {
            windows
                .first()
                .map_or_else(|| slot_id.to_owned(), |w| w.wm_class.clone())
        },
        |a| a.name.clone(),
    );
    let header = gtk4::Label::builder().label(&title).xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    inner.append(&header);

    if let Some(app_entry) = app {
        let launch_btn = gtk4::Button::with_label("Open New Instance");
        launch_btn.add_css_class("flat");
        let app_clone = app_entry.clone();
        let pop_c = pop.clone();
        launch_btn.connect_clicked(move |_| {
            let _ = launch_desktop_app(&app_clone);
            pop_c.popdown();
        });
        inner.append(&launch_btn);

        for action in &app_entry.actions {
            let btn = gtk4::Button::with_label(&action.name);
            btn.add_css_class("flat");
            let act = action.clone();
            let pop_c = pop.clone();
            btn.connect_clicked(move |_| {
                let _ = launch_desktop_action(&act);
                pop_c.popdown();
            });
            inner.append(&btn);
        }
    }

    if !recent.is_empty() {
        inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let rec_lbl = gtk4::Label::builder()
            .label("Recent Files")
            .xalign(0.0)
            .build();
        rec_lbl.add_css_class("iskele-flyout-muted");
        inner.append(&rec_lbl);

        for file in recent.iter().take(5) {
            let btn = gtk4::Button::with_label(&file.display_name);
            btn.add_css_class("flat");
            let path = file.path.clone();
            let pop_c = pop.clone();
            btn.connect_clicked(move |_| {
                let _ = open_path_xdg(&path);
                pop_c.popdown();
            });
            inner.append(&btn);
        }
    }

    if !windows.is_empty() {
        inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        for win in windows.iter().take(4) {
            let btn = gtk4::Button::with_label(&format!("Focus: {}", win.title));
            btn.add_css_class("flat");
            let wid = win.id;
            let sh = Rc::clone(shell);
            let pop_c = pop.clone();
            btn.connect_clicked(move |_| {
                let _ = sh.focus_window(wid);
                pop_c.popdown();
            });
            inner.append(&btn);
        }

        let close_all = gtk4::Button::with_label(if windows.len() > 1 {
            "Close All Windows"
        } else {
            "Close Window"
        });
        close_all.add_css_class("flat");
        let wids: Vec<WindowId> = windows.iter().map(|w| w.id).collect();
        let sh = Rc::clone(shell);
        let pop_c = pop.clone();
        close_all.connect_clicked(move |_| {
            for wid in &wids {
                let _ = sh.close_window(*wid);
            }
            pop_c.popdown();
        });
        inner.append(&close_all);
    }

    if app.is_some() {
        inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let pin_btn = gtk4::Button::with_label(if is_pinned {
            "Unpin from Dock"
        } else {
            "Pin to Dock"
        });
        pin_btn.add_css_class("flat");
        let id = slot_id.to_owned();
        let pop_c = pop.clone();
        pin_btn.connect_clicked(move |_| {
            (callbacks.on_toggle_pin)(&id);
            pop_c.popdown();
        });
        inner.append(&pin_btn);

        if is_pinned {
            let move_row = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(6)
                .build();
            let left_btn = gtk4::Button::with_label("← Move");
            left_btn.add_css_class("flat");
            let id_l = slot_id.to_owned();
            let pop_l = pop.clone();
            left_btn.connect_clicked(move |_| {
                (callbacks.on_move_left)(&id_l);
                pop_l.popdown();
            });

            let right_btn = gtk4::Button::with_label("Move →");
            right_btn.add_css_class("flat");
            let id_r = slot_id.to_owned();
            let pop_r = pop.clone();
            right_btn.connect_clicked(move |_| {
                (callbacks.on_move_right)(&id_r);
                pop_r.popdown();
            });

            move_row.append(&left_btn);
            move_row.append(&right_btn);
            inner.append(&move_row);
        }
    }

    if let Some(on_settings) = callbacks.on_open_settings {
        inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let settings_btn = iconic_menu_row("preferences-system-symbolic", "Dock Settings…");
        let pop_s = pop.clone();
        settings_btn.connect_clicked(move |_| {
            pop_s.popdown();
            on_settings();
        });
        inner.append(&settings_btn);
    }

    pop.popup();
}

/// Shows a Folder Stack popover listing directory entries.
pub fn show_folder_stack(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    label: &str,
    path: &Path,
    view_mode: FolderStackViewMode,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    let header = gtk4::Label::builder().label(label).xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    inner.append(&header);

    let entries =
        list_folder(path, StackOptions::new(false, true, StackSort::Modified)).unwrap_or_default();

    let list_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .width_request(match view_mode {
            FolderStackViewMode::Grid => 280,
            FolderStackViewMode::Fan | FolderStackViewMode::List => 240,
        })
        .build();

    for entry in entries.into_iter().take(12) {
        let prefix = if entry.is_dir { "📁" } else { "📄" };
        let btn = gtk4::Button::with_label(&format!("{prefix} {}", entry.name));
        btn.add_css_class("flat");
        let target = entry.path;
        let pop_c = pop.clone();
        btn.connect_clicked(move |_| {
            let _ = open_path_xdg(&target);
            pop_c.popdown();
        });
        list_box.append(&btn);
    }

    let scroll = gtk4::ScrolledWindow::builder()
        .max_content_height(320)
        .propagate_natural_height(true)
        .child(&list_box)
        .build();
    inner.append(&scroll);

    let open_dir = gtk4::Button::with_label("Open Folder in Files");
    open_dir.add_css_class("flat");
    let dir_path = path.to_path_buf();
    let pop_c = pop.clone();
    open_dir.connect_clicked(move |_| {
        let _ = open_path_xdg(&dir_path);
        pop_c.popdown();
    });
    inner.append(&open_dir);
    pop.popup();
}

/// Shows an App Group popover containing grouped `.desktop` launchers.
pub fn show_app_group(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    label: &str,
    desktop_ids: &[String],
    repo: &impl DesktopRepository,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    let header = gtk4::Label::builder().label(label).xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    inner.append(&header);

    for id in desktop_ids {
        if let Some(app) = repo.find_by_id(id) {
            let btn = gtk4::Button::with_label(&app.name);
            btn.add_css_class("flat");
            let app_clone = app.clone();
            let pop_c = pop.clone();
            btn.connect_clicked(move |_| {
                let _ = launch_desktop_app(&app_clone);
                pop_c.popdown();
            });
            inner.append(&btn);
        }
    }
    pop.popup();
}

/// Shows the Trash popover with item count, size, Open Trash, and Empty Trash.
pub fn show_trash_popover(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    let trash = FreedesktopTrash::default();
    let state = trash.state().unwrap_or_default();

    let header = gtk4::Label::builder().label("Trash").xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    inner.append(&header);

    let info = gtk4::Label::builder()
        .label(if state.is_empty {
            "Trash is empty".to_owned()
        } else {
            format!(
                "{} item(s) — {:.1} MB",
                state.item_count,
                state.total_bytes as f64 / (1024.0 * 1024.0)
            )
        })
        .xalign(0.0)
        .build();
    info.add_css_class("iskele-flyout-muted");
    inner.append(&info);

    let open_btn = gtk4::Button::with_label("Open Trash");
    open_btn.add_css_class("flat");
    let pop_o = pop.clone();
    open_btn.connect_clicked(move |_| {
        let _ = open_uri_xdg("trash:///");
        pop_o.popdown();
    });
    inner.append(&open_btn);

    if !state.is_empty {
        let empty_btn = gtk4::Button::with_label("Empty Trash");
        empty_btn.add_css_class("destructive-action");
        let pop_e = pop.clone();
        empty_btn.connect_clicked(move |_| {
            let _ = FreedesktopTrash::default().empty_trash();
            pop_e.popdown();
        });
        inner.append(&empty_btn);
    }

    pop.popup();
}

/// Shows a widget's interactive flyout popover.
pub fn show_widget_flyout<S: std::hash::BuildHasher>(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    widget_id: WidgetId,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
) {
    show_widget_flyout_with_actions(
        anchor,
        pointing_to,
        position,
        widget_id,
        snapshots,
        worker,
        None,
        None,
    );
}

/// Shows a widget's interactive flyout popover with optional Settings / Setup shortcuts.
pub fn show_widget_flyout_with_actions<S: std::hash::BuildHasher>(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    widget_id: WidgetId,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
    on_open_settings: Option<Rc<dyn Fn()>>,
    on_open_setup: Option<Rc<dyn Fn()>>,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    inner.set_width_request(270);

    match widget_id {
        WidgetId::Clock
        | WidgetId::DayProgress
        | WidgetId::Stopwatch
        | WidgetId::Countdown
        | WidgetId::Focus => {
            build_time_flyout(&inner, snapshots, worker);
        }
        WidgetId::Media => build_media_flyout(&inner, snapshots.get(&WidgetId::Media), worker),
        WidgetId::Audio => build_audio_flyout(&inner, snapshots.get(&WidgetId::Audio), worker),
        WidgetId::QuickSettings | WidgetId::Battery | WidgetId::BluetoothBattery => {
            build_quick_settings_flyout(
                &inner,
                snapshots,
                worker,
                &pop,
                on_open_settings,
                on_open_setup,
            );
        }
        WidgetId::SystemStats | WidgetId::NetSpeed | WidgetId::Storage => {
            build_telemetry_flyout(&inner, snapshots);
        }
        WidgetId::Weather => {
            build_weather_flyout(&inner, snapshots.get(&WidgetId::Weather), worker);
        }
        WidgetId::Screenshot => {
            build_screenshot_flyout(&inner, snapshots.get(&WidgetId::Screenshot), worker, &pop);
        }
        WidgetId::KeyboardLayout => {
            if let Some(WidgetSnapshot::KeyboardLayout(kb)) =
                snapshots.get(&WidgetId::KeyboardLayout)
            {
                add_title(&inner, "Keyboard Layout");
                add_muted(
                    &inner,
                    &format!("Current: {} ({})", kb.current_name, kb.current_short),
                );
                let next_btn = gtk4::Button::with_label("Switch Next Layout");
                let w = Rc::clone(worker);
                next_btn.connect_clicked(move |_| {
                    w.dispatch(WidgetId::KeyboardLayout, WidgetAction::NextKeyboardLayout);
                });
                inner.append(&next_btn);
            }
        }
        WidgetId::Tray => build_tray_flyout(&inner, snapshots.get(&WidgetId::Tray), worker, &pop),
    }

    pop.popup();
}

/// Current state and live callbacks for the rich dock background context menu.
pub struct DockMenuContext {
    pub glass_mode: GlassMode,
    pub theme_id: String,
    pub hide_mode: HideMode,
    pub on_set_glass_mode: Rc<dyn Fn(GlassMode)>,
    pub on_set_theme: Rc<dyn Fn(String)>,
    pub on_set_hide_mode: Rc<dyn Fn(HideMode)>,
    pub on_setup: Rc<dyn Fn()>,
    pub on_settings: Rc<dyn Fn()>,
    pub on_refresh_apps: Rc<dyn Fn()>,
    pub on_quit: Rc<dyn Fn()>,
}

/// Shows the rich CoolDock-style dock context menu with 1-click surface/theme/hide controls.
pub fn show_dock_context_menu(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    ctx: &DockMenuContext,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    inner.set_width_request(276);

    let header_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let title = gtk4::Label::builder()
        .label("İskele Dock")
        .xalign(0.0)
        .hexpand(true)
        .build();
    title.add_css_class("iskele-flyout-title");
    header_row.append(&title);

    let quick_settings_btn = gtk4::Button::with_label("Settings");
    quick_settings_btn.add_css_class("iskele-menu-seg");
    let pop_hs = pop.clone();
    let on_hs = Rc::clone(&ctx.on_settings);
    quick_settings_btn.connect_clicked(move |_| {
        pop_hs.popdown();
        on_hs();
    });
    header_row.append(&quick_settings_btn);
    inner.append(&header_row);

    // 1-click Surface Style row
    add_muted(&inner, "Surface Style");
    let surface_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .homogeneous(true)
        .build();
    for (mode, label) in [
        (GlassMode::Glass, "Glass"),
        (GlassMode::SemiMatte, "Semi-Matte"),
        (GlassMode::Matte, "Matte"),
    ] {
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class("iskele-menu-seg");
        if ctx.glass_mode == mode {
            btn.add_css_class("iskele-menu-seg-active");
        }
        let pop_m = pop.clone();
        let cb = Rc::clone(&ctx.on_set_glass_mode);
        btn.connect_clicked(move |_| {
            cb(mode);
            pop_m.popdown();
        });
        surface_row.append(&btn);
    }
    inner.append(&surface_row);

    // 1-click Theme swatch row
    add_muted(&inner, "Color Theme");
    let theme_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk4::Align::Start)
        .build();
    for theme in DefaultThemeProvider.builtin_themes() {
        let btn = gtk4::Button::new();
        btn.add_css_class("iskele-swatch-btn");
        if ctx.theme_id == theme.id {
            btn.add_css_class("iskele-swatch-btn-active");
        }
        btn.set_tooltip_text(Some(&theme.name));
        let bg_hex = theme.palette.dock_bg.clone();
        let accent_hex = theme.palette.accent.clone();
        let dot = gtk4::DrawingArea::builder()
            .content_width(18)
            .content_height(18)
            .build();
        dot.set_draw_func(move |_da, cr, w, h| {
            let cx = f64::from(w) * 0.5;
            let cy = f64::from(h) * 0.5;
            let (r, g, b) = parse_hex_rgb(&bg_hex).unwrap_or((0.1, 0.12, 0.16));
            cr.new_path();
            cr.set_source_rgb(r, g, b);
            cr.arc(cx, cy, 8.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            let (ar, ag, ab) = parse_hex_rgb(&accent_hex).unwrap_or((0.3, 0.64, 1.0));
            cr.new_path();
            cr.set_source_rgb(ar, ag, ab);
            cr.arc(cx + 2.5, cy + 2.5, 3.5, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        });
        btn.set_child(Some(&dot));
        let tid = theme.id.clone();
        let pop_t = pop.clone();
        let cb = Rc::clone(&ctx.on_set_theme);
        btn.connect_clicked(move |_| {
            cb(tid.clone());
            pop_t.popdown();
        });
        theme_row.append(&btn);
    }
    inner.append(&theme_row);

    // 1-click Visibility row
    add_muted(&inner, "Visibility");
    let hide_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .homogeneous(true)
        .build();
    for (mode, label) in [
        (HideMode::IntelliHide, "IntelliHide"),
        (HideMode::AutoHide, "Auto Hide"),
        (HideMode::AlwaysVisible, "Always"),
    ] {
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class("iskele-menu-seg");
        if ctx.hide_mode == mode {
            btn.add_css_class("iskele-menu-seg-active");
        }
        let pop_h = pop.clone();
        let cb = Rc::clone(&ctx.on_set_hide_mode);
        btn.connect_clicked(move |_| {
            cb(mode);
            pop_h.popdown();
        });
        hide_row.append(&btn);
    }
    inner.append(&hide_row);

    inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    let settings_btn = iconic_menu_row("preferences-system-symbolic", "All Dock Settings…");
    let pop_s = pop.clone();
    let on_settings = Rc::clone(&ctx.on_settings);
    settings_btn.connect_clicked(move |_| {
        pop_s.popdown();
        on_settings();
    });
    inner.append(&settings_btn);

    let setup_btn = iconic_menu_row("starred-symbolic", "Setup Wizard…");
    let pop_w = pop.clone();
    let on_setup = Rc::clone(&ctx.on_setup);
    setup_btn.connect_clicked(move |_| {
        pop_w.popdown();
        on_setup();
    });
    inner.append(&setup_btn);

    let refresh_btn = iconic_menu_row("view-refresh-symbolic", "Refresh Applications");
    let pop_r = pop.clone();
    let on_refresh = Rc::clone(&ctx.on_refresh_apps);
    refresh_btn.connect_clicked(move |_| {
        pop_r.popdown();
        on_refresh();
    });
    inner.append(&refresh_btn);

    let restore_btn = iconic_menu_row("view-restore-symbolic", "Restore Cinnamon Panel");
    let pop_p = pop.clone();
    restore_btn.connect_clicked(move |_| {
        let _ = iskele_x11::restore_cinnamon_panel();
        pop_p.popdown();
    });
    inner.append(&restore_btn);

    inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    let quit_btn = iconic_menu_row("application-exit-symbolic", "Quit İskele");
    quit_btn.add_css_class("destructive-action");
    let pop_q = pop.clone();
    let on_quit = Rc::clone(&ctx.on_quit);
    quit_btn.connect_clicked(move |_| {
        pop_q.popdown();
        on_quit();
    });
    inner.append(&quit_btn);

    pop.popup();
}

fn iconic_menu_row(icon_name: &str, label: &str) -> gtk4::Button {
    let btn = gtk4::Button::new();
    btn.add_css_class("flat");
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let img = gtk4::Image::from_icon_name(icon_name);
    let lbl = gtk4::Label::builder().label(label).xalign(0.0).build();
    row.append(&img);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}

fn parse_hex_rgb(hex: &str) -> Option<(f64, f64, f64)> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() < 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    ))
}

fn add_title(box_: &gtk4::Box, text: &str) {
    let lbl = gtk4::Label::builder().label(text).xalign(0.0).build();
    lbl.add_css_class("iskele-flyout-title");
    box_.append(&lbl);
}

fn add_muted(box_: &gtk4::Box, text: &str) {
    let lbl = gtk4::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .build();
    lbl.add_css_class("iskele-flyout-muted");
    box_.append(&lbl);
}

fn build_time_flyout<S: std::hash::BuildHasher>(
    inner: &gtk4::Box,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
) {
    if let Some(WidgetSnapshot::Clock(c)) = snapshots.get(&WidgetId::Clock) {
        add_title(inner, &format!("{} — {}", c.formatted_time, c.weekday));
        add_muted(inner, &c.formatted_date);
    } else {
        add_title(inner, "Clock & Timers");
    }

    let cal = gtk4::Calendar::new();
    inner.append(&cal);

    if let Some(WidgetSnapshot::DayProgress(dp)) = snapshots.get(&WidgetId::DayProgress) {
        let pct = (dp.day_progress_ratio * 100.0).round();
        add_muted(
            inner,
            &format!(
                "Day: {pct:.0}% ({} min left) · Year: {:.0}%",
                dp.remaining_day_minutes,
                dp.year_progress_ratio * 100.0
            ),
        );
        let bar = gtk4::ProgressBar::new();
        bar.set_fraction(f64::from(dp.day_progress_ratio.clamp(0.0, 1.0)));
        inner.append(&bar);
    }

    if let Some(WidgetSnapshot::Stopwatch(sw)) = snapshots.get(&WidgetId::Stopwatch) {
        let secs = sw.elapsed_ms / 1000;
        let tenths = (sw.elapsed_ms % 1000) / 100;
        add_muted(
            inner,
            &format!("Stopwatch: {:02}:{:02}.{tenths}", secs / 60, secs % 60),
        );
        let row = gtk4::Box::builder().spacing(6).build();
        let b1 = gtk4::Button::with_label(if sw.running { "Pause" } else { "Start" });
        let w1 = Rc::clone(worker);
        b1.connect_clicked(move |_| {
            w1.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchStartPause);
        });
        let b2 = gtk4::Button::with_label("Lap");
        let w2 = Rc::clone(worker);
        b2.connect_clicked(move |_| w2.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchLap));
        let b3 = gtk4::Button::with_label("Reset");
        let w3 = Rc::clone(worker);
        b3.connect_clicked(move |_| w3.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchReset));
        row.append(&b1);
        row.append(&b2);
        row.append(&b3);
        inner.append(&row);
    }

    if let Some(WidgetSnapshot::Countdown(cd)) = snapshots.get(&WidgetId::Countdown) {
        add_muted(
            inner,
            &format!(
                "Countdown: {:02}:{:02}",
                cd.remaining_secs / 60,
                cd.remaining_secs % 60
            ),
        );
        let row = gtk4::Box::builder().spacing(6).build();
        for (label, secs) in [("5m", 300_u64), ("15m", 900), ("25m", 1500)] {
            let b = gtk4::Button::with_label(label);
            let w = Rc::clone(worker);
            b.connect_clicked(move |_| {
                w.dispatch(WidgetId::Countdown, WidgetAction::CountdownStartSecs(secs));
            });
            row.append(&b);
        }
        let reset = gtk4::Button::with_label("Reset");
        let w = Rc::clone(worker);
        reset.connect_clicked(move |_| {
            w.dispatch(WidgetId::Countdown, WidgetAction::CountdownReset);
        });
        row.append(&reset);
        inner.append(&row);
    }

    if let Some(WidgetSnapshot::Focus(f)) = snapshots.get(&WidgetId::Focus) {
        add_muted(
            inner,
            &format!(
                "Focus ({:?}): {:02}:{:02} · Sessions: {}",
                f.phase,
                f.remaining_secs / 60,
                f.remaining_secs % 60,
                f.completed_sessions
            ),
        );
        let row = gtk4::Box::builder().spacing(6).build();
        let start = gtk4::Button::with_label("Start 25m Focus");
        let w1 = Rc::clone(worker);
        start.connect_clicked(move |_| {
            w1.dispatch(WidgetId::Focus, WidgetAction::FocusStartWorkSecs(1500));
        });
        let stop = gtk4::Button::with_label("Stop");
        let w2 = Rc::clone(worker);
        stop.connect_clicked(move |_| w2.dispatch(WidgetId::Focus, WidgetAction::FocusStop));
        row.append(&start);
        row.append(&stop);
        inner.append(&row);
    }
}

fn build_media_flyout(inner: &gtk4::Box, snap: Option<&WidgetSnapshot>, worker: &Rc<WidgetWorker>) {
    let Some(WidgetSnapshot::Media(m)) = snap else {
        add_title(inner, "Media");
        add_muted(inner, "No active MPRIS player");
        return;
    };
    add_title(
        inner,
        if m.title.is_empty() {
            "Media"
        } else {
            &m.title
        },
    );
    add_muted(inner, &format!("{} — {}", m.artist, m.player_name));

    if let Some(art) = &m.art_path
        && art.exists()
    {
        let pic = gtk4::Picture::for_file(&gtk4::gio::File::for_path(art));
        pic.set_size_request(240, 140);
        inner.append(&pic);
    }

    let controls = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .halign(gtk4::Align::Center)
        .spacing(12)
        .build();
    let prev = gtk4::Button::with_label("⏮");
    let w1 = Rc::clone(worker);
    prev.connect_clicked(move |_| w1.dispatch(WidgetId::Media, WidgetAction::MediaPrevious));

    let play_lbl = match m.status {
        MediaPlaybackStatus::Playing => "⏸",
        MediaPlaybackStatus::Paused | MediaPlaybackStatus::Stopped => "▶",
    };
    let play = gtk4::Button::with_label(play_lbl);
    let w2 = Rc::clone(worker);
    play.connect_clicked(move |_| w2.dispatch(WidgetId::Media, WidgetAction::MediaPlayPause));

    let next = gtk4::Button::with_label("⏭");
    let w3 = Rc::clone(worker);
    next.connect_clicked(move |_| w3.dispatch(WidgetId::Media, WidgetAction::MediaNext));

    controls.append(&prev);
    controls.append(&play);
    controls.append(&next);
    inner.append(&controls);
}

fn build_audio_flyout(inner: &gtk4::Box, snap: Option<&WidgetSnapshot>, worker: &Rc<WidgetWorker>) {
    add_title(inner, "Audio Output");
    let Some(WidgetSnapshot::Audio(a)) = snap else {
        add_muted(inner, "Audio backend unavailable");
        return;
    };

    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 150.0, 2.0);
    scale.set_value(f64::from(a.volume_percent));
    scale.set_draw_value(true);
    let w_vol = Rc::clone(worker);
    scale.connect_value_changed(move |s| {
        w_vol.dispatch(
            WidgetId::Audio,
            WidgetAction::SetVolumePercent(s.value() as f32),
        );
    });
    inner.append(&scale);

    let mute_btn = gtk4::Button::with_label(if a.muted { "Unmute" } else { "Mute" });
    let w_mute = Rc::clone(worker);
    mute_btn.connect_clicked(move |_| w_mute.dispatch(WidgetId::Audio, WidgetAction::ToggleMute));
    inner.append(&mute_btn);

    for sink in &a.sinks {
        let label = if sink.is_default {
            format!("● {}", sink.description)
        } else {
            sink.description.clone()
        };
        let btn = gtk4::Button::with_label(&label);
        btn.add_css_class("flat");
        let id = sink.id.clone();
        let w = Rc::clone(worker);
        btn.connect_clicked(move |_| {
            w.dispatch(WidgetId::Audio, WidgetAction::SelectAudioSink(id.clone()));
        });
        inner.append(&btn);
    }
}

fn build_quick_settings_flyout<S: std::hash::BuildHasher>(
    inner: &gtk4::Box,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
    pop: &gtk4::Popover,
    on_open_settings: Option<Rc<dyn Fn()>>,
    on_open_setup: Option<Rc<dyn Fn()>>,
) {
    add_title(inner, "Quick Settings");
    if let Some(WidgetSnapshot::QuickSettings(qs)) = snapshots.get(&WidgetId::QuickSettings) {
        let wifi_label = match &qs.wifi_ssid {
            Some(ssid) if qs.wifi_enabled => format!("Wi-Fi: {ssid}"),
            _ if qs.wifi_enabled => "Wi-Fi: On".to_owned(),
            _ => "Wi-Fi: Off".to_owned(),
        };
        let wifi_btn = gtk4::Button::with_label(&wifi_label);
        let w1 = Rc::clone(worker);
        wifi_btn.connect_clicked(move |_| {
            w1.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleWifi);
        });
        inner.append(&wifi_btn);

        let bt_btn = gtk4::Button::with_label(if qs.bluetooth_enabled {
            "Bluetooth: On"
        } else {
            "Bluetooth: Off"
        });
        let w2 = Rc::clone(worker);
        bt_btn.connect_clicked(move |_| {
            w2.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleBluetooth);
        });
        inner.append(&bt_btn);

        let dnd_btn = gtk4::Button::with_label(if qs.dnd_enabled {
            "Do Not Disturb: On"
        } else {
            "Do Not Disturb: Off"
        });
        let w3 = Rc::clone(worker);
        dnd_btn.connect_clicked(move |_| {
            w3.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleDnd);
        });
        inner.append(&dnd_btn);

        if let Some(bright) = qs.brightness_percent {
            add_muted(inner, &format!("Brightness: {bright:.0}%"));
            let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 5.0, 100.0, 5.0);
            scale.set_value(f64::from(bright));
            let wb = Rc::clone(worker);
            scale.connect_value_changed(move |s| {
                wb.dispatch(
                    WidgetId::QuickSettings,
                    WidgetAction::SetBrightnessPercent(s.value() as f32),
                );
            });
            inner.append(&scale);
        }
    }

    if let Some(WidgetSnapshot::Battery(bat)) = snapshots.get(&WidgetId::Battery)
        && bat.present
    {
        add_muted(
            inner,
            &format!("Battery: {:.0}% ({:?})", bat.percentage, bat.status),
        );
    }

    if let Some(WidgetSnapshot::BluetoothBattery(bt)) = snapshots.get(&WidgetId::BluetoothBattery) {
        for dev in bt.devices.iter().filter(|d| d.connected) {
            let pct = dev
                .percentage
                .map_or_else(|| "—".to_owned(), |p| format!("{p}%"));
            add_muted(inner, &format!("BT {} : {pct}", dev.name));
        }
    }

    if on_open_settings.is_some() || on_open_setup.is_some() {
        inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let foot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .homogeneous(true)
            .build();
        if let Some(on_s) = on_open_settings {
            let btn = iconic_menu_row("preferences-system-symbolic", "Dock Settings…");
            let p = pop.clone();
            btn.connect_clicked(move |_| {
                p.popdown();
                on_s();
            });
            foot.append(&btn);
        }
        if let Some(on_w) = on_open_setup {
            let btn = iconic_menu_row("starred-symbolic", "Setup…");
            let p = pop.clone();
            btn.connect_clicked(move |_| {
                p.popdown();
                on_w();
            });
            foot.append(&btn);
        }
        inner.append(&foot);
    }
}

fn build_telemetry_flyout<S: std::hash::BuildHasher>(
    inner: &gtk4::Box,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
) {
    add_title(inner, "System & Telemetry");
    if let Some(WidgetSnapshot::SystemStats(s)) = snapshots.get(&WidgetId::SystemStats) {
        let mem_gib = s.memory_used_bytes as f64 / 1_073_741_824.0;
        let tot_gib = s.memory_total_bytes as f64 / 1_073_741_824.0;
        add_muted(
            inner,
            &format!(
                "CPU: {:.1}% · RAM: {mem_gib:.1} / {tot_gib:.1} GiB{}",
                s.cpu_percent,
                s.cpu_temp_c
                    .map_or_else(String::new, |t| format!(" · {t:.0}°C"))
            ),
        );
    }
    if let Some(WidgetSnapshot::NetSpeed(n)) = snapshots.get(&WidgetId::NetSpeed) {
        add_muted(
            inner,
            &format!(
                "Net ({}): ↓ {:.1} KB/s · ↑ {:.1} KB/s",
                n.interface,
                n.rx_bytes_per_sec as f64 / 1024.0,
                n.tx_bytes_per_sec as f64 / 1024.0
            ),
        );
    }
    if let Some(WidgetSnapshot::Storage(st)) = snapshots.get(&WidgetId::Storage) {
        for m in st.mounts.iter().take(4) {
            let used = m.used_bytes as f64 / 1_073_741_824.0;
            let tot = m.total_bytes as f64 / 1_073_741_824.0;
            add_muted(
                inner,
                &format!("{}: {used:.0} / {tot:.0} GiB", m.mount_point),
            );
        }
    }
}

fn build_weather_flyout(
    inner: &gtk4::Box,
    snap: Option<&WidgetSnapshot>,
    worker: &Rc<WidgetWorker>,
) {
    add_title(inner, "Weather");
    if let Some(WidgetSnapshot::Weather(w)) = snap {
        add_muted(
            inner,
            &format!(
                "{}: {:.1}°C (feels {:.1}°C) · {} · Wind {:.0} km/h",
                w.location, w.temperature_c, w.feels_like_c, w.summary, w.wind_kmh
            ),
        );
        for day in w.forecast.iter().take(4) {
            add_muted(
                inner,
                &format!(
                    "{}: {:.0}°..{:.0}°C ({})",
                    day.date, day.temp_min_c, day.temp_max_c, day.summary
                ),
            );
        }
    } else {
        add_muted(inner, "Fetching forecast…");
    }
    let refresh = gtk4::Button::with_label("Refresh");
    let w = Rc::clone(worker);
    refresh.connect_clicked(move |_| w.dispatch(WidgetId::Weather, WidgetAction::RefreshWeather));
    inner.append(&refresh);
}

fn build_screenshot_flyout(
    inner: &gtk4::Box,
    snap: Option<&WidgetSnapshot>,
    worker: &Rc<WidgetWorker>,
    pop: &gtk4::Popover,
) {
    add_title(inner, "Screenshot");
    if let Some(WidgetSnapshot::Screenshot(s)) = snap {
        add_muted(inner, &format!("Backend: {}", s.available_backend));
    }
    for (label, mode) in [
        ("Region Select", ScreenshotMode::Region),
        ("Active Window", ScreenshotMode::ActiveWindow),
        ("Fullscreen", ScreenshotMode::Fullscreen),
    ] {
        let btn = gtk4::Button::with_label(label);
        let w = Rc::clone(worker);
        let p = pop.clone();
        btn.connect_clicked(move |_| {
            w.dispatch(WidgetId::Screenshot, WidgetAction::CaptureScreenshot(mode));
            p.popdown();
        });
        inner.append(&btn);
    }
}

fn build_tray_flyout(
    inner: &gtk4::Box,
    snap: Option<&WidgetSnapshot>,
    worker: &Rc<WidgetWorker>,
    pop: &gtk4::Popover,
) {
    add_title(inner, "System Tray");
    let Some(WidgetSnapshot::Tray(t)) = snap else {
        add_muted(inner, "No StatusNotifier items");
        return;
    };
    if t.items.is_empty() {
        add_muted(inner, "No active tray icons");
        return;
    }
    for item in &t.items {
        let btn = gtk4::Button::with_label(if item.title.is_empty() {
            &item.service
        } else {
            &item.title
        });
        btn.add_css_class("flat");
        let svc = item.service.clone();
        let w = Rc::clone(worker);
        let p = pop.clone();
        btn.connect_clicked(move |_| {
            w.dispatch(
                WidgetId::Tray,
                WidgetAction::TrayActivate {
                    service: svc.clone(),
                    x: 0,
                    y: 0,
                },
            );
            p.popdown();
        });
        inner.append(&btn);
    }
}
