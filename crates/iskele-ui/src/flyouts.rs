//! Interactive GTK 4.14 popover flyouts for previews, Jump Lists, stacks, trash, and widgets.

use crate::launcher::{
    launch_desktop_action, launch_desktop_app, open_calendar_app, open_path_xdg, open_uri_xdg,
};
use crate::theme_runtime::ThemeCairoColors;
use crate::widget_worker::WidgetWorker;
use gtk4::cairo;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use iskele_core::widget::SystemStatsSnapshot;
use iskele_core::{
    BatterySnapshot, BatteryStatus, DesktopApp, DesktopRepository, DockShell, FocusPhase,
    FolderStackViewMode, GlassMode, HideMode, MediaPlaybackStatus, NetSpeedSnapshot, RecentFile,
    ScreenshotMode, StorageSnapshot, ThemeProvider, TrashService, WeatherSnapshot, WidgetAction,
    WidgetId, WidgetSnapshot, WindowId, WindowInfo,
};
use iskele_desktop::{FreedesktopTrash, StackOptions, StackSort, list_folder};
use iskele_theme::DefaultThemeProvider;
use iskele_x11::X11Shell;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    static OPEN_POPOVERS: Cell<usize> = const { Cell::new(0) };
}

/// Returns `true` while any İskele flyout or context-menu popover is currently open.
pub fn has_open_popover() -> bool {
    OPEN_POPOVERS.with(|c| c.get() > 0)
}

fn styled_popover(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
) -> (gtk4::Popover, gtk4::Box) {
    // Remove any already-hidden stale popovers attached to the same anchor widget.
    let mut child = anchor.first_child();
    while let Some(c) = child {
        let next = c.next_sibling();
        if let Some(existing) = c.downcast_ref::<gtk4::Popover>()
            && !existing.is_visible()
        {
            existing.unparent();
        }
        child = next;
    }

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

    // Track open popovers so AutoHide/IntelliHide never hides the dock while a menu is open.
    let counted = Rc::new(Cell::new(false));
    let counted_map = Rc::clone(&counted);
    pop.connect_map(move |_| {
        if !counted_map.replace(true) {
            OPEN_POPOVERS.with(|c| c.set(c.get().saturating_add(1)));
        }
    });
    let counted_unmap = Rc::clone(&counted);
    pop.connect_unmap(move |_| {
        if counted_unmap.replace(false) {
            OPEN_POPOVERS.with(|c| c.set(c.get().saturating_sub(1)));
        }
    });

    // Defer unparenting to idle so GTK finishes internal popdown/autohide callbacks first.
    let pop_weak = pop.downgrade();
    let counted_closed = Rc::clone(&counted);
    pop.connect_closed(move |_| {
        if counted_closed.replace(false) {
            OPEN_POPOVERS.with(|c| c.set(c.get().saturating_sub(1)));
        }
        let pw = pop_weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(p) = pw.upgrade()
                && p.parent().is_some()
            {
                p.unparent();
            }
        });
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
        card.add_css_class("iskele-dash-card");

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

        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("iskele-menu-row");
        close_btn.set_tooltip_text(Some("Close window"));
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
    inner.set_width_request(276);

    let title = app.map_or_else(
        || {
            windows
                .first()
                .map_or_else(|| slot_id.to_owned(), |w| w.wm_class.clone())
        },
        |a| a.name.clone(),
    );

    let status_sub = match (is_pinned, windows.len()) {
        (true, 0) => "Pinned application".to_owned(),
        (true, 1) => "Pinned · 1 window open".to_owned(),
        (true, n) => format!("Pinned · {n} windows open"),
        (false, 1) => "Running · 1 window open".to_owned(),
        (false, n) => format!("Running · {n} windows open"),
    };

    let header_card = dash_card(4);
    let header_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .build();
    let app_icon = gtk4::Image::from_icon_name(
        app.and_then(|a| a.icon.as_deref())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("application-x-executable"),
    );
    app_icon.set_pixel_size(32);
    header_row.append(&app_icon);
    let header_text = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(1)
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .build();
    let title_lbl = gtk4::Label::builder()
        .label(&title)
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    title_lbl.add_css_class("iskele-flyout-title");
    let sub_lbl = gtk4::Label::builder()
        .label(&status_sub)
        .xalign(0.0)
        .build();
    sub_lbl.add_css_class("iskele-flyout-muted");
    header_text.append(&title_lbl);
    header_text.append(&sub_lbl);
    header_row.append(&header_text);
    header_card.append(&header_row);
    inner.append(&header_card);

    if let Some(app_entry) = app {
        let launch_btn = iconic_menu_row("window-new-symbolic", "Open New Instance");
        let app_clone = app_entry.clone();
        let pop_c = pop.clone();
        launch_btn.connect_clicked(move |_| {
            let _ = launch_desktop_app(&app_clone);
            pop_c.popdown();
        });
        inner.append(&launch_btn);

        for action in &app_entry.actions {
            let icon = action
                .icon
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("media-playback-start-symbolic");
            let btn = iconic_menu_row(icon, &action.name);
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
            .label("RECENT FILES")
            .xalign(0.0)
            .build();
        rec_lbl.add_css_class("iskele-dash-heading");
        inner.append(&rec_lbl);

        for file in recent.iter().take(5) {
            let btn = iconic_menu_row("document-open-recent-symbolic", &file.display_name);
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
        let win_hdr = gtk4::Label::builder()
            .label("OPEN WINDOWS")
            .xalign(0.0)
            .build();
        win_hdr.add_css_class("iskele-dash-heading");
        inner.append(&win_hdr);

        for win in windows.iter().take(4) {
            let win_row = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(4)
                .build();
            let label = if win.title.is_empty() {
                win.wm_class.as_str()
            } else {
                win.title.as_str()
            };
            let focus_btn = iconic_menu_row("focus-windows-symbolic", label);
            focus_btn.set_hexpand(true);
            let wid = win.id;
            let sh = Rc::clone(shell);
            let pop_c = pop.clone();
            focus_btn.connect_clicked(move |_| {
                let _ = sh.focus_window(wid);
                pop_c.popdown();
            });
            let close_one = gtk4::Button::from_icon_name("window-close-symbolic");
            close_one.add_css_class("iskele-menu-row");
            close_one.set_tooltip_text(Some("Close window"));
            let sh_cl = Rc::clone(shell);
            let pop_cl = pop.clone();
            close_one.connect_clicked(move |_| {
                let _ = sh_cl.close_window(wid);
                pop_cl.popdown();
            });
            win_row.append(&focus_btn);
            win_row.append(&close_one);
            inner.append(&win_row);
        }

        if windows.len() > 1 {
            let close_all = iconic_menu_row("window-close-symbolic", "Close All Windows");
            close_all.add_css_class("destructive-action");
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
    }

    if app.is_some() {
        inner.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let pin_btn = iconic_menu_row(
            "view-pin-symbolic",
            if is_pinned {
                "Unpin from Dock"
            } else {
                "Pin to Dock"
            },
        );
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
                .homogeneous(true)
                .build();
            let left_btn = make_seg_icon_button("go-previous-symbolic", "Move Left");
            let id_l = slot_id.to_owned();
            let pop_l = pop.clone();
            left_btn.connect_clicked(move |_| {
                (callbacks.on_move_left)(&id_l);
                pop_l.popdown();
            });

            let right_btn = make_seg_icon_button("go-next-symbolic", "Move Right");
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

type RenderSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

struct FolderBrowserState {
    root_path: PathBuf,
    current_path: PathBuf,
    root_label: String,
    view_mode: FolderStackViewMode,
    sort: StackSort,
    query: String,
}

/// Shows a theme-matched mini file manager popover for Folder Stacks (e.g. Downloads).
pub fn show_folder_stack(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    label: &str,
    path: &Path,
    view_mode: FolderStackViewMode,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    inner.set_width_request(430);
    inner.set_spacing(8);

    let initial_view = match view_mode {
        FolderStackViewMode::List => FolderStackViewMode::List,
        FolderStackViewMode::Grid | FolderStackViewMode::Fan => FolderStackViewMode::Grid,
    };

    let state = Rc::new(RefCell::new(FolderBrowserState {
        root_path: path.to_path_buf(),
        current_path: path.to_path_buf(),
        root_label: label.to_owned(),
        view_mode: initial_view,
        sort: StackSort::Modified,
        query: String::new(),
    }));

    // Header toolbar
    let header_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();
    let back_btn = gtk4::Button::from_icon_name("go-previous-symbolic");
    back_btn.add_css_class("iskele-menu-seg");
    back_btn.set_tooltip_text(Some("Back to parent folder"));

    let title_lbl = gtk4::Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    title_lbl.add_css_class("iskele-flyout-title");

    let count_badge = gtk4::Label::new(Some("0"));
    count_badge.add_css_class("iskele-dash-badge");

    let sort_btn = gtk4::Button::with_label("Newest");
    sort_btn.add_css_class("iskele-menu-seg");
    sort_btn.set_tooltip_text(Some("Toggle sort order"));

    let grid_btn = gtk4::Button::from_icon_name("view-grid-symbolic");
    grid_btn.add_css_class("iskele-menu-seg");
    grid_btn.set_tooltip_text(Some("Grid view"));

    let list_btn = gtk4::Button::from_icon_name("view-list-symbolic");
    list_btn.add_css_class("iskele-menu-seg");
    list_btn.set_tooltip_text(Some("List view"));

    header_bar.append(&back_btn);
    header_bar.append(&title_lbl);
    header_bar.append(&count_badge);
    header_bar.append(&sort_btn);
    header_bar.append(&grid_btn);
    header_bar.append(&list_btn);
    inner.append(&header_bar);

    // Filter bar
    let search_entry = gtk4::Entry::builder()
        .placeholder_text("Filter files…")
        .hexpand(true)
        .build();
    inner.append(&search_entry);

    // Scrollable file list / grid inside a themed card
    let content_card = dash_card(0);
    let content_host = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .build();
    let scroll = gtk4::ScrolledWindow::builder()
        .max_content_height(360)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .child(&content_host)
        .build();
    content_card.append(&scroll);
    inner.append(&content_card);

    // Footer bar
    let footer = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let path_lbl = gtk4::Label::builder()
        .label(shorten_home_path(path))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::Start)
        .build();
    path_lbl.add_css_class("iskele-flyout-muted");
    let open_dir_btn = make_seg_icon_button("system-file-manager-symbolic", "Open in Files");
    footer.append(&path_lbl);
    footer.append(&open_dir_btn);
    inner.append(&footer);

    let rerender: RenderSlot = Rc::new(RefCell::new(None));
    let render_fn: Rc<dyn Fn()> = {
        let state = Rc::clone(&state);
        let back_btn = back_btn.clone();
        let title_lbl = title_lbl.clone();
        let count_badge = count_badge.clone();
        let sort_btn = sort_btn.clone();
        let grid_btn = grid_btn.clone();
        let list_btn = list_btn.clone();
        let search_entry = search_entry.clone();
        let content_host = content_host.clone();
        let path_lbl = path_lbl.clone();
        let pop = pop.clone();
        let rerender_slot = Rc::clone(&rerender);

        Rc::new(move || {
            let (cur_path, root_path, root_label, view_mode, sort, query) = {
                let s = state.borrow();
                (
                    s.current_path.clone(),
                    s.root_path.clone(),
                    s.root_label.clone(),
                    s.view_mode,
                    s.sort,
                    s.query.clone(),
                )
            };

            back_btn.set_sensitive(cur_path != root_path);
            let display_title = if cur_path == root_path {
                root_label
            } else {
                cur_path.file_name().map_or_else(
                    || cur_path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            };
            title_lbl.set_text(&display_title);
            path_lbl.set_text(&shorten_home_path(&cur_path));
            sort_btn.set_label(match sort {
                StackSort::Modified => "Newest",
                StackSort::Name => "Name",
            });
            set_css_active(
                &grid_btn,
                "iskele-menu-seg-active",
                view_mode == FolderStackViewMode::Grid,
            );
            set_css_active(
                &list_btn,
                "iskele-menu-seg-active",
                view_mode == FolderStackViewMode::List,
            );

            let entries =
                list_folder(&cur_path, StackOptions::new(false, true, sort)).unwrap_or_default();
            let q = query.trim().to_ascii_lowercase();
            let filtered: Vec<_> = entries
                .into_iter()
                .filter(|e| q.is_empty() || e.name.to_ascii_lowercase().contains(&q))
                .take(120)
                .collect();

            count_badge.set_text(&if filtered.len() == 1 {
                "1 item".to_owned()
            } else {
                format!("{} items", filtered.len())
            });

            while let Some(child) = content_host.first_child() {
                content_host.remove(&child);
            }

            if filtered.is_empty() {
                let empty_box = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Vertical)
                    .spacing(6)
                    .halign(gtk4::Align::Center)
                    .valign(gtk4::Align::Center)
                    .margin_top(32)
                    .margin_bottom(32)
                    .build();
                let icon = gtk4::Image::from_icon_name("folder-open-symbolic");
                icon.set_pixel_size(32);
                let msg = gtk4::Label::new(Some(if q.is_empty() {
                    "Folder is empty"
                } else {
                    "No matching files"
                }));
                msg.add_css_class("iskele-flyout-muted");
                empty_box.append(&icon);
                empty_box.append(&msg);
                content_host.append(&empty_box);
                return;
            }

            match view_mode {
                FolderStackViewMode::List => {
                    let list = gtk4::Box::builder()
                        .orientation(gtk4::Orientation::Vertical)
                        .spacing(3)
                        .build();
                    for entry in filtered {
                        let btn = gtk4::Button::new();
                        btn.add_css_class("iskele-fm-row");
                        let row = gtk4::Box::builder()
                            .orientation(gtk4::Orientation::Horizontal)
                            .spacing(10)
                            .build();
                        let icon = gtk4::Image::from_icon_name(
                            entry.icon_name.as_deref().unwrap_or("text-x-generic"),
                        );
                        icon.set_pixel_size(24);
                        row.append(&icon);

                        let col = gtk4::Box::builder()
                            .orientation(gtk4::Orientation::Vertical)
                            .spacing(1)
                            .hexpand(true)
                            .valign(gtk4::Align::Center)
                            .build();
                        let name_lbl = gtk4::Label::builder()
                            .label(&entry.name)
                            .xalign(0.0)
                            .ellipsize(gtk4::pango::EllipsizeMode::End)
                            .build();
                        name_lbl.add_css_class("iskele-dash-metric");
                        let meta_text = if entry.is_dir {
                            "Folder".to_owned()
                        } else {
                            format!(
                                "{} · {}",
                                format_file_size(entry.size_bytes),
                                format_short_date(entry.modified_epoch)
                            )
                        };
                        let meta_lbl = gtk4::Label::builder().label(&meta_text).xalign(0.0).build();
                        meta_lbl.add_css_class("iskele-flyout-muted");
                        col.append(&name_lbl);
                        col.append(&meta_lbl);
                        row.append(&col);

                        if entry.is_dir {
                            row.append(&gtk4::Image::from_icon_name("go-next-symbolic"));
                        }
                        btn.set_child(Some(&row));

                        let target = entry.path;
                        if entry.is_dir {
                            let st_nav = Rc::clone(&state);
                            let se_nav = search_entry.clone();
                            let rr_nav = Rc::clone(&rerender_slot);
                            btn.connect_clicked(move |_| {
                                {
                                    let mut s = st_nav.borrow_mut();
                                    s.current_path.clone_from(&target);
                                    s.query.clear();
                                }
                                se_nav.set_text("");
                                if let Some(f) = rr_nav.borrow().clone() {
                                    f();
                                }
                            });
                        } else {
                            let pop_c = pop.clone();
                            btn.connect_clicked(move |_| {
                                let _ = open_path_xdg(&target);
                                pop_c.popdown();
                            });
                        }
                        list.append(&btn);
                    }
                    content_host.append(&list);
                }
                FolderStackViewMode::Grid | FolderStackViewMode::Fan => {
                    let flow = gtk4::FlowBox::builder()
                        .min_children_per_line(3)
                        .max_children_per_line(3)
                        .homogeneous(true)
                        .column_spacing(6)
                        .row_spacing(6)
                        .selection_mode(gtk4::SelectionMode::None)
                        .build();
                    for entry in filtered {
                        let btn = gtk4::Button::builder().width_request(120).build();
                        btn.add_css_class("iskele-fm-tile");
                        let col = gtk4::Box::builder()
                            .orientation(gtk4::Orientation::Vertical)
                            .spacing(4)
                            .halign(gtk4::Align::Center)
                            .valign(gtk4::Align::Center)
                            .build();
                        let icon = gtk4::Image::from_icon_name(
                            entry.icon_name.as_deref().unwrap_or("text-x-generic"),
                        );
                        icon.set_pixel_size(36);
                        let name_lbl = gtk4::Label::builder()
                            .label(&entry.name)
                            .justify(gtk4::Justification::Center)
                            .wrap(true)
                            .wrap_mode(gtk4::pango::WrapMode::WordChar)
                            .lines(2)
                            .ellipsize(gtk4::pango::EllipsizeMode::End)
                            .max_width_chars(14)
                            .build();
                        name_lbl.add_css_class("iskele-wcard-title");
                        let sub_lbl = gtk4::Label::new(Some(&if entry.is_dir {
                            "Folder".to_owned()
                        } else {
                            format_file_size(entry.size_bytes)
                        }));
                        sub_lbl.add_css_class("iskele-flyout-muted");
                        col.append(&icon);
                        col.append(&name_lbl);
                        col.append(&sub_lbl);
                        btn.set_child(Some(&col));
                        btn.set_tooltip_text(Some(&entry.name));

                        let target = entry.path;
                        if entry.is_dir {
                            let st_nav = Rc::clone(&state);
                            let se_nav = search_entry.clone();
                            let rr_nav = Rc::clone(&rerender_slot);
                            btn.connect_clicked(move |_| {
                                {
                                    let mut s = st_nav.borrow_mut();
                                    s.current_path.clone_from(&target);
                                    s.query.clear();
                                }
                                se_nav.set_text("");
                                if let Some(f) = rr_nav.borrow().clone() {
                                    f();
                                }
                            });
                        } else {
                            let pop_c = pop.clone();
                            btn.connect_clicked(move |_| {
                                let _ = open_path_xdg(&target);
                                pop_c.popdown();
                            });
                        }
                        flow.insert(&btn, -1);
                    }
                    content_host.append(&flow);
                }
            }
        })
    };

    *rerender.borrow_mut() = Some(Rc::clone(&render_fn));
    render_fn();

    {
        let st_b = Rc::clone(&state);
        let se_b = search_entry.clone();
        let rf = Rc::clone(&render_fn);
        back_btn.connect_clicked(move |_| {
            let changed = {
                let mut s = st_b.borrow_mut();
                if s.current_path != s.root_path
                    && let Some(parent) = s.current_path.parent()
                {
                    s.current_path = parent.to_path_buf();
                    s.query.clear();
                    true
                } else {
                    false
                }
            };
            if changed {
                se_b.set_text("");
                rf();
            }
        });
    }
    {
        let st_s = Rc::clone(&state);
        let rf = Rc::clone(&render_fn);
        sort_btn.connect_clicked(move |_| {
            {
                let mut s = st_s.borrow_mut();
                s.sort = match s.sort {
                    StackSort::Modified => StackSort::Name,
                    StackSort::Name => StackSort::Modified,
                };
            }
            rf();
        });
    }
    {
        let st_g = Rc::clone(&state);
        let rf = Rc::clone(&render_fn);
        grid_btn.connect_clicked(move |_| {
            st_g.borrow_mut().view_mode = FolderStackViewMode::Grid;
            rf();
        });
    }
    {
        let st_l = Rc::clone(&state);
        let rf = Rc::clone(&render_fn);
        list_btn.connect_clicked(move |_| {
            st_l.borrow_mut().view_mode = FolderStackViewMode::List;
            rf();
        });
    }
    {
        let st_q = Rc::clone(&state);
        let rf = Rc::clone(&render_fn);
        search_entry.connect_changed(move |e| {
            let next = e.text().to_string();
            let changed = {
                let mut s = st_q.borrow_mut();
                if s.query == next {
                    false
                } else {
                    s.query = next;
                    true
                }
            };
            if changed {
                rf();
            }
        });
    }
    {
        let st_o = Rc::clone(&state);
        let pop_c = pop.clone();
        open_dir_btn.connect_clicked(move |_| {
            let cur = st_o.borrow().current_path.clone();
            let _ = open_path_xdg(&cur);
            pop_c.popdown();
        });
    }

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
    inner.set_width_request(264);
    let header = gtk4::Label::builder().label(label).xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    inner.append(&header);

    let card = dash_card(3);
    for id in desktop_ids {
        if let Some(app) = repo.find_by_id(id) {
            let icon = app
                .icon
                .as_deref()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or("application-x-executable");
            let btn = iconic_menu_row_sized(icon, &app.name, 20);
            let app_clone = app.clone();
            let pop_c = pop.clone();
            btn.connect_clicked(move |_| {
                let _ = launch_desktop_app(&app_clone);
                pop_c.popdown();
            });
            card.append(&btn);
        }
    }
    inner.append(&card);
    pop.popup();
}

/// Shows the Trash popover with item count, size, Open Trash, and Empty Trash.
pub fn show_trash_popover(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    inner.set_width_request(256);
    let trash = FreedesktopTrash::default();
    let state = trash.state().unwrap_or_default();

    let header_card = dash_card(4);
    let hrow = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .build();
    let icon = gtk4::Image::from_icon_name(if state.is_empty {
        "user-trash-symbolic"
    } else {
        "user-trash-full-symbolic"
    });
    icon.set_pixel_size(28);
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(1)
        .valign(gtk4::Align::Center)
        .build();
    let header = gtk4::Label::builder().label("Trash").xalign(0.0).build();
    header.add_css_class("iskele-flyout-title");
    let info = gtk4::Label::builder()
        .label(if state.is_empty {
            "Trash is empty".to_owned()
        } else {
            format!(
                "{} item(s) · {}",
                state.item_count,
                format_file_size(state.total_bytes)
            )
        })
        .xalign(0.0)
        .build();
    info.add_css_class("iskele-flyout-muted");
    col.append(&header);
    col.append(&info);
    hrow.append(&icon);
    hrow.append(&col);
    header_card.append(&hrow);
    inner.append(&header_card);

    let open_btn = iconic_menu_row("folder-open-symbolic", "Open Trash");
    let pop_o = pop.clone();
    open_btn.connect_clicked(move |_| {
        let _ = open_uri_xdg("trash:///");
        pop_o.popdown();
    });
    inner.append(&open_btn);

    if !state.is_empty {
        let empty_btn = iconic_menu_row("edit-delete-symbolic", "Empty Trash");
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

/// Extra context and callbacks passed to interactive widget flyouts.
#[derive(Clone)]
pub struct WidgetFlyoutContext {
    pub is_dark: bool,
    pub colors: ThemeCairoColors,
    pub cpu_history: Vec<f32>,
    pub rx_history: Vec<u64>,
    pub tx_history: Vec<u64>,
    pub on_open_settings: Option<Rc<dyn Fn()>>,
    pub on_open_setup: Option<Rc<dyn Fn()>>,
    pub on_set_weather_city: Option<Rc<dyn Fn(String)>>,
}

impl Default for WidgetFlyoutContext {
    fn default() -> Self {
        let colors = ThemeCairoColors::default();
        Self {
            is_dark: colors.is_dark,
            colors,
            cpu_history: Vec::new(),
            rx_history: Vec::new(),
            tx_history: Vec::new(),
            on_open_settings: None,
            on_open_setup: None,
            on_set_weather_city: None,
        }
    }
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
    show_widget_flyout_with_context(
        anchor,
        pointing_to,
        position,
        widget_id,
        snapshots,
        worker,
        &WidgetFlyoutContext::default(),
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
    let ctx = WidgetFlyoutContext {
        on_open_settings,
        on_open_setup,
        ..WidgetFlyoutContext::default()
    };
    show_widget_flyout_with_context(
        anchor,
        pointing_to,
        position,
        widget_id,
        snapshots,
        worker,
        &ctx,
    );
}

/// Shows a widget's interactive flyout popover with full theme polarity, history, and callbacks.
pub fn show_widget_flyout_with_context<S: std::hash::BuildHasher>(
    anchor: &impl IsA<gtk4::Widget>,
    pointing_to: Option<gdk::Rectangle>,
    position: gtk4::PositionType,
    widget_id: WidgetId,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
    ctx: &WidgetFlyoutContext,
) {
    let (pop, inner) = styled_popover(anchor, pointing_to, position);
    inner.set_width_request(280);

    match widget_id {
        WidgetId::Clock => {
            inner.set_width_request(300);
            build_clock_flyout(&inner, snapshots.get(&WidgetId::Clock), &pop);
        }
        WidgetId::DayProgress => {
            inner.set_width_request(340);
            build_day_progress_flyout(&inner, snapshots.get(&WidgetId::DayProgress), &ctx.colors);
        }
        WidgetId::Stopwatch | WidgetId::Countdown | WidgetId::Focus => {
            inner.set_width_request(300);
            build_timers_flyout(&inner, widget_id, snapshots, worker);
        }
        WidgetId::Media => build_media_flyout(&inner, snapshots.get(&WidgetId::Media), worker),
        WidgetId::Audio => build_audio_flyout(&inner, snapshots.get(&WidgetId::Audio), worker),
        WidgetId::QuickSettings | WidgetId::Battery | WidgetId::BluetoothBattery => {
            build_quick_settings_flyout(
                &inner,
                snapshots,
                worker,
                &pop,
                ctx.on_open_settings.clone(),
                ctx.on_open_setup.clone(),
            );
        }
        WidgetId::SystemStats | WidgetId::NetSpeed | WidgetId::Storage => {
            inner.set_width_request(440);
            inner.set_spacing(10);
            build_telemetry_flyout(&inner, snapshots, worker, &pop, ctx);
        }
        WidgetId::Weather => {
            inner.set_width_request(350);
            build_weather_flyout(
                &inner,
                snapshots.get(&WidgetId::Weather),
                worker,
                &pop,
                ctx.on_set_weather_city.clone(),
            );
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
    inner.set_width_request(310);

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

    let appearance_card = dash_card(6);

    // 1-click Surface Style row
    add_muted(&appearance_card, "Surface Style");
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
    appearance_card.append(&surface_row);

    // 1-click Theme mini-preview grid (2 columns × 3 rows)
    add_muted(&appearance_card, "Color Theme");
    let theme_grid = gtk4::Grid::builder()
        .column_spacing(6)
        .row_spacing(6)
        .column_homogeneous(true)
        .build();
    for (idx, theme) in DefaultThemeProvider
        .builtin_themes()
        .into_iter()
        .enumerate()
    {
        let is_active = ctx.theme_id == theme.id;
        let btn = gtk4::Button::new();
        btn.add_css_class("iskele-theme-chip");
        if is_active {
            btn.add_css_class("iskele-theme-chip-active");
        }
        btn.set_tooltip_text(Some(&theme.name));

        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(7)
            .valign(gtk4::Align::Center)
            .build();

        let bg_rgb = parse_hex_rgb(&theme.palette.dock_bg).unwrap_or((0.08, 0.10, 0.14));
        let accent_rgb = parse_hex_rgb(&theme.palette.accent).unwrap_or((0.30, 0.64, 1.0));
        let sec_rgb = parse_hex_rgb(&theme.palette.indicator_running).unwrap_or((0.54, 0.71, 0.97));
        let text_rgb = parse_hex_rgb(&theme.palette.text_primary).unwrap_or((0.95, 0.96, 0.98));
        let is_dark = theme.is_dark;

        let preview = gtk4::DrawingArea::builder()
            .content_width(32)
            .content_height(20)
            .valign(gtk4::Align::Center)
            .build();
        preview.set_draw_func(move |_da, cr, w, h| {
            draw_theme_mini_dock(
                cr,
                f64::from(w),
                f64::from(h),
                bg_rgb,
                accent_rgb,
                sec_rgb,
                text_rgb,
                is_dark,
            );
        });
        row.append(&preview);

        let short_name = match theme.id.as_str() {
            "midnight-glass" => "Midnight",
            "frosted-light" => "Frosted",
            "mint-graphite" => "Mint",
            "nordic-slate" => "Nordic",
            "solar-amber" => "Amber",
            "oled-obsidian" => "OLED",
            _ => theme.name.as_str(),
        };
        let lbl = gtk4::Label::builder()
            .label(short_name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        lbl.add_css_class("iskele-wcard-title");
        row.append(&lbl);

        if is_active {
            let check = gtk4::Image::from_icon_name("object-select-symbolic");
            check.set_pixel_size(12);
            row.append(&check);
        }

        btn.set_child(Some(&row));
        let tid = theme.id.clone();
        let pop_t = pop.clone();
        let cb = Rc::clone(&ctx.on_set_theme);
        btn.connect_clicked(move |_| {
            cb(tid.clone());
            pop_t.popdown();
        });
        let col = i32::try_from(idx % 2).unwrap_or(0);
        let grid_row = i32::try_from(idx / 2).unwrap_or(0);
        theme_grid.attach(&btn, col, grid_row, 1, 1);
    }
    appearance_card.append(&theme_grid);

    // 1-click Visibility row
    add_muted(&appearance_card, "Visibility");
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
    appearance_card.append(&hide_row);
    inner.append(&appearance_card);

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
    iconic_menu_row_sized(icon_name, label, 16)
}

fn iconic_menu_row_sized(icon_name: &str, label: &str, pixel_size: i32) -> gtk4::Button {
    let btn = gtk4::Button::new();
    btn.add_css_class("iskele-menu-row");
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let img = gtk4::Image::from_icon_name(icon_name);
    img.set_pixel_size(pixel_size);
    let lbl = gtk4::Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    row.append(&img);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}

fn make_seg_icon_button(icon_name: &str, label: &str) -> gtk4::Button {
    let btn = gtk4::Button::new();
    btn.add_css_class("iskele-menu-seg");
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk4::Align::Center)
        .build();
    let img = gtk4::Image::from_icon_name(icon_name);
    let lbl = gtk4::Label::new(Some(label));
    row.append(&img);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}

fn set_iconic_row_label(btn: &gtk4::Button, text: &str) {
    if let Some(row) = btn.child()
        && let Some(img) = row.first_child()
        && let Some(lbl) = img
            .next_sibling()
            .and_then(|w| w.downcast::<gtk4::Label>().ok())
    {
        lbl.set_text(text);
    }
}

fn set_css_active(widget: &impl IsA<gtk4::Widget>, class: &str, active: bool) {
    if active {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn format_file_size(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn shorten_home_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_owned();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn format_short_date(epoch_secs: i64) -> String {
    if epoch_secs <= 0 {
        return "—".to_owned();
    }
    let days = epoch_secs.div_euclid(86_400);
    // Howard Hinnant civil-from-days algorithm (UTC YYYY-MM-DD).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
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

fn dash_card(spacing: i32) -> gtk4::Box {
    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(spacing)
        .build();
    card.add_css_class("iskele-dash-card");
    card
}

#[allow(clippy::too_many_arguments)]
fn draw_theme_mini_dock(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    bg: (f64, f64, f64),
    accent: (f64, f64, f64),
    secondary: (f64, f64, f64),
    text: (f64, f64, f64),
    is_dark: bool,
) {
    // Soft rounded pill representing a miniature dock surface.
    draw_pill_path(cr, 0.5, 0.5, w - 1.0, h - 1.0, 5.5);
    let grad = cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
    let lift = if is_dark { 0.09 } else { 0.03 };
    grad.add_color_stop_rgb(
        0.0,
        (bg.0 + lift).min(1.0),
        (bg.1 + lift).min(1.0),
        (bg.2 + lift).min(1.0),
    );
    grad.add_color_stop_rgb(1.0, bg.0, bg.1, bg.2);
    let _ = cr.set_source(&grad);
    let _ = cr.fill_preserve();

    // Subtle crisp outer border matching polarity.
    if is_dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.24);
    } else {
        cr.set_source_rgba(text.0, text.1, text.2, 0.22);
    }
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Top specular glass hairline inside pill.
    cr.new_path();
    cr.move_to(5.0, 1.8);
    cr.line_to(w - 5.0, 1.8);
    cr.set_source_rgba(1.0, 1.0, 1.0, if is_dark { 0.22 } else { 0.72 });
    cr.set_line_width(0.8);
    let _ = cr.stroke();

    // Three miniature rounded dock icon tiles.
    let tile_w = 5.5;
    let tile_h = 5.5;
    let y = 5.5;
    let cols = [
        (5.5, text, 0.70),
        (13.25, accent, 0.95),
        (21.0, secondary, 0.85),
    ];
    for (x, rgb, alpha) in cols {
        draw_pill_path(cr, x, y, tile_w, tile_h, 1.6);
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, alpha);
        let _ = cr.fill();
    }

    // Crisp accent indicator bar along the bottom center.
    draw_pill_path(cr, 11.0, h - 4.2, 10.0, 1.8, 0.9);
    cr.set_source_rgba(accent.0, accent.1, accent.2, 0.95);
    let _ = cr.fill();
    cr.new_path();
}

fn build_clock_flyout(inner: &gtk4::Box, snap: Option<&WidgetSnapshot>, pop: &gtk4::Popover) {
    let header_card = dash_card(4);
    let header_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let text_col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(1)
        .hexpand(true)
        .build();
    if let Some(WidgetSnapshot::Clock(c)) = snap {
        let time_lbl = gtk4::Label::builder()
            .label(&c.formatted_time)
            .xalign(0.0)
            .build();
        time_lbl.add_css_class("iskele-dash-big");
        text_col.append(&time_lbl);

        let date_lbl = gtk4::Label::builder()
            .label(format!("{} · {}", c.weekday, c.formatted_date))
            .xalign(0.0)
            .build();
        date_lbl.add_css_class("iskele-flyout-muted");
        text_col.append(&date_lbl);
    } else {
        add_title(&text_col, "Clock & Calendar");
    }

    let open_cal_btn = make_seg_icon_button("x-office-calendar-symbolic", "Calendar");
    open_cal_btn.set_valign(gtk4::Align::Center);
    open_cal_btn.set_tooltip_text(Some("Open Calendar app"));
    let pop_btn = pop.clone();
    open_cal_btn.connect_clicked(move |_| {
        let _ = open_calendar_app();
        pop_btn.popdown();
    });

    header_row.append(&text_col);
    header_row.append(&open_cal_btn);
    header_card.append(&header_row);
    inner.append(&header_card);

    let cal = gtk4::Calendar::new();
    let cal_click = gtk4::GestureClick::builder().button(1).build();
    let cal_pick = cal.clone();
    let pop_cal = pop.clone();
    cal_click.connect_released(move |_g, _n, x, y| {
        if let Some(target) = cal_pick.pick(x, y, gtk4::PickFlags::DEFAULT)
            && let Some(lbl) = target.downcast_ref::<gtk4::Label>()
            && !lbl.has_css_class("day-name")
        {
            let _ = open_calendar_app();
            pop_cal.popdown();
        }
    });
    cal.add_controller(cal_click);
    inner.append(&cal);
}

fn build_day_progress_flyout(
    inner: &gtk4::Box,
    snap: Option<&WidgetSnapshot>,
    colors: &ThemeCairoColors,
) {
    add_title(inner, "Day & Year Progress");
    add_muted(
        inner,
        "Shows how much of today (24h) and this year has elapsed.",
    );

    let (day_ratio, year_ratio, rem_mins) = match snap {
        Some(WidgetSnapshot::DayProgress(dp)) => (
            dp.day_progress_ratio.clamp(0.0, 1.0),
            dp.year_progress_ratio.clamp(0.0, 1.0),
            dp.remaining_day_minutes,
        ),
        _ => (0.0, 0.0, 0),
    };

    let pal = *colors;
    let card = dash_card(8);
    let area = gtk4::DrawingArea::builder()
        .content_width(312)
        .content_height(132)
        .build();
    area.set_draw_func(move |_da, cr, w, h| {
        draw_day_progress_panel(
            cr,
            f64::from(w),
            f64::from(h),
            day_ratio,
            year_ratio,
            rem_mins,
            &pal,
        );
    });
    card.append(&area);
    inner.append(&card);
}

fn draw_day_progress_panel(
    cr: &cairo::Context,
    w: f64,
    _h: f64,
    day_ratio: f32,
    year_ratio: f32,
    rem_mins: u32,
    pal: &ThemeCairoColors,
) {
    let text_primary = (
        pal.text_primary.0,
        pal.text_primary.1,
        pal.text_primary.2,
        0.96,
    );
    let text_muted = (
        pal.text_secondary.0,
        pal.text_secondary.1,
        pal.text_secondary.2,
        0.88,
    );
    let track = if pal.is_dark {
        (1.0, 1.0, 1.0, 0.13)
    } else {
        (
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.12,
        )
    };

    // Today section
    let rem_h = rem_mins / 60;
    let rem_m = rem_mins % 60;
    let day_pct = f64::from(day_ratio) * 100.0;
    let year_pct = f64::from(year_ratio) * 100.0;

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(11.0);
    cr.set_source_rgba(text_muted.0, text_muted.1, text_muted.2, text_muted.3);
    cr.move_to(2.0, 14.0);
    let _ = cr.show_text("TODAY");
    cr.new_path();

    let day_pct_text = format!("{day_pct:.0}%");
    if let Ok(ext) = cr.text_extents(&day_pct_text) {
        cr.set_source_rgba(
            text_primary.0,
            text_primary.1,
            text_primary.2,
            text_primary.3,
        );
        cr.move_to(w - ext.width() - ext.x_bearing() - 2.0, 14.0);
        let _ = cr.show_text(&day_pct_text);
        cr.new_path();
    }

    draw_rounded_progress_bar(
        cr,
        2.0,
        22.0,
        w - 4.0,
        10.0,
        f64::from(day_ratio),
        pal.accent,
        track,
    );

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(10.5);
    cr.set_source_rgba(text_muted.0, text_muted.1, text_muted.2, text_muted.3);
    cr.move_to(2.0, 46.0);
    let _ = cr.show_text(&format!("{rem_h}h {rem_m}m left today"));
    cr.new_path();

    // 3x10 dot matrix preview matching the dock widget
    let cols = 10_usize;
    let rows = 3_usize;
    let total_dots = cols * rows;
    let filled = ((day_ratio.clamp(0.0, 1.0) * total_dots as f32).round() as usize).min(total_dots);
    let dot_r = 3.2;
    let gap_x = (w - 4.0 - dot_r * 2.0) / (cols - 1) as f64;
    let start_y = 58.0;
    let gap_y = 10.0;
    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            let cx = 2.0 + dot_r + c as f64 * gap_x;
            let cy = start_y + r as f64 * gap_y;
            cr.new_path();
            if idx < filled {
                cr.set_source_rgba(pal.accent.0, pal.accent.1, pal.accent.2, 0.96);
            } else {
                cr.set_source_rgba(track.0, track.1, track.2, track.3);
            }
            cr.arc(cx, cy, dot_r, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    }

    // Year section
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(11.0);
    cr.set_source_rgba(text_muted.0, text_muted.1, text_muted.2, text_muted.3);
    cr.move_to(2.0, 102.0);
    let _ = cr.show_text("THIS YEAR");
    cr.new_path();

    let year_pct_text = format!("{year_pct:.1}%");
    if let Ok(ext) = cr.text_extents(&year_pct_text) {
        cr.set_source_rgba(
            text_primary.0,
            text_primary.1,
            text_primary.2,
            text_primary.3,
        );
        cr.move_to(w - ext.width() - ext.x_bearing() - 2.0, 102.0);
        let _ = cr.show_text(&year_pct_text);
        cr.new_path();
    }

    draw_rounded_progress_bar(
        cr,
        2.0,
        110.0,
        w - 4.0,
        10.0,
        f64::from(year_ratio),
        pal.secondary,
        track,
    );
}

fn build_timers_flyout<S: std::hash::BuildHasher>(
    inner: &gtk4::Box,
    focus_id: WidgetId,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
) {
    let title = match focus_id {
        WidgetId::Stopwatch => "Stopwatch",
        WidgetId::Countdown => "Countdown",
        _ => "Focus Timer",
    };
    add_title(inner, title);

    let ordered = match focus_id {
        WidgetId::Stopwatch => [WidgetId::Stopwatch, WidgetId::Countdown, WidgetId::Focus],
        WidgetId::Countdown => [WidgetId::Countdown, WidgetId::Stopwatch, WidgetId::Focus],
        _ => [WidgetId::Focus, WidgetId::Countdown, WidgetId::Stopwatch],
    };

    for id in ordered {
        match id {
            WidgetId::Stopwatch => {
                if let Some(WidgetSnapshot::Stopwatch(sw)) = snapshots.get(&WidgetId::Stopwatch) {
                    let card = dash_card(6);
                    let secs = sw.elapsed_ms / 1000;
                    let tenths = (sw.elapsed_ms % 1000) / 100;
                    let lbl = gtk4::Label::builder()
                        .label(format!("{:02}:{:02}.{tenths}", secs / 60, secs % 60))
                        .xalign(0.0)
                        .build();
                    lbl.add_css_class(if focus_id == WidgetId::Stopwatch {
                        "iskele-dash-big"
                    } else {
                        "iskele-dash-metric"
                    });
                    card.append(&lbl);
                    add_muted(&card, &format!("Stopwatch · {} laps", sw.laps_ms.len()));
                    let row = gtk4::Box::builder().spacing(6).homogeneous(true).build();
                    let b1 = gtk4::Button::with_label(if sw.running { "Pause" } else { "Start" });
                    let w1 = Rc::clone(worker);
                    b1.connect_clicked(move |_| {
                        w1.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchStartPause);
                    });
                    let b2 = gtk4::Button::with_label("Lap");
                    let w2 = Rc::clone(worker);
                    b2.connect_clicked(move |_| {
                        w2.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchLap);
                    });
                    let b3 = gtk4::Button::with_label("Reset");
                    let w3 = Rc::clone(worker);
                    b3.connect_clicked(move |_| {
                        w3.dispatch(WidgetId::Stopwatch, WidgetAction::StopwatchReset);
                    });
                    row.append(&b1);
                    row.append(&b2);
                    row.append(&b3);
                    card.append(&row);
                    inner.append(&card);
                }
            }
            WidgetId::Countdown => {
                if let Some(WidgetSnapshot::Countdown(cd)) = snapshots.get(&WidgetId::Countdown) {
                    let card = dash_card(6);
                    let lbl = gtk4::Label::builder()
                        .label(format!(
                            "{:02}:{:02}",
                            cd.remaining_secs / 60,
                            cd.remaining_secs % 60
                        ))
                        .xalign(0.0)
                        .build();
                    lbl.add_css_class(if focus_id == WidgetId::Countdown {
                        "iskele-dash-big"
                    } else {
                        "iskele-dash-metric"
                    });
                    card.append(&lbl);
                    add_muted(&card, "Countdown");
                    let row = gtk4::Box::builder().spacing(6).homogeneous(true).build();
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
                    card.append(&row);
                    inner.append(&card);
                }
            }
            WidgetId::Focus => {
                if let Some(WidgetSnapshot::Focus(f)) = snapshots.get(&WidgetId::Focus) {
                    let card = dash_card(6);
                    let phase_name = match f.phase {
                        FocusPhase::Idle => "Ready",
                        FocusPhase::Work => "Focusing",
                        FocusPhase::ShortBreak => "Short break",
                        FocusPhase::LongBreak => "Long break",
                    };
                    let lbl = gtk4::Label::builder()
                        .label(format!(
                            "{:02}:{:02}",
                            f.remaining_secs / 60,
                            f.remaining_secs % 60
                        ))
                        .xalign(0.0)
                        .build();
                    lbl.add_css_class(if focus_id == WidgetId::Focus {
                        "iskele-dash-big"
                    } else {
                        "iskele-dash-metric"
                    });
                    card.append(&lbl);
                    add_muted(
                        &card,
                        &format!("{phase_name} · {} completed", f.completed_sessions),
                    );
                    let row = gtk4::Box::builder().spacing(6).homogeneous(true).build();
                    let start = gtk4::Button::with_label("Start 25m");
                    let w1 = Rc::clone(worker);
                    start.connect_clicked(move |_| {
                        w1.dispatch(WidgetId::Focus, WidgetAction::FocusStartWorkSecs(1500));
                    });
                    let stop = gtk4::Button::with_label("Stop");
                    let w2 = Rc::clone(worker);
                    stop.connect_clicked(move |_| {
                        w2.dispatch(WidgetId::Focus, WidgetAction::FocusStop);
                    });
                    row.append(&start);
                    row.append(&stop);
                    card.append(&row);
                    inner.append(&card);
                }
            }
            _ => {}
        }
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
        .spacing(10)
        .build();
    let prev = gtk4::Button::from_icon_name("media-skip-backward-symbolic");
    prev.add_css_class("iskele-menu-seg");
    let w1 = Rc::clone(worker);
    prev.connect_clicked(move |_| w1.dispatch(WidgetId::Media, WidgetAction::MediaPrevious));

    let play_icon = match m.status {
        MediaPlaybackStatus::Playing => "media-playback-pause-symbolic",
        MediaPlaybackStatus::Paused | MediaPlaybackStatus::Stopped => {
            "media-playback-start-symbolic"
        }
    };
    let play = gtk4::Button::from_icon_name(play_icon);
    play.add_css_class("iskele-menu-seg");
    play.add_css_class("iskele-menu-seg-active");
    let w2 = Rc::clone(worker);
    play.connect_clicked(move |_| w2.dispatch(WidgetId::Media, WidgetAction::MediaPlayPause));

    let next = gtk4::Button::from_icon_name("media-skip-forward-symbolic");
    next.add_css_class("iskele-menu-seg");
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

    let vol_card = dash_card(6);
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
    vol_card.append(&scale);

    let mute_btn = iconic_menu_row(
        if a.muted {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        },
        if a.muted { "Unmute" } else { "Mute" },
    );
    if a.muted {
        mute_btn.add_css_class("iskele-menu-seg-active");
    }
    let w_mute = Rc::clone(worker);
    mute_btn.connect_clicked(move |_| w_mute.dispatch(WidgetId::Audio, WidgetAction::ToggleMute));
    vol_card.append(&mute_btn);
    inner.append(&vol_card);

    if !a.sinks.is_empty() {
        let sinks_card = dash_card(3);
        let hdr = gtk4::Label::builder()
            .label("OUTPUT DEVICES")
            .xalign(0.0)
            .build();
        hdr.add_css_class("iskele-dash-heading");
        sinks_card.append(&hdr);
        for sink in &a.sinks {
            let icon = if sink.is_default {
                "object-select-symbolic"
            } else {
                "audio-speakers-symbolic"
            };
            let btn = iconic_menu_row(icon, &sink.description);
            if sink.is_default {
                btn.add_css_class("iskele-menu-seg-active");
            }
            let id = sink.id.clone();
            let w = Rc::clone(worker);
            btn.connect_clicked(move |_| {
                w.dispatch(WidgetId::Audio, WidgetAction::SelectAudioSink(id.clone()));
            });
            sinks_card.append(&btn);
        }
        inner.append(&sinks_card);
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
        let toggles_card = dash_card(6);
        let wifi_label = match &qs.wifi_ssid {
            Some(ssid) if qs.wifi_enabled => format!("Wi-Fi · {ssid}"),
            _ if qs.wifi_enabled => "Wi-Fi · On".to_owned(),
            _ => "Wi-Fi · Off".to_owned(),
        };
        let wifi_btn = iconic_menu_row("network-wireless-symbolic", &wifi_label);
        set_css_active(&wifi_btn, "iskele-menu-seg-active", qs.wifi_enabled);
        let w1 = Rc::clone(worker);
        wifi_btn.connect_clicked(move |_| {
            w1.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleWifi);
        });
        toggles_card.append(&wifi_btn);

        let bt_btn = iconic_menu_row(
            "bluetooth-symbolic",
            if qs.bluetooth_enabled {
                "Bluetooth · On"
            } else {
                "Bluetooth · Off"
            },
        );
        set_css_active(&bt_btn, "iskele-menu-seg-active", qs.bluetooth_enabled);
        let w2 = Rc::clone(worker);
        bt_btn.connect_clicked(move |_| {
            w2.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleBluetooth);
        });
        toggles_card.append(&bt_btn);

        let dnd_btn = iconic_menu_row(
            "weather-clear-night-symbolic",
            if qs.dnd_enabled {
                "Do Not Disturb · On"
            } else {
                "Do Not Disturb · Off"
            },
        );
        set_css_active(&dnd_btn, "iskele-menu-seg-active", qs.dnd_enabled);
        let w3 = Rc::clone(worker);
        dnd_btn.connect_clicked(move |_| {
            w3.dispatch(WidgetId::QuickSettings, WidgetAction::ToggleDnd);
        });
        toggles_card.append(&dnd_btn);

        if let Some(bright) = qs.brightness_percent {
            toggles_card.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
            let initial_pct = bright.round().clamp(5.0, 100.0) as u8;
            let bright_lbl = gtk4::Label::builder()
                .label(format!("Brightness · {initial_pct}%"))
                .xalign(0.0)
                .build();
            bright_lbl.add_css_class("iskele-flyout-muted");
            toggles_card.append(&bright_lbl);
            let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 5.0, 100.0, 1.0);
            scale.set_round_digits(0);
            scale.set_value(f64::from(initial_pct));
            let last_sent_pct = Rc::new(Cell::new(initial_pct));
            let wb = Rc::clone(worker);
            let bl = bright_lbl.clone();
            scale.connect_value_changed(move |s| {
                let pct = s.value().round().clamp(5.0, 100.0) as u8;
                bl.set_text(&format!("Brightness · {pct}%"));
                if pct != last_sent_pct.get() {
                    last_sent_pct.set(pct);
                    wb.dispatch(
                        WidgetId::QuickSettings,
                        WidgetAction::SetBrightnessPercent(f32::from(pct)),
                    );
                }
            });
            toggles_card.append(&scale);
        }
        inner.append(&toggles_card);

        // Refresh toggle button states in-place while the popover remains open.
        let pop_weak = pop.downgrade();
        let w_poll = Rc::clone(worker);
        let wifi_ref = wifi_btn;
        let bt_ref = bt_btn;
        let dnd_ref = dnd_btn;
        glib::timeout_add_local(Duration::from_millis(600), move || {
            let Some(p) = pop_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !p.is_visible() {
                return glib::ControlFlow::Break;
            }
            if let Some(WidgetSnapshot::QuickSettings(q)) =
                w_poll.snapshot_map().get(&WidgetId::QuickSettings)
            {
                let wifi_text = match &q.wifi_ssid {
                    Some(ssid) if q.wifi_enabled => format!("Wi-Fi · {ssid}"),
                    _ if q.wifi_enabled => "Wi-Fi · On".to_owned(),
                    _ => "Wi-Fi · Off".to_owned(),
                };
                set_iconic_row_label(&wifi_ref, &wifi_text);
                set_css_active(&wifi_ref, "iskele-menu-seg-active", q.wifi_enabled);
                set_iconic_row_label(
                    &bt_ref,
                    if q.bluetooth_enabled {
                        "Bluetooth · On"
                    } else {
                        "Bluetooth · Off"
                    },
                );
                set_css_active(&bt_ref, "iskele-menu-seg-active", q.bluetooth_enabled);
                set_iconic_row_label(
                    &dnd_ref,
                    if q.dnd_enabled {
                        "Do Not Disturb · On"
                    } else {
                        "Do Not Disturb · Off"
                    },
                );
                set_css_active(&dnd_ref, "iskele-menu-seg-active", q.dnd_enabled);
            }
            glib::ControlFlow::Continue
        });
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
            let btn = make_seg_icon_button("preferences-system-symbolic", "Settings");
            let p = pop.clone();
            btn.connect_clicked(move |_| {
                p.popdown();
                on_s();
            });
            foot.append(&btn);
        }
        if let Some(on_w) = on_open_setup {
            let btn = make_seg_icon_button("starred-symbolic", "Setup");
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

const DASH_HISTORY_LEN: usize = 36;

/// Live state rendered inside the visual System & Telemetry dashboard popover.
#[derive(Clone, Default)]
pub struct TelemetryDashState {
    pub colors: ThemeCairoColors,
    pub stats: Option<SystemStatsSnapshot>,
    pub net: Option<NetSpeedSnapshot>,
    pub battery: Option<BatterySnapshot>,
    pub storage: Option<StorageSnapshot>,
    pub cpu_hist: VecDeque<f32>,
    pub rx_hist: VecDeque<u64>,
    pub tx_hist: VecDeque<u64>,
}

impl TelemetryDashState {
    fn from_snapshots<S: std::hash::BuildHasher>(
        snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
        ctx: &WidgetFlyoutContext,
    ) -> Self {
        let mut st = Self {
            colors: ctx.colors,
            stats: None,
            net: None,
            battery: None,
            storage: None,
            cpu_hist: ctx.cpu_history.iter().copied().collect(),
            rx_hist: ctx.rx_history.iter().copied().collect(),
            tx_hist: ctx.tx_history.iter().copied().collect(),
        };
        st.ingest(snapshots);
        st
    }

    fn ingest<S: std::hash::BuildHasher>(
        &mut self,
        snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    ) {
        if let Some(WidgetSnapshot::SystemStats(s)) = snapshots.get(&WidgetId::SystemStats) {
            self.stats = Some(s.clone());
            push_bounded(&mut self.cpu_hist, s.cpu_percent.clamp(0.0, 100.0));
        }
        if let Some(WidgetSnapshot::NetSpeed(n)) = snapshots.get(&WidgetId::NetSpeed) {
            self.net = Some(n.clone());
            push_bounded(&mut self.rx_hist, n.rx_bytes_per_sec);
            push_bounded(&mut self.tx_hist, n.tx_bytes_per_sec);
        }
        if let Some(WidgetSnapshot::Battery(b)) = snapshots.get(&WidgetId::Battery) {
            self.battery = Some(b.clone());
        }
        if let Some(WidgetSnapshot::Storage(s)) = snapshots.get(&WidgetId::Storage) {
            self.storage = Some(s.clone());
        }
    }
}

fn push_bounded<T>(buf: &mut VecDeque<T>, value: T) {
    while buf.len() >= DASH_HISTORY_LEN {
        buf.pop_front();
    }
    buf.push_back(value);
}

struct TelemetryWidgets {
    status_badge: gtk4::Label,
    cpu_metric: gtk4::Label,
    net_iface: gtk4::Label,
    net_rx: gtk4::Label,
    net_tx: gtk4::Label,
    gauges_area: gtk4::DrawingArea,
    cpu_area: gtk4::DrawingArea,
    net_area: gtk4::DrawingArea,
    disk_area: gtk4::DrawingArea,
}

impl TelemetryWidgets {
    fn sync_from(&self, state: &TelemetryDashState) {
        if let Some(s) = &state.stats {
            let temp_str = s
                .cpu_temp_c
                .map_or_else(String::new, |t| format!(" · {t:.0}°C"));
            self.status_badge.set_text(&if let Some(t) = s.cpu_temp_c {
                format!("{t:.0}°C · Live")
            } else {
                "Live".to_owned()
            });
            self.cpu_metric
                .set_text(&format!("{:.1}%{temp_str}", s.cpu_percent));
        } else {
            self.status_badge.set_text("Live");
            self.cpu_metric.set_text("—");
        }

        if let Some(n) = &state.net {
            let iface = if n.connected && !n.interface.is_empty() {
                n.interface.as_str()
            } else if n.interface.is_empty() {
                "Offline"
            } else {
                n.interface.as_str()
            };
            self.net_iface.set_text(iface);
            self.net_rx
                .set_text(&format!("↓ {}", format_rate_dash(n.rx_bytes_per_sec)));
            self.net_tx
                .set_text(&format!("↑ {}", format_rate_dash(n.tx_bytes_per_sec)));
        } else {
            self.net_iface.set_text("—");
            self.net_rx.set_text("↓ 0 B/s");
            self.net_tx.set_text("↑ 0 B/s");
        }

        let mount_rows = i32::try_from(
            state
                .storage
                .as_ref()
                .map_or(1, |st| st.mounts.len().clamp(1, 4)),
        )
        .unwrap_or(1);
        self.disk_area.set_content_height(mount_rows * 34 + 6);

        self.gauges_area.queue_draw();
        self.cpu_area.queue_draw();
        self.net_area.queue_draw();
        self.disk_area.queue_draw();
    }
}

fn build_telemetry_flyout<S: std::hash::BuildHasher>(
    inner: &gtk4::Box,
    snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    worker: &Rc<WidgetWorker>,
    pop: &gtk4::Popover,
    ctx: &WidgetFlyoutContext,
) {
    let state = Rc::new(RefCell::new(TelemetryDashState::from_snapshots(
        snapshots, ctx,
    )));
    let widgets = Rc::new(populate_telemetry_dashboard(inner, &state));
    widgets.sync_from(&state.borrow());

    let pop_weak = pop.downgrade();
    let worker_poll = Rc::clone(worker);
    let state_poll = Rc::clone(&state);
    let widgets_poll = Rc::clone(&widgets);
    glib::timeout_add_local(Duration::from_millis(800), move || {
        let Some(p) = pop_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !p.is_visible() {
            return glib::ControlFlow::Break;
        }
        let snaps = worker_poll.snapshot_map();
        let mut st = state_poll.borrow_mut();
        st.ingest(&snaps);
        widgets_poll.sync_from(&st);
        glib::ControlFlow::Continue
    });
}

/// Populates a container with the visual System & Telemetry dashboard widgets.
fn populate_telemetry_dashboard(
    inner: &gtk4::Box,
    state: &Rc<RefCell<TelemetryDashState>>,
) -> TelemetryWidgets {
    // Header row
    let header = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let title = gtk4::Label::builder()
        .label("System & Telemetry")
        .xalign(0.0)
        .hexpand(true)
        .build();
    title.add_css_class("iskele-flyout-title");
    let status_badge = gtk4::Label::new(Some("Live"));
    status_badge.add_css_class("iskele-dash-badge");
    header.append(&title);
    header.append(&status_badge);
    inner.append(&header);

    // 1. Hero Ring Gauges Card
    let gauges_card = dash_card(4);
    let gauges_area = gtk4::DrawingArea::builder()
        .content_width(416)
        .content_height(114)
        .build();
    let st_g = Rc::clone(state);
    gauges_area.set_draw_func(move |_da, cr, w, h| {
        draw_hero_gauges(cr, f64::from(w), f64::from(h), &st_g.borrow());
    });
    gauges_card.append(&gauges_area);
    inner.append(&gauges_card);

    // 2. CPU Activity Sparkline Card
    let cpu_card = dash_card(6);
    let cpu_hdr = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let cpu_heading = gtk4::Label::builder()
        .label("CPU ACTIVITY")
        .xalign(0.0)
        .hexpand(true)
        .build();
    cpu_heading.add_css_class("iskele-dash-heading");
    let cpu_metric = gtk4::Label::new(Some("—"));
    cpu_metric.add_css_class("iskele-dash-metric");
    cpu_hdr.append(&cpu_heading);
    cpu_hdr.append(&cpu_metric);
    cpu_card.append(&cpu_hdr);

    let cpu_area = gtk4::DrawingArea::builder()
        .content_width(416)
        .content_height(74)
        .build();
    let st_c = Rc::clone(state);
    cpu_area.set_draw_func(move |_da, cr, w, h| {
        let st = st_c.borrow();
        draw_cpu_history_graph(cr, f64::from(w), f64::from(h), &st.cpu_hist, &st.colors);
    });
    cpu_card.append(&cpu_area);
    inner.append(&cpu_card);

    // 3. Network Dual-Curve Card
    let net_card = dash_card(6);
    let net_hdr = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();
    let net_heading = gtk4::Label::new(Some("NETWORK"));
    net_heading.add_css_class("iskele-dash-heading");
    let net_iface = gtk4::Label::builder()
        .label("—")
        .xalign(0.0)
        .hexpand(true)
        .build();
    net_iface.add_css_class("iskele-flyout-muted");
    let net_rx = gtk4::Label::new(Some("↓ 0 B/s"));
    net_rx.add_css_class("iskele-dash-metric");
    let net_tx = gtk4::Label::new(Some("↑ 0 B/s"));
    net_tx.add_css_class("iskele-dash-metric");
    net_hdr.append(&net_heading);
    net_hdr.append(&net_iface);
    net_hdr.append(&net_rx);
    net_hdr.append(&net_tx);
    net_card.append(&net_hdr);

    let net_area = gtk4::DrawingArea::builder()
        .content_width(416)
        .content_height(70)
        .build();
    let st_n = Rc::clone(state);
    net_area.set_draw_func(move |_da, cr, w, h| {
        let st = st_n.borrow();
        draw_network_history_graph(
            cr,
            f64::from(w),
            f64::from(h),
            &st.rx_hist,
            &st.tx_hist,
            &st.colors,
        );
    });
    net_card.append(&net_area);
    inner.append(&net_card);

    // 4. Disk Storage Bars Card
    let disk_card = dash_card(6);
    let disk_heading = gtk4::Label::builder()
        .label("DISK STORAGE")
        .xalign(0.0)
        .build();
    disk_heading.add_css_class("iskele-dash-heading");
    disk_card.append(&disk_heading);

    let mount_rows = i32::try_from(
        state
            .borrow()
            .storage
            .as_ref()
            .map_or(1, |st| st.mounts.len().clamp(1, 4)),
    )
    .unwrap_or(1);
    let disk_area = gtk4::DrawingArea::builder()
        .content_width(416)
        .content_height(mount_rows * 34 + 6)
        .build();
    let st_d = Rc::clone(state);
    disk_area.set_draw_func(move |_da, cr, w, h| {
        let st = st_d.borrow();
        draw_storage_bars(
            cr,
            f64::from(w),
            f64::from(h),
            st.storage.as_ref(),
            &st.colors,
        );
    });
    disk_card.append(&disk_area);
    inner.append(&disk_card);

    TelemetryWidgets {
        status_badge,
        cpu_metric,
        net_iface,
        net_rx,
        net_tx,
        gauges_area,
        cpu_area,
        net_area,
        disk_area,
    }
}

fn draw_hero_gauges(cr: &cairo::Context, w: f64, _h: f64, state: &TelemetryDashState) {
    let pal = &state.colors;
    let col_w = w / 3.0;
    let cy = 44.0;
    let radius = 32.0;

    // Gauge 1: CPU
    let cpu_pct = state
        .stats
        .as_ref()
        .map_or(0.0, |s| s.cpu_percent.clamp(0.0, 100.0));
    let cpu_color = if cpu_pct >= 85.0 {
        pal.urgent
    } else {
        pal.accent
    };
    let cpu_sub = state
        .stats
        .as_ref()
        .and_then(|s| s.cpu_temp_c)
        .map_or_else(|| "CPU".to_owned(), |t| format!("CPU · {t:.0}°C"));
    draw_large_ring(
        cr,
        col_w * 0.5,
        cy,
        radius,
        f64::from(cpu_pct) / 100.0,
        cpu_color,
        &format!("{cpu_pct:.0}%"),
        &cpu_sub,
        pal,
    );

    // Gauge 2: RAM
    let (ram_pct, ram_sub) = state.stats.as_ref().map_or_else(
        || (0.0, "RAM".to_owned()),
        |s| {
            let pct = if s.memory_total_bytes > 0 {
                (s.memory_used_bytes as f64 / s.memory_total_bytes as f64 * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let used_g = s.memory_used_bytes as f64 / 1_073_741_824.0;
            let tot_g = s.memory_total_bytes as f64 / 1_073_741_824.0;
            (pct, format!("RAM · {used_g:.1}/{tot_g:.1}G"))
        },
    );
    draw_large_ring(
        cr,
        col_w * 1.5,
        cy,
        radius,
        ram_pct / 100.0,
        pal.secondary,
        &format!("{ram_pct:.0}%"),
        &ram_sub,
        pal,
    );

    // Gauge 3: GPU -> Battery -> Root Disk fallback
    let (third_ratio, third_color, third_val, third_sub) =
        if let Some(gpu_pct) = state.stats.as_ref().and_then(|s| s.gpu_percent) {
            let clamped = gpu_pct.clamp(0.0, 100.0);
            let sub = state
                .stats
                .as_ref()
                .and_then(|s| s.gpu_temp_c)
                .map_or_else(|| "GPU".to_owned(), |t| format!("GPU · {t:.0}°C"));
            (
                f64::from(clamped) / 100.0,
                if clamped >= 85.0 {
                    pal.urgent
                } else {
                    pal.accent
                },
                format!("{clamped:.0}%"),
                sub,
            )
        } else if let Some(bat) = state.battery.as_ref().filter(|b| b.present) {
            let clamped = bat.percentage.clamp(0.0, 100.0);
            let col = if clamped <= 15.0 {
                pal.urgent
            } else {
                pal.accent
            };
            let sub = if bat.status == BatteryStatus::Charging {
                "Battery · Chg".to_owned()
            } else {
                "Battery".to_owned()
            };
            (
                f64::from(clamped) / 100.0,
                col,
                format!("{clamped:.0}%"),
                sub,
            )
        } else if let Some(m) = state.storage.as_ref().and_then(|st| st.mounts.first()) {
            let pct = if m.total_bytes > 0 {
                (m.used_bytes as f64 / m.total_bytes as f64 * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            (
                pct / 100.0,
                if pct >= 90.0 { pal.urgent } else { pal.accent },
                format!("{pct:.0}%"),
                format!("Disk {}", m.mount_point),
            )
        } else {
            (0.0, pal.accent, "—".to_owned(), "Disk".to_owned())
        };

    draw_large_ring(
        cr,
        col_w * 2.5,
        cy,
        radius,
        third_ratio,
        third_color,
        &third_val,
        &third_sub,
        pal,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_large_ring(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    radius: f64,
    ratio: f64,
    rgb: (f64, f64, f64),
    value_text: &str,
    caption: &str,
    pal: &ThemeCairoColors,
) {
    let clamped = ratio.clamp(0.0, 1.0);
    let start = -std::f64::consts::FRAC_PI_2;

    cr.set_line_width(6.5);
    cr.set_line_cap(cairo::LineCap::Round);
    if pal.is_dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
    } else {
        cr.set_source_rgba(
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.12,
        );
    }
    cr.new_path();
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();

    if clamped > 0.005 {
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
    cr.set_font_size(14.5);
    if let Ok(ext) = cr.text_extents(value_text) {
        cr.set_source_rgba(
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.96,
        );
        cr.move_to(
            cx - ext.width() * 0.5 - ext.x_bearing(),
            cy + ext.height() * 0.36,
        );
        let _ = cr.show_text(value_text);
        cr.new_path();
    }

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(10.5);
    if let Ok(ext) = cr.text_extents(caption) {
        cr.set_source_rgba(
            pal.text_secondary.0,
            pal.text_secondary.1,
            pal.text_secondary.2,
            0.88,
        );
        cr.move_to(cx - ext.width() * 0.5 - ext.x_bearing(), cy + radius + 19.0);
        let _ = cr.show_text(caption);
        cr.new_path();
    }
}

fn draw_cpu_history_graph(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    samples: &VecDeque<f32>,
    pal: &ThemeCairoColors,
) {
    let pad_top = 4.0;
    let pad_bot = 6.0;
    let plot_h = (h - pad_top - pad_bot).max(12.0);
    let grid_rgba = if pal.is_dark {
        (1.0, 1.0, 1.0, 0.10)
    } else {
        (
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.10,
        )
    };

    // Subtle horizontal gridlines at 25%, 50%, 75%
    cr.set_line_width(1.0);
    cr.set_source_rgba(grid_rgba.0, grid_rgba.1, grid_rgba.2, grid_rgba.3);
    for frac in [0.25, 0.50, 0.75] {
        let gy = pad_top + plot_h * frac;
        cr.new_path();
        cr.move_to(0.0, gy);
        cr.line_to(w, gy);
        let _ = cr.stroke();
    }

    let pts: Vec<(f64, f64)> = if samples.len() >= 2 {
        let step_x = w / (samples.len() - 1) as f64;
        samples
            .iter()
            .enumerate()
            .map(|(i, val)| {
                let norm = (f64::from(*val) / 100.0).clamp(0.0, 1.0);
                (i as f64 * step_x, pad_top + plot_h * (1.0 - norm))
            })
            .collect()
    } else {
        let y = samples.back().map_or(pad_top + plot_h * 0.9, |val| {
            let norm = (f64::from(*val) / 100.0).clamp(0.0, 1.0);
            pad_top + plot_h * (1.0 - norm)
        });
        vec![(0.0, y), (w, y)]
    };

    let last_val = samples.back().copied().unwrap_or(0.0);
    let (r, g, b) = if last_val >= 85.0 {
        pal.urgent
    } else {
        pal.accent
    };

    // Area fill under CPU curve
    cr.new_path();
    cr.move_to(0.0, pad_top + plot_h);
    for (px, py) in &pts {
        cr.line_to(*px, *py);
    }
    cr.line_to(w, pad_top + plot_h);
    cr.close_path();
    let grad = cairo::LinearGradient::new(0.0, pad_top, 0.0, pad_top + plot_h);
    grad.add_color_stop_rgba(0.0, r, g, b, if pal.is_dark { 0.36 } else { 0.28 });
    grad.add_color_stop_rgba(1.0, r, g, b, 0.02);
    let _ = cr.set_source(&grad);
    let _ = cr.fill();

    // Crisp stroke
    cr.new_path();
    for (i, (px, py)) in pts.iter().enumerate() {
        if i == 0 {
            cr.move_to(*px, *py);
        } else {
            cr.line_to(*px, *py);
        }
    }
    cr.set_line_width(2.2);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_source_rgba(r, g, b, 0.96);
    let _ = cr.stroke();

    // Active endpoint dot
    if let Some(&(ex, ey)) = pts.last() {
        cr.new_path();
        cr.set_source_rgba(r, g, b, 1.0);
        cr.arc(ex - 2.0, ey, 3.4, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
}

fn draw_network_history_graph(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    rx_hist: &VecDeque<u64>,
    tx_hist: &VecDeque<u64>,
    pal: &ThemeCairoColors,
) {
    let pad_top = 4.0;
    let pad_bot = 6.0;
    let plot_h = (h - pad_top - pad_bot).max(12.0);
    let grid_rgba = if pal.is_dark {
        (1.0, 1.0, 1.0, 0.10)
    } else {
        (
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.10,
        )
    };
    cr.set_line_width(1.0);
    cr.set_source_rgba(grid_rgba.0, grid_rgba.1, grid_rgba.2, grid_rgba.3);
    cr.new_path();
    cr.move_to(0.0, pad_top + plot_h * 0.5);
    cr.line_to(w, pad_top + plot_h * 0.5);
    let _ = cr.stroke();

    let peak = rx_hist
        .iter()
        .chain(tx_hist.iter())
        .copied()
        .max()
        .unwrap_or(0)
        .max(10_240) as f64;

    draw_rate_series(
        cr,
        w,
        pad_top,
        plot_h,
        rx_hist,
        peak,
        pal.accent,
        true,
        pal.is_dark,
    );
    draw_rate_series(
        cr,
        w,
        pad_top,
        plot_h,
        tx_hist,
        peak,
        pal.secondary,
        false,
        pal.is_dark,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_rate_series(
    cr: &cairo::Context,
    w: f64,
    pad_top: f64,
    plot_h: f64,
    samples: &VecDeque<u64>,
    peak: f64,
    rgb: (f64, f64, f64),
    fill_area: bool,
    is_dark: bool,
) {
    let pts: Vec<(f64, f64)> = if samples.len() >= 2 {
        let step_x = w / (samples.len() - 1) as f64;
        samples
            .iter()
            .enumerate()
            .map(|(i, val)| {
                let norm = (*val as f64 / peak).clamp(0.0, 1.0);
                (i as f64 * step_x, pad_top + plot_h * (1.0 - norm))
            })
            .collect()
    } else {
        let y = samples.back().map_or(pad_top + plot_h, |val| {
            let norm = (*val as f64 / peak).clamp(0.0, 1.0);
            pad_top + plot_h * (1.0 - norm)
        });
        vec![(0.0, y), (w, y)]
    };

    if fill_area {
        cr.new_path();
        cr.move_to(0.0, pad_top + plot_h);
        for (px, py) in &pts {
            cr.line_to(*px, *py);
        }
        cr.line_to(w, pad_top + plot_h);
        cr.close_path();
        let grad = cairo::LinearGradient::new(0.0, pad_top, 0.0, pad_top + plot_h);
        grad.add_color_stop_rgba(0.0, rgb.0, rgb.1, rgb.2, if is_dark { 0.30 } else { 0.24 });
        grad.add_color_stop_rgba(1.0, rgb.0, rgb.1, rgb.2, 0.02);
        let _ = cr.set_source(&grad);
        let _ = cr.fill();
    }

    cr.new_path();
    for (i, (px, py)) in pts.iter().enumerate() {
        if i == 0 {
            cr.move_to(*px, *py);
        } else {
            cr.line_to(*px, *py);
        }
    }
    cr.set_line_width(2.0);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.96);
    let _ = cr.stroke();
}

fn draw_storage_bars(
    cr: &cairo::Context,
    w: f64,
    _h: f64,
    storage: Option<&StorageSnapshot>,
    pal: &ThemeCairoColors,
) {
    let text_primary = (
        pal.text_primary.0,
        pal.text_primary.1,
        pal.text_primary.2,
        0.96,
    );
    let text_muted = (
        pal.text_secondary.0,
        pal.text_secondary.1,
        pal.text_secondary.2,
        0.88,
    );
    let track = if pal.is_dark {
        (1.0, 1.0, 1.0, 0.13)
    } else {
        (
            pal.text_primary.0,
            pal.text_primary.1,
            pal.text_primary.2,
            0.12,
        )
    };

    let Some(st) = storage.filter(|s| !s.mounts.is_empty()) else {
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(11.0);
        cr.set_source_rgba(text_muted.0, text_muted.1, text_muted.2, text_muted.3);
        cr.move_to(2.0, 18.0);
        let _ = cr.show_text("No mounted disks detected");
        cr.new_path();
        return;
    };

    for (idx, m) in st.mounts.iter().take(4).enumerate() {
        let y = idx as f64 * 34.0;
        let used_g = m.used_bytes as f64 / 1_073_741_824.0;
        let tot_g = m.total_bytes as f64 / 1_073_741_824.0;
        let ratio = if m.total_bytes > 0 {
            (m.used_bytes as f64 / m.total_bytes as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pct = ratio * 100.0;
        let bar_rgb = if pct >= 88.0 { pal.urgent } else { pal.accent };

        let left_text = if m.label.is_empty() || m.label == m.mount_point {
            m.mount_point.clone()
        } else {
            format!("{} ({})", m.label, m.mount_point)
        };
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(11.0);
        cr.set_source_rgba(
            text_primary.0,
            text_primary.1,
            text_primary.2,
            text_primary.3,
        );
        cr.move_to(2.0, y + 13.0);
        let _ = cr.show_text(&left_text);
        cr.new_path();

        let right_text = format!("{used_g:.0} / {tot_g:.0} GiB ({pct:.0}%)");
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(10.5);
        if let Ok(ext) = cr.text_extents(&right_text) {
            cr.set_source_rgba(text_muted.0, text_muted.1, text_muted.2, text_muted.3);
            cr.move_to(w - ext.width() - ext.x_bearing() - 2.0, y + 13.0);
            let _ = cr.show_text(&right_text);
            cr.new_path();
        }

        draw_rounded_progress_bar(cr, 2.0, y + 19.0, w - 4.0, 8.0, ratio, bar_rgb, track);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_progress_bar(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    ratio: f64,
    rgb: (f64, f64, f64),
    track: (f64, f64, f64, f64),
) {
    let r = h * 0.5;
    draw_pill_path(cr, x, y, w, h, r);
    cr.set_source_rgba(track.0, track.1, track.2, track.3);
    let _ = cr.fill();

    let fill_w = (w * ratio.clamp(0.0, 1.0)).max(0.0);
    if fill_w > 1.0 {
        let clamped_w = fill_w.max(h).min(w);
        draw_pill_path(cr, x, y, clamped_w, h, r);
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.96);
        let _ = cr.fill();
    }
}

fn draw_pill_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5);
    cr.new_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}

fn format_rate_dash(bps: u64) -> String {
    if bps >= 1_048_576 {
        format!("{:.1} MB/s", bps as f64 / 1_048_576.0)
    } else if bps >= 1024 {
        format!("{:.0} KB/s", bps as f64 / 1024.0)
    } else {
        format!("{bps} B/s")
    }
}

fn build_weather_flyout(
    inner: &gtk4::Box,
    snap: Option<&WidgetSnapshot>,
    worker: &Rc<WidgetWorker>,
    pop: &gtk4::Popover,
    on_set_weather_city: Option<Rc<dyn Fn(String)>>,
) {
    let initial_weather = match snap {
        Some(WidgetSnapshot::Weather(w)) => Some(w.clone()),
        _ => None,
    };

    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .build();
    render_weather_content(&content_box, initial_weather.as_ref());
    inner.append(&content_box);

    let city_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();
    let entry = gtk4::Entry::builder()
        .placeholder_text("City (e.g. Yalova)")
        .hexpand(true)
        .build();
    if let Some(w) = &initial_weather {
        let short = w.location.split(',').next().unwrap_or(&w.location).trim();
        entry.set_text(short);
    }
    let set_btn = gtk4::Button::with_label("Set");
    set_btn.add_css_class("suggested-action");
    let refresh_btn = gtk4::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.set_tooltip_text(Some("Refresh forecast"));

    let status_lbl = gtk4::Label::builder()
        .label("")
        .xalign(0.0)
        .visible(false)
        .build();
    status_lbl.add_css_class("iskele-flyout-muted");

    let apply_city = {
        let entry = entry.clone();
        let worker = Rc::clone(worker);
        let status_lbl = status_lbl.clone();
        let content_box = content_box.clone();
        let pop_weak = pop.downgrade();
        let prev_updated = initial_weather
            .as_ref()
            .map(|w| (w.location.clone(), w.updated_epoch_secs));
        let on_set_cb = on_set_weather_city;
        Rc::new(move || {
            let city = entry.text().trim().to_owned();
            if city.is_empty() {
                return;
            }
            status_lbl.set_text(&format!("Updating weather for {city}…"));
            status_lbl.set_visible(true);
            if let Some(cb) = &on_set_cb {
                cb(city);
            } else {
                worker.dispatch(WidgetId::Weather, WidgetAction::SetWeatherCity(city));
            }

            let worker_p = Rc::clone(&worker);
            let cb_box = content_box.clone();
            let st_lbl = status_lbl.clone();
            let pw = pop_weak.clone();
            let prev = prev_updated.clone();
            let ticks = Rc::new(RefCell::new(0_u8));
            glib::timeout_add_local(Duration::from_millis(350), move || {
                let Some(p) = pw.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if !p.is_visible() {
                    return glib::ControlFlow::Break;
                }
                let mut t = ticks.borrow_mut();
                *t += 1;
                if let Some(WidgetSnapshot::Weather(w)) =
                    worker_p.snapshot_map().get(&WidgetId::Weather)
                {
                    let cur = Some((w.location.clone(), w.updated_epoch_secs));
                    if cur != prev {
                        render_weather_content(&cb_box, Some(w));
                        st_lbl.set_visible(false);
                        return glib::ControlFlow::Break;
                    }
                }
                if *t >= 20 {
                    st_lbl.set_text("Could not update yet — try Refresh.");
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        })
    };

    let on_set = Rc::clone(&apply_city);
    set_btn.connect_clicked(move |_| on_set());
    let on_enter = Rc::clone(&apply_city);
    entry.connect_activate(move |_| on_enter());

    let w_ref = Rc::clone(worker);
    let st_ref = status_lbl.clone();
    refresh_btn.connect_clicked(move |_| {
        st_ref.set_text("Refreshing…");
        st_ref.set_visible(true);
        w_ref.dispatch(WidgetId::Weather, WidgetAction::RefreshWeather);
    });

    city_row.append(&entry);
    city_row.append(&set_btn);
    city_row.append(&refresh_btn);
    inner.append(&city_row);
    inner.append(&status_lbl);
}

fn render_weather_content(container: &gtk4::Box, weather: Option<&WeatherSnapshot>) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    let hero = dash_card(6);
    if let Some(w) = weather {
        let top_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(12)
            .build();
        let glyph = gtk4::Label::new(Some(crate::widgets_bar::weather_icon_symbol(
            w.weather_code,
        )));
        glyph.add_css_class("iskele-dash-big");
        let temp_lbl = gtk4::Label::new(Some(&format!("{:.0}°C", w.temperature_c)));
        temp_lbl.add_css_class("iskele-dash-big");
        let info_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        let loc_lbl = gtk4::Label::builder()
            .label(&w.location)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        loc_lbl.add_css_class("iskele-flyout-title");
        let sum_lbl = gtk4::Label::builder().label(&w.summary).xalign(0.0).build();
        sum_lbl.add_css_class("iskele-flyout-muted");
        info_col.append(&loc_lbl);
        info_col.append(&sum_lbl);
        top_row.append(&glyph);
        top_row.append(&temp_lbl);
        top_row.append(&info_col);
        hero.append(&top_row);

        add_muted(
            &hero,
            &format!(
                "Feels {:.0}°C · Humidity {}% · Wind {:.0} km/h",
                w.feels_like_c, w.humidity_pct, w.wind_kmh
            ),
        );
        container.append(&hero);

        if !w.forecast.is_empty() {
            let fc_card = dash_card(5);
            let fc_hdr = gtk4::Label::builder().label("FORECAST").xalign(0.0).build();
            fc_hdr.add_css_class("iskele-dash-heading");
            fc_card.append(&fc_hdr);

            for day in w.forecast.iter().take(4) {
                let row = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(8)
                    .build();
                let date_lbl = gtk4::Label::builder()
                    .label(&day.date)
                    .xalign(0.0)
                    .width_chars(10)
                    .build();
                date_lbl.add_css_class("iskele-flyout-muted");
                let icon_lbl = gtk4::Label::new(Some(crate::widgets_bar::weather_icon_symbol(
                    day.weather_code,
                )));
                let desc_lbl = gtk4::Label::builder()
                    .label(&day.summary)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                desc_lbl.add_css_class("iskele-flyout-muted");
                let range_lbl = gtk4::Label::builder()
                    .label(format!("{:.0}° / {:.0}°", day.temp_min_c, day.temp_max_c))
                    .xalign(1.0)
                    .build();
                range_lbl.add_css_class("iskele-dash-metric");
                row.append(&date_lbl);
                row.append(&icon_lbl);
                row.append(&desc_lbl);
                row.append(&range_lbl);
                fc_card.append(&row);
            }
            container.append(&fc_card);
        }
    } else {
        add_title(&hero, "Weather");
        add_muted(&hero, "Fetching forecast…");
        container.append(&hero);
    }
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
    let card = dash_card(4);
    for (icon, label, mode) in [
        ("edit-cut-symbolic", "Region Select", ScreenshotMode::Region),
        (
            "window-new-symbolic",
            "Active Window",
            ScreenshotMode::ActiveWindow,
        ),
        (
            "camera-photo-symbolic",
            "Fullscreen",
            ScreenshotMode::Fullscreen,
        ),
    ] {
        let btn = iconic_menu_row(icon, label);
        let w = Rc::clone(worker);
        let p = pop.clone();
        btn.connect_clicked(move |_| {
            w.dispatch(WidgetId::Screenshot, WidgetAction::CaptureScreenshot(mode));
            p.popdown();
        });
        card.append(&btn);
    }
    inner.append(&card);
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
    let card = dash_card(3);
    for item in &t.items {
        let icon = item
            .icon_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("application-x-executable-symbolic");
        let label = if item.title.is_empty() {
            &item.service
        } else {
            &item.title
        };
        let btn = iconic_menu_row(icon, label);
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
        card.append(&btn);
    }
    inner.append(&card);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_file_size_scales_units() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2 KiB");
        assert_eq!(format_file_size(5 * 1_048_576), "5.0 MiB");
        assert_eq!(format_file_size(2 * 1_073_741_824), "2.0 GiB");
    }

    #[test]
    fn shorten_home_path_replaces_prefix() {
        if let Some(home) = dirs::home_dir() {
            assert_eq!(shorten_home_path(&home), "~");
            assert_eq!(shorten_home_path(&home.join("Downloads")), "~/Downloads");
        }
        assert_eq!(shorten_home_path(Path::new("/tmp/iskele")), "/tmp/iskele");
    }

    #[test]
    fn format_short_date_converts_epoch() {
        assert_eq!(format_short_date(0), "—");
        assert_eq!(format_short_date(1_735_689_600), "2025-01-01");
    }
}
