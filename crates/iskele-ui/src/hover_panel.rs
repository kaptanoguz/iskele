//! Interactive glass hover panels that sit flush above a dock icon.

use crate::hover_model::{
    AiFamily, ClassifyInput, HoverKind, PinnedKind, ai_family, classify_hover, format_decimal_size,
    media_snapshot_is_youtube_music, media_status_label, recent_projects,
    split_recent_folders_and_files, trash_biggest, trash_deleted_subtitle, trash_deleted_today,
    window_titles,
};
use crate::launcher::{launch_desktop_app, open_path_xdg, open_uri_xdg};
use crate::wallpaper::WallpaperGlassCache;
use crate::widget_worker::WidgetWorker;
use gdk4_x11::X11Surface;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use iskele_core::{
    DesktopApp, DockPosition, DockShell, GlassMode, MediaPlaybackStatus, MediaSnapshot, RecentFile,
    Rect, TrashService, WidgetAction, WidgetId, WidgetSnapshot, WindowId, WindowInfo,
};
use iskele_desktop::{FreedesktopTrash, StackOptions, StackSort, list_folder};
use iskele_x11::X11Shell;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

const PANEL_WIDTH: i32 = 332;
const PILL_WIDTH: i32 = 280;
const HOVER_OPEN_MS: u64 = 280;
const HOVER_CLOSE_MS: u64 = 180;
const FLARE_PX: i32 = 36;
const JOIN_OVERLAP_PX: i32 = 1;
const TOP_RADIUS: f64 = 16.0;
const REVEAL_STEP: f64 = 0.16;

thread_local! {
    static HOVER_PANEL_OPEN: Cell<bool> = const { Cell::new(false) };
    static HOVER_PANEL_HOST: RefCell<Option<HoverPanelHost>> = const { RefCell::new(None) };
    static HOVER_JOIN_SPAN: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static DOCK_REDRAW: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Screen-space horizontal span where the open panel joins the dock.
#[must_use]
pub fn hover_join_span() -> Option<(i32, i32)> {
    HOVER_JOIN_SPAN.with(Cell::get)
}

/// Slot id of the visible hover panel, if any.
#[must_use]
pub fn open_hover_slot() -> Option<String> {
    HOVER_PANEL_HOST.with(|host| {
        host.borrow()
            .as_ref()
            .and_then(|panel| panel.current_slot.borrow().clone())
    })
}

/// Rebuilds the open panel from a fresh dock anchor after a theme or opacity change.
pub fn refresh_open_hover_panel(anchor: HoverAnchor) {
    HOVER_PANEL_HOST.with(|host| {
        if let Some(panel) = host.borrow().as_ref()
            && panel.window.is_visible()
        {
            panel.glass_cache.borrow_mut().invalidate();
            panel.place(anchor);
        }
    });
}

/// Lets the dock repaint its border when the joined panel opens or closes.
pub fn set_dock_redraw(redraw: Rc<dyn Fn()>) {
    DOCK_REDRAW.with(|slot| {
        *slot.borrow_mut() = Some(redraw);
    });
}

fn set_hover_join_span(span: Option<(i32, i32)>) {
    let changed = HOVER_JOIN_SPAN.with(|cell| {
        let previous = cell.get();
        cell.set(span);
        previous != span
    });
    if changed {
        DOCK_REDRAW.with(|slot| {
            if let Some(redraw) = slot.borrow().as_ref() {
                redraw();
            }
        });
    }
}

/// Hides the hover panel immediately when the setting is turned off.
pub fn sync_hover_panel_enabled(enabled: bool) {
    if enabled {
        return;
    }
    HOVER_PANEL_HOST.with(|host| {
        if let Some(panel) = host.borrow().as_ref() {
            panel.hide_now();
        }
    });
}

/// Returns `true` while the dock hover panel is visible.
#[must_use]
pub fn hover_panel_is_open() -> bool {
    HOVER_PANEL_OPEN.with(Cell::get)
}

/// Screen-space placement for a hover panel joined to the dock pill.
#[derive(Debug, Clone, Copy)]
pub struct HoverAnchor {
    pub dock_rect: Rect,
    pub pill_top_y: i32,
    pub pill_left_x: i32,
    pub pill_right_x: i32,
    pub icon_center_x: i32,
    pub icon_center_y: i32,
    pub monitor: Rect,
    pub position: DockPosition,
    pub glass: HoverGlass,
}

/// Dock glass parameters copied onto the hover panel so both surfaces match.
#[derive(Debug, Clone, Copy)]
pub struct HoverGlass {
    pub mode: GlassMode,
    pub opacity: f64,
    pub blur_radius: u32,
    pub dock_bg: (f64, f64, f64),
    pub border: (f64, f64, f64, f64),
    pub border_width: f64,
    pub is_dark: bool,
    pub scale: i32,
}

/// Snapshot of dock state used to fill a hover panel.
#[derive(Clone)]
pub struct HoverFill {
    pub slot_id: String,
    pub label: String,
    pub icon_name: String,
    pub desktop_id: Option<String>,
    pub app: Option<DesktopApp>,
    pub windows: Vec<WindowInfo>,
    pub recent: Vec<RecentFile>,
    pub all_recent: Vec<RecentFile>,
    pub folder_path: Option<PathBuf>,
    pub group_ids: Vec<String>,
    pub pinned_kind: OwnedPinnedKind,
    pub media: Option<MediaSnapshot>,
}

/// Owned pinned kind for [`HoverFill`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedPinnedKind {
    App,
    RunningApp,
    FolderStack { label: String },
    AppGroup,
    Trash,
    ShowDesktop,
    Launcher,
    Expo,
    Separator,
}

impl OwnedPinnedKind {
    fn as_pinned(&self) -> PinnedKind<'_> {
        match self {
            Self::App => PinnedKind::App,
            Self::RunningApp => PinnedKind::RunningApp,
            Self::FolderStack { label } => PinnedKind::FolderStack { label },
            Self::AppGroup => PinnedKind::AppGroup,
            Self::Trash => PinnedKind::Trash,
            Self::ShowDesktop => PinnedKind::ShowDesktop,
            Self::Launcher => PinnedKind::Launcher,
            Self::Expo => PinnedKind::Expo,
            Self::Separator => PinnedKind::Separator,
        }
    }
}

/// Callbacks the hover panel needs from the dock shell.
#[derive(Clone)]
pub struct HoverPanelCallbacks {
    pub on_open_settings: Rc<dyn Fn()>,
    pub on_toggle_show_desktop: Rc<dyn Fn()>,
    pub on_launcher: Rc<dyn Fn()>,
    pub on_expo: Rc<dyn Fn()>,
}

/// Floating hover panel window.
#[derive(Clone)]
pub struct HoverPanelHost {
    window: gtk4::ApplicationWindow,
    shape: gtk4::DrawingArea,
    card: gtk4::Box,
    inner: gtk4::Box,
    shell: Rc<X11Shell>,
    worker: Rc<WidgetWorker>,
    callbacks: HoverPanelCallbacks,
    repo_apps: Rc<RefCell<Vec<DesktopApp>>>,
    pointer_inside: Rc<Cell<bool>>,
    current_slot: Rc<RefCell<Option<String>>>,
    pending_open: Rc<RefCell<Option<glib::SourceId>>>,
    pending_slot: Rc<RefCell<Option<String>>>,
    pending_close: Rc<RefCell<Option<glib::SourceId>>>,
    last_anchor: Rc<Cell<Option<HoverAnchor>>>,
    panel_rect: Rc<Cell<Rect>>,
    glass_cache: Rc<RefCell<WallpaperGlassCache>>,
    emptied_pill: Rc<Cell<bool>>,
    reveal: Rc<Cell<f64>>,
    reveal_source: Rc<RefCell<Option<glib::SourceId>>>,
}

impl HoverPanelHost {
    /// Creates a hidden hover panel attached to `app`.
    #[must_use]
    pub fn new(
        app: &gtk4::Application,
        shell: Rc<X11Shell>,
        worker: Rc<WidgetWorker>,
        callbacks: HoverPanelCallbacks,
    ) -> Self {
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("İskele Hover")
            .decorated(false)
            .resizable(false)
            .default_width(PANEL_WIDTH)
            .default_height(180)
            .build();
        window.add_css_class("iskele-window");
        window.add_css_class("iskele-hover-window");
        window.set_focusable(false);

        let shape = gtk4::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .build();
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();
        card.add_css_class("iskele-hover-panel");
        card.add_css_class("iskele-flyout");

        let inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .margin_top(12)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();
        card.append(&inner);

        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&shape));
        overlay.add_overlay(&card);
        window.set_child(Some(&overlay));

        let pointer_inside = Rc::new(Cell::new(false));
        let host = Self {
            window,
            shape: shape.clone(),
            card,
            inner,
            shell,
            worker,
            callbacks,
            repo_apps: Rc::new(RefCell::new(Vec::new())),
            pointer_inside: Rc::clone(&pointer_inside),
            current_slot: Rc::new(RefCell::new(None)),
            pending_open: Rc::new(RefCell::new(None)),
            pending_slot: Rc::new(RefCell::new(None)),
            pending_close: Rc::new(RefCell::new(None)),
            last_anchor: Rc::new(Cell::new(None)),
            panel_rect: Rc::new(Cell::new(Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            })),
            glass_cache: Rc::new(RefCell::new(WallpaperGlassCache::default())),
            emptied_pill: Rc::new(Cell::new(false)),
            reveal: Rc::new(Cell::new(1.0)),
            reveal_source: Rc::new(RefCell::new(None)),
        };
        let draw_host = host.clone();
        shape.set_draw_func(move |_area, cr, width, height| {
            let Some(anchor) = draw_host.last_anchor.get() else {
                return;
            };
            let rect = draw_host.panel_rect.get();
            let wallpaper = if anchor.glass.mode == GlassMode::Glass {
                // Sample a strip below the panel so the blur at the join matches the dock.
                let mut sample = rect;
                if anchor.position == DockPosition::Bottom {
                    sample.height = sample
                        .height
                        .saturating_add(anchor.glass.blur_radius.max(16));
                }
                draw_host.glass_cache.borrow_mut().pixbuf_for(
                    anchor.monitor,
                    sample,
                    anchor.glass.blur_radius.max(16),
                )
            } else {
                None
            };
            draw_joined_panel(cr, width, height, anchor, wallpaper.as_ref());
        });

        let motion = gtk4::EventControllerMotion::new();
        let enter_host = host.clone();
        motion.connect_enter(move |_, _, _| {
            enter_host.pointer_inside.set(true);
            enter_host.cancel_close();
        });
        let leave_host = host.clone();
        motion.connect_leave(move |_| {
            leave_host.pointer_inside.set(false);
            leave_host.schedule_close();
        });
        host.window.add_controller(motion);
        HOVER_PANEL_HOST.with(|slot| {
            *slot.borrow_mut() = Some(host.clone());
        });
        host
    }

    /// Updates the cached application catalog used by group panels.
    pub fn set_apps(&self, apps: Vec<DesktopApp>) {
        *self.repo_apps.borrow_mut() = apps;
    }

    /// True while the pointer is over the panel.
    #[must_use]
    pub fn pointer_inside(&self) -> bool {
        self.pointer_inside.get()
    }

    /// Currently displayed slot id, if any.
    #[must_use]
    pub fn current_slot(&self) -> Option<String> {
        self.current_slot.borrow().clone()
    }

    /// Schedules or immediately swaps the panel for `fill`.
    pub fn hover_slot(&self, fill: HoverFill, anchor: HoverAnchor) {
        self.cancel_close();
        self.last_anchor.set(Some(anchor));
        let already_open = self.window.is_visible();
        let same = self.current_slot.borrow().as_deref() == Some(fill.slot_id.as_str());
        if already_open && same && !self.emptied_pill.get() {
            self.place(anchor);
            return;
        }
        if already_open {
            self.present_fill(&fill, anchor);
            return;
        }
        if self.pending_open.borrow().is_some()
            && self.pending_slot.borrow().as_deref() == Some(fill.slot_id.as_str())
        {
            return;
        }
        self.cancel_open();
        *self.pending_slot.borrow_mut() = Some(fill.slot_id.clone());
        let host = self.clone();
        let fill_cell = Rc::new(RefCell::new(Some(fill)));
        let source =
            glib::timeout_add_local(std::time::Duration::from_millis(HOVER_OPEN_MS), move || {
                host.pending_open.borrow_mut().take();
                host.pending_slot.borrow_mut().take();
                if let Some(fill) = fill_cell.borrow_mut().take() {
                    host.present_fill(&fill, anchor);
                }
                glib::ControlFlow::Break
            });
        *self.pending_open.borrow_mut() = Some(source);
    }

    /// Starts a short close timer unless the pointer is still over the panel.
    pub fn schedule_close(&self) {
        self.cancel_open();
        if self.pointer_inside.get() {
            return;
        }
        if self.pending_close.borrow().is_some() {
            return;
        }
        let host = self.clone();
        let source = glib::timeout_add_local(
            std::time::Duration::from_millis(HOVER_CLOSE_MS),
            move || {
                host.pending_close.borrow_mut().take();
                if !host.pointer_inside.get() {
                    host.hide_now();
                }
                glib::ControlFlow::Break
            },
        );
        *self.pending_close.borrow_mut() = Some(source);
    }

    /// Hides the panel immediately.
    pub fn hide_now(&self) {
        self.cancel_open();
        self.cancel_close();
        self.emptied_pill.set(false);
        *self.current_slot.borrow_mut() = None;
        if let Some(id) = self.reveal_source.borrow_mut().take() {
            id.remove();
        }
        self.reveal.set(1.0);
        if self.window.is_visible() {
            self.window.set_visible(false);
        }
        HOVER_PANEL_OPEN.with(|flag| flag.set(false));
        set_hover_join_span(None);
    }

    /// Cancels a pending close, used when the pointer returns to the dock.
    pub fn cancel_close(&self) {
        if let Some(id) = self.pending_close.borrow_mut().take() {
            id.remove();
        }
    }

    fn cancel_open(&self) {
        if let Some(id) = self.pending_open.borrow_mut().take() {
            id.remove();
        }
        *self.pending_slot.borrow_mut() = None;
    }

    fn present_fill(&self, fill: &HoverFill, anchor: HoverAnchor) {
        self.emptied_pill.set(false);
        *self.current_slot.borrow_mut() = Some(fill.slot_id.clone());
        self.rebuild(fill);
        self.card.remove_css_class("iskele-hover-pill");
        self.start_reveal();
        self.window.set_default_size(PANEL_WIDTH, 120);
        self.window.present();
        HOVER_PANEL_OPEN.with(|flag| flag.set(true));
        self.place(anchor);
        let host = self.clone();
        glib::idle_add_local_once(move || {
            if let Some(anchor) = host.last_anchor.get() {
                host.place(anchor);
            }
        });
    }

    fn rebuild(&self, fill: &HoverFill) {
        while let Some(child) = self.inner.first_child() {
            self.inner.remove(&child);
        }
        let titles: Vec<&str> = window_titles(&fill.windows);
        let media_player = fill.media.as_ref().map(|snap| snap.player_name.as_str());
        let kind = classify_hover(ClassifyInput {
            pinned_kind: fill.pinned_kind.as_pinned(),
            desktop_id: fill.desktop_id.as_deref(),
            label: &fill.label,
            app: fill.app.as_ref(),
            wm_class: fill.windows.first().map(|window| window.wm_class.as_str()),
            window_titles: &titles,
            media_player,
        });
        let Some(kind) = kind else {
            return;
        };
        match kind {
            HoverKind::Trash => self.build_trash(),
            HoverKind::Files => self.build_files(fill),
            HoverKind::Settings => self.build_settings(fill),
            HoverKind::Terminal => self.build_terminal(fill),
            HoverKind::Browser => self.build_browser(fill),
            HoverKind::Editor => self.build_editor(fill),
            HoverKind::Media => self.build_media(fill, false),
            HoverKind::YoutubeMusic => self.build_media(fill, true),
            HoverKind::AiAssistant => self.build_ai(fill),
            HoverKind::FolderStack => self.build_folder(fill),
            HoverKind::AppGroup => self.build_group(fill),
            HoverKind::Launcher => self.build_simple(
                fill,
                "Applications",
                "Open the application menu",
                Rc::clone(&self.callbacks.on_launcher),
            ),
            HoverKind::ShowDesktop => {}
            HoverKind::Expo => self.build_simple(
                fill,
                "Expo",
                "Open workspace overview",
                Rc::clone(&self.callbacks.on_expo),
            ),
            HoverKind::GenericApp => self.build_generic(fill),
        }
    }

    fn build_trash(&self) {
        let trash = FreedesktopTrash::default();
        let state = trash.state().unwrap_or_default();
        let items = trash.list_items().unwrap_or_default();
        let now = chrono::Local::now().timestamp();
        if state.is_empty || items.is_empty() {
            add_title(&self.inner, "Trash");
            add_muted(&self.inner, "Trash is empty");
            self.add_action_row("folder-open-symbolic", "Open Trash", || {
                let _ = open_uri_xdg("trash:///");
            });
            return;
        }

        let today = trash_deleted_today(&items, now, 4);
        if !today.is_empty() {
            add_heading(&self.inner, "Deleted today");
            for item in &today {
                self.add_trash_row(item, now, false);
            }
        }
        let exclude: Vec<&str> = today
            .iter()
            .map(|item| item.trashed_name.as_str())
            .collect();
        let biggest = trash_biggest(&items, &exclude, 4);
        if !biggest.is_empty() {
            add_heading(&self.inner, "Biggest");
            for item in &biggest {
                self.add_trash_row(item, now, true);
            }
        }

        let footer = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .build();
        let summary = gtk4::Button::builder()
            .label(format!(
                "{} items · {}",
                state.item_count,
                format_decimal_size(state.total_bytes)
            ))
            .hexpand(true)
            .build();
        summary.add_css_class("flat");
        summary.add_css_class("iskele-hover-summary");
        summary.connect_clicked(|_| {
            let _ = open_uri_xdg("trash:///");
        });
        let empty = gtk4::Button::with_label("Empty Trash");
        empty.add_css_class("destructive-action");
        empty.add_css_class("iskele-hover-empty");
        let host = self.clone();
        let freed = state.total_bytes;
        empty.connect_clicked(move |_| {
            let _ = FreedesktopTrash::default().empty_trash();
            host.show_emptied_pill(freed);
        });
        footer.append(&summary);
        footer.append(&empty);
        self.inner.append(&footer);
    }

    fn add_trash_row(&self, item: &iskele_desktop::TrashItem, now: i64, emphasize_size: bool) {
        let row = gtk4::Button::new();
        row.add_css_class("flat");
        row.add_css_class("iskele-hover-row");
        let box_ = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .build();
        let icon = gtk4::Image::from_icon_name(if item.is_dir {
            "folder"
        } else {
            "text-x-generic"
        });
        icon.set_pixel_size(22);
        let text = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .build();
        let name = gtk4::Label::builder()
            .label(&item.name)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::Middle)
            .build();
        let sub = gtk4::Label::builder()
            .label(trash_deleted_subtitle(item.deleted_epoch, now))
            .xalign(0.0)
            .build();
        sub.add_css_class("iskele-flyout-muted");
        text.append(&name);
        text.append(&sub);
        let size = gtk4::Label::new(Some(&format_decimal_size(item.size_bytes)));
        if emphasize_size {
            size.add_css_class("iskele-hover-size-hot");
        } else {
            size.add_css_class("iskele-flyout-muted");
        }
        box_.append(&icon);
        box_.append(&text);
        box_.append(&size);
        row.set_child(Some(&box_));
        let trashed = item.trashed_name.clone();
        let host = self.clone();
        row.connect_clicked(move |_| {
            let _ = FreedesktopTrash::default().restore_item(&trashed);
            while let Some(child) = host.inner.first_child() {
                host.inner.remove(&child);
            }
            host.build_trash();
            if let Some(anchor) = host.last_anchor.get() {
                host.place(anchor);
            }
        });
        self.inner.append(&row);
    }

    fn show_emptied_pill(&self, freed_bytes: u64) {
        while let Some(child) = self.inner.first_child() {
            self.inner.remove(&child);
        }
        self.emptied_pill.set(true);
        self.card.add_css_class("iskele-hover-pill");
        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk4::Align::Center)
            .build();
        let check = gtk4::Image::from_icon_name("emblem-ok-symbolic");
        check.set_pixel_size(16);
        check.add_css_class("iskele-hover-check");
        let label = gtk4::Label::new(Some(&format!(
            "{} freed · Trash is empty",
            format_decimal_size(freed_bytes)
        )));
        row.append(&check);
        row.append(&label);
        self.inner.append(&row);
        self.window.set_default_size(PILL_WIDTH, 44);
        if let Some(anchor) = self.last_anchor.get() {
            self.place(anchor);
        }
    }

    fn build_files(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, "Files");
        let (folders, files) = split_recent_folders_and_files(&fill.all_recent, 4, 5);
        if !folders.is_empty() {
            add_heading(&self.inner, "Recent folders");
            for folder in folders {
                self.add_path_row("folder", &folder.display_name, &folder.path);
            }
        }
        if !files.is_empty() {
            add_heading(&self.inner, "Recent files");
            for file in files {
                self.add_path_row("text-x-generic", &file.display_name, &file.path);
            }
        }
        if fill.all_recent.is_empty() {
            add_muted(&self.inner, "No recent files yet");
        }
        let app = fill.app.clone();
        self.add_action_row("system-file-manager-symbolic", "Open Files", move || {
            if let Some(app) = &app {
                let _ = launch_desktop_app(app);
            } else if let Some(home) = dirs::home_dir() {
                let _ = open_path_xdg(&home);
            }
        });
    }

    fn build_settings(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, &fill.label);
        let settings = Rc::clone(&self.callbacks.on_open_settings);
        self.add_action_row(
            "preferences-system-symbolic",
            "İskele Settings",
            move || {
                settings();
            },
        );
        for (label, args) in system_settings_shortcuts() {
            self.add_action_row("preferences-desktop-symbolic", label, move || {
                spawn_first(&args);
            });
        }
        self.add_open_app_row(fill);
    }

    fn build_terminal(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, &fill.label);
        self.add_open_app_row(fill);
        let dirs = recent_projects(&fill.recent, 5);
        if !dirs.is_empty() {
            add_heading(&self.inner, "Recent directories");
            for dir in dirs {
                self.add_path_row("folder", &path_label(&dir), &dir);
            }
        }
        self.add_windows(fill);
    }

    fn build_browser(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, &fill.label);
        self.add_windows(fill);
        if let Some(downloads) = dirs::download_dir() {
            let mut entries = list_folder(
                &downloads,
                StackOptions::new(false, false, StackSort::Modified),
            )
            .unwrap_or_default();
            entries.truncate(5);
            if !entries.is_empty() {
                add_heading(&self.inner, "Recent downloads");
                for entry in entries {
                    self.add_path_row(
                        entry.icon_name.as_deref().unwrap_or("text-x-generic"),
                        &entry.name,
                        &entry.path,
                    );
                }
            }
        }
        self.add_open_app_row(fill);
    }

    fn build_editor(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, &fill.label);
        let projects = recent_projects(&fill.recent, 4);
        if !projects.is_empty() {
            add_heading(&self.inner, "Recent projects");
            for project in projects {
                self.add_path_row("folder", &path_label(&project), &project);
            }
        }
        if !fill.recent.is_empty() {
            add_heading(&self.inner, "Recent files");
            for file in fill.recent.iter().take(5) {
                self.add_path_row("text-x-generic", &file.display_name, &file.path);
            }
        }
        self.add_windows(fill);
        self.add_open_app_row(fill);
    }

    fn build_media(&self, fill: &HoverFill, youtube_music: bool) {
        let snapshot = fill.media.clone().or_else(|| {
            self.worker
                .snapshot_map()
                .get(&WidgetId::Media)
                .and_then(|snap| match snap {
                    WidgetSnapshot::Media(media) => Some(media.clone()),
                    _ => None,
                })
        });
        let youtube = youtube_music
            || snapshot
                .as_ref()
                .is_some_and(media_snapshot_is_youtube_music);
        add_header(
            &self.inner,
            &fill.icon_name,
            if youtube {
                "YouTube Music"
            } else {
                fill.label.as_str()
            },
        );
        let Some(media) = snapshot else {
            add_muted(&self.inner, "No active media player");
            self.add_open_app_row(fill);
            return;
        };
        if youtube {
            add_muted(
                &self.inner,
                &format!(
                    "{} · {}",
                    media_status_label(media.status),
                    if media.player_name.is_empty() {
                        "YouTube Music"
                    } else {
                        media.player_name.as_str()
                    }
                ),
            );
        }
        if let Some(art) = &media.art_path
            && art.exists()
        {
            let pic = gtk4::Picture::for_file(&gtk4::gio::File::for_path(art));
            pic.set_size_request(
                if youtube { 220 } else { 180 },
                if youtube { 220 } else { 120 },
            );
            pic.set_can_shrink(true);
            self.inner.append(&pic);
        }
        add_title(
            &self.inner,
            if media.title.is_empty() {
                "Nothing playing"
            } else {
                &media.title
            },
        );
        let mut meta = media.artist.clone();
        if youtube && !media.album.is_empty() {
            if !meta.is_empty() {
                meta.push_str(" · ");
            }
            meta.push_str(&media.album);
        } else if !youtube && !media.player_name.is_empty() {
            if !meta.is_empty() {
                meta.push_str(" — ");
            }
            meta.push_str(&media.player_name);
        }
        if !meta.is_empty() {
            add_muted(&self.inner, &meta);
        }
        if media.duration_secs > 0 {
            add_muted(
                &self.inner,
                &format!(
                    "{} / {}",
                    format_clock(media.position_secs),
                    format_clock(media.duration_secs)
                ),
            );
        }
        self.add_media_controls(media.status);
        self.add_windows(fill);
    }

    fn add_media_controls(&self, status: MediaPlaybackStatus) {
        let controls = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .halign(gtk4::Align::Center)
            .spacing(10)
            .build();
        let prev = gtk4::Button::from_icon_name("media-skip-backward-symbolic");
        prev.add_css_class("iskele-menu-seg");
        let worker_prev = Rc::clone(&self.worker);
        prev.connect_clicked(move |_| {
            worker_prev.dispatch(WidgetId::Media, WidgetAction::MediaPrevious);
        });
        let play_icon = match status {
            MediaPlaybackStatus::Playing => "media-playback-pause-symbolic",
            MediaPlaybackStatus::Paused | MediaPlaybackStatus::Stopped => {
                "media-playback-start-symbolic"
            }
        };
        let play = gtk4::Button::from_icon_name(play_icon);
        play.add_css_class("iskele-menu-seg");
        let worker_play = Rc::clone(&self.worker);
        play.connect_clicked(move |_| {
            worker_play.dispatch(WidgetId::Media, WidgetAction::MediaPlayPause);
        });
        let next = gtk4::Button::from_icon_name("media-skip-forward-symbolic");
        next.add_css_class("iskele-menu-seg");
        let worker_next = Rc::clone(&self.worker);
        next.connect_clicked(move |_| {
            worker_next.dispatch(WidgetId::Media, WidgetAction::MediaNext);
        });
        controls.append(&prev);
        controls.append(&play);
        controls.append(&next);
        self.inner.append(&controls);
    }

    fn build_ai(&self, fill: &HoverFill) {
        let family = ai_family(
            fill.app.as_ref(),
            fill.desktop_id.as_deref().unwrap_or(""),
            &fill.label,
            fill.windows
                .first()
                .map_or("", |window| window.wm_class.as_str()),
        )
        .unwrap_or(AiFamily::GrokBot);
        add_header(&self.inner, &fill.icon_name, family.label());
        let running = if fill.windows.is_empty() {
            "Not running"
        } else {
            "Running"
        };
        add_muted(
            &self.inner,
            &format!("{running} · local windows and recent projects only"),
        );
        self.add_windows(fill);
        let projects = recent_projects(&fill.recent, 5);
        if projects.is_empty() {
            add_muted(&self.inner, "No local recent projects found");
        } else {
            add_heading(&self.inner, "Recent projects");
            for project in projects {
                self.add_path_row("folder", &path_label(&project), &project);
            }
        }
        if !fill.recent.is_empty() {
            add_heading(&self.inner, "Recent files");
            for file in fill.recent.iter().take(4) {
                self.add_path_row("text-x-generic", &file.display_name, &file.path);
            }
        }
        if fill.windows.is_empty() {
            self.add_open_app_row(fill);
        } else if let Some(window) = fill.windows.first() {
            let shell = Rc::clone(&self.shell);
            let id = window.id;
            self.add_action_row("focus-windows-symbolic", "Focus", move || {
                let _ = shell.focus_window(id);
            });
        }
    }

    fn build_folder(&self, fill: &HoverFill) {
        let label = match &fill.pinned_kind {
            OwnedPinnedKind::FolderStack { label } => label.as_str(),
            _ => fill.label.as_str(),
        };
        add_header(&self.inner, "folder", label);
        let Some(path) = fill.folder_path.as_ref() else {
            add_muted(&self.inner, "Folder unavailable");
            return;
        };
        let entries = list_folder(path, StackOptions::new(false, false, StackSort::Modified))
            .unwrap_or_default();
        add_muted(&self.inner, &format!("{} items", entries.len()));
        add_heading(&self.inner, "Recent");
        for entry in entries.iter().take(5) {
            self.add_path_row(
                entry.icon_name.as_deref().unwrap_or("text-x-generic"),
                &entry.name,
                &entry.path,
            );
        }
        let mut largest: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .cloned()
            .collect();
        largest.sort_by_key(|entry| std::cmp::Reverse(entry.size_bytes));
        if !largest.is_empty() {
            add_heading(&self.inner, "Largest");
            for entry in largest.into_iter().take(3) {
                self.add_path_row(
                    entry.icon_name.as_deref().unwrap_or("package-x-generic"),
                    &format!("{} · {}", entry.name, format_decimal_size(entry.size_bytes)),
                    &entry.path,
                );
            }
        }
        let open = path.clone();
        self.add_action_row("folder-open-symbolic", "Open folder", move || {
            let _ = open_path_xdg(&open);
        });
    }

    fn build_group(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, &fill.label);
        let apps = self.repo_apps.borrow();
        for id in &fill.group_ids {
            if let Some(app) = apps.iter().find(|app| app.desktop_id == *id) {
                let app_clone = app.clone();
                self.add_action_row(
                    app.icon.as_deref().unwrap_or("application-x-executable"),
                    &app.name,
                    move || {
                        let _ = launch_desktop_app(&app_clone);
                    },
                );
            }
        }
    }

    fn build_generic(&self, fill: &HoverFill) {
        add_header(&self.inner, &fill.icon_name, &fill.label);
        self.add_windows(fill);
        if !fill.recent.is_empty() {
            add_heading(&self.inner, "Recent files");
            for file in fill.recent.iter().take(5) {
                self.add_path_row("text-x-generic", &file.display_name, &file.path);
            }
        }
        self.add_open_app_row(fill);
    }

    fn build_simple(&self, fill: &HoverFill, title: &str, subtitle: &str, action: Rc<dyn Fn()>) {
        add_header(&self.inner, &fill.icon_name, title);
        add_muted(&self.inner, subtitle);
        self.add_action_row("media-playback-start-symbolic", title, move || action());
    }

    fn add_windows(&self, fill: &HoverFill) {
        if fill.windows.is_empty() {
            return;
        }
        add_heading(&self.inner, "Open windows");
        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .build();
        for window in fill.windows.iter().take(3) {
            row.append(&self.preview_card(window));
        }
        self.inner.append(&row);
    }

    fn preview_card(&self, window: &WindowInfo) -> gtk4::Button {
        let btn = gtk4::Button::new();
        btn.add_css_class("flat");
        btn.add_css_class("iskele-hover-preview");
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(4)
            .width_request(96)
            .build();
        if let Ok(preview) = self.shell.capture_preview(window.id, 96, 60)
            && preview.width > 0
            && preview.height > 0
        {
            let bytes = glib::Bytes::from_owned(preview.rgba);
            let stride = (preview.width as usize) * 4;
            let tex = gdk::MemoryTexture::new(
                i32::try_from(preview.width).unwrap_or(96),
                i32::try_from(preview.height).unwrap_or(60),
                gdk::MemoryFormat::R8g8b8a8,
                &bytes,
                stride,
            );
            let pic = gtk4::Picture::for_paintable(&tex);
            pic.set_size_request(96, 60);
            card.append(&pic);
        }
        let title = gtk4::Label::builder()
            .label(if window.title.is_empty() {
                window.wm_class.as_str()
            } else {
                window.title.as_str()
            })
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(12)
            .build();
        title.add_css_class("iskele-flyout-muted");
        card.append(&title);
        btn.set_child(Some(&card));
        let shell = Rc::clone(&self.shell);
        let id = window.id;
        btn.connect_clicked(move |_| {
            let _ = shell.focus_window(id);
        });
        btn
    }

    fn add_open_app_row(&self, fill: &HoverFill) {
        if let Some(app) = fill.app.clone() {
            let label = if fill.windows.is_empty() {
                "Open"
            } else {
                "New window"
            };
            self.add_action_row("window-new-symbolic", label, move || {
                let _ = launch_desktop_app(&app);
            });
        }
    }

    fn add_path_row(&self, icon_name: &str, label: &str, path: &Path) {
        let path = path.to_path_buf();
        self.add_action_row(icon_name, label, move || {
            let _ = open_path_xdg(&path);
        });
    }

    fn add_action_row(&self, icon_name: &str, label: &str, action: impl Fn() + 'static) {
        let btn = gtk4::Button::new();
        btn.add_css_class("flat");
        btn.add_css_class("iskele-menu-row");
        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .build();
        let icon = gtk4::Image::from_icon_name(icon_name);
        icon.set_pixel_size(16);
        let text = gtk4::Label::builder()
            .label(label)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        row.append(&icon);
        row.append(&text);
        btn.set_child(Some(&row));
        btn.connect_clicked(move |_| action());
        self.inner.append(&btn);
    }

    fn start_reveal(&self) {
        if let Some(id) = self.reveal_source.borrow_mut().take() {
            id.remove();
        }
        self.reveal.set(0.22);
        let host = self.clone();
        let source = glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            let next = (host.reveal.get() + REVEAL_STEP).min(1.0);
            host.reveal.set(next);
            if let Some(anchor) = host.last_anchor.get() {
                host.place(anchor);
            }
            if next >= 1.0 {
                host.reveal_source.borrow_mut().take();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        *self.reveal_source.borrow_mut() = Some(source);
    }

    fn place(&self, anchor: HoverAnchor) {
        self.last_anchor.set(Some(anchor));
        apply_join_margins(&self.card, anchor.position);
        let content_w = if self.emptied_pill.get() {
            PILL_WIDTH
        } else {
            PANEL_WIDTH
        };
        let (measure_w, _) = panel_window_size(content_w, 44, anchor.position);
        let (_, nat_h, _, _) = self.card.measure(gtk4::Orientation::Vertical, measure_w);
        let content_h = nat_h.max(44);
        let (full_w, full_h) = panel_window_size(content_w, content_h, anchor.position);
        let height = revealed_height(full_h, self.reveal.get(), anchor.position);
        self.window.set_default_size(full_w, height);
        self.shape.queue_draw();
        let Some(xid) = window_xid(&self.window) else {
            return;
        };
        // GTK sizes are logical pixels. X11 move/resize and the dock anchor
        // are physical pixels, so a scale-2 screen must place the doubled size.
        let rect = panel_screen_rect(anchor, full_w, height);
        self.panel_rect.set(rect);
        let _ = self.shell.move_resize_window(xid, rect);
        let _ = self.shell.raise_dock_window(xid);
        if anchor.position == DockPosition::Bottom {
            set_hover_join_span(Some((
                rect.x,
                rect.x + i32::try_from(rect.width).unwrap_or(full_w),
            )));
        } else {
            set_hover_join_span(None);
        }
        // Keep the dock icons hoverable. The joined silhouette still overlaps the
        // pill visually, but pointer input stays on the panel body above the dock.
        let _ = self
            .shell
            .set_input_rects(xid, &[panel_input_rect(anchor, rect)]);
    }
}

fn panel_input_rect(anchor: HoverAnchor, rect: Rect) -> Rect {
    match anchor.position {
        DockPosition::Bottom => {
            let height = (anchor.pill_top_y - rect.y).max(1);
            Rect {
                x: 0,
                y: 0,
                width: rect.width,
                height: u32::try_from(height).unwrap_or(1),
            }
        }
        DockPosition::Left => {
            let inset = JOIN_OVERLAP_PX.max(0);
            Rect {
                x: inset,
                y: 0,
                width: rect
                    .width
                    .saturating_sub(u32::try_from(inset).unwrap_or(0))
                    .max(1),
                height: rect.height,
            }
        }
        DockPosition::Right => {
            let inset = u32::try_from(JOIN_OVERLAP_PX.max(0)).unwrap_or(0);
            Rect {
                x: 0,
                y: 0,
                width: rect.width.saturating_sub(inset).max(1),
                height: rect.height,
            }
        }
    }
}

fn panel_window_size(content_w: i32, content_h: i32, position: DockPosition) -> (i32, i32) {
    match position {
        DockPosition::Bottom => (content_w + FLARE_PX * 2, content_h + FLARE_PX),
        DockPosition::Left | DockPosition::Right => {
            (content_w + FLARE_PX, content_h + FLARE_PX * 2)
        }
    }
}

fn revealed_height(full_h: i32, reveal: f64, position: DockPosition) -> i32 {
    if position != DockPosition::Bottom {
        return full_h;
    }
    let min_h = FLARE_PX + 28;
    let grown = (f64::from(full_h) * reveal.clamp(0.18, 1.0)).round() as i32;
    grown.clamp(min_h, full_h)
}

fn apply_join_margins(card: &gtk4::Box, position: DockPosition) {
    match position {
        DockPosition::Bottom => {
            card.set_margin_start(FLARE_PX);
            card.set_margin_end(FLARE_PX);
            card.set_margin_top(0);
            card.set_margin_bottom(FLARE_PX + 8);
        }
        DockPosition::Left => {
            card.set_margin_start(0);
            card.set_margin_end(FLARE_PX);
            card.set_margin_top(FLARE_PX);
            card.set_margin_bottom(FLARE_PX);
        }
        DockPosition::Right => {
            card.set_margin_start(FLARE_PX);
            card.set_margin_end(0);
            card.set_margin_top(FLARE_PX);
            card.set_margin_bottom(FLARE_PX);
        }
    }
}

fn panel_screen_rect(anchor: HoverAnchor, logical_w: i32, logical_h: i32) -> Rect {
    let scale = anchor.glass.scale.max(1);
    panel_rect(
        anchor,
        logical_w.saturating_mul(scale),
        logical_h.saturating_mul(scale),
    )
}

fn panel_rect(anchor: HoverAnchor, width: i32, height: i32) -> Rect {
    let (x, y) = match anchor.position {
        DockPosition::Bottom => {
            let min_x = anchor.pill_left_x.min(anchor.monitor.x + 8);
            let max_x = (anchor.pill_right_x - width).max(anchor.monitor.x + 8);
            let centered = anchor.icon_center_x - width / 2;
            let x = centered.clamp(min_x, max_x.max(min_x));
            // Flare feet land on the dock top edge. One pixel of overlap seals
            // the join without covering the icons.
            let y = anchor.pill_top_y - height + JOIN_OVERLAP_PX;
            (x, y.max(anchor.monitor.y))
        }
        DockPosition::Left => {
            let x = anchor.pill_right_x - JOIN_OVERLAP_PX;
            let y = (anchor.icon_center_y - height / 2)
                .clamp(anchor.monitor.y + 8, anchor.monitor.bottom() - height - 8);
            (x, y)
        }
        DockPosition::Right => {
            let x = anchor.pill_left_x - width + JOIN_OVERLAP_PX;
            let y = (anchor.icon_center_y - height / 2)
                .clamp(anchor.monitor.y + 8, anchor.monitor.bottom() - height - 8);
            (x.max(anchor.monitor.x), y)
        }
    };
    Rect {
        x,
        y,
        width: u32::try_from(width.max(1)).unwrap_or(1),
        height: u32::try_from(height.max(1)).unwrap_or(1),
    }
}

fn draw_joined_panel(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    anchor: HoverAnchor,
    wallpaper: Option<&gtk4::gdk_pixbuf::Pixbuf>,
) {
    let w = f64::from(width.max(1));
    let h = f64::from(height.max(1));
    let flare = f64::from(FLARE_PX);
    let glass = anchor.glass;
    joined_panel_path(cr, w, h, flare, TOP_RADIUS, anchor.position, true);
    cr.save().ok();
    cr.clip();
    paint_dock_glass(cr, w, h, glass, wallpaper);
    cr.restore().ok();

    joined_panel_path(cr, w, h, flare, TOP_RADIUS, anchor.position, false);
    let (br, bg, bb, ba) = glass.border;
    cr.set_source_rgba(br, bg, bb, ba);
    cr.set_line_width(glass.border_width);
    let _ = cr.stroke();

    if glass.mode == GlassMode::Glass {
        joined_panel_path(cr, w, h, flare, TOP_RADIUS, anchor.position, false);
        cr.set_source_rgba(1.0, 1.0, 1.0, if glass.is_dark { 0.26 } else { 0.72 });
        cr.set_line_width(1.0);
        let _ = cr.stroke();
    } else if glass.mode == GlassMode::SemiMatte {
        joined_panel_path(cr, w, h, flare, TOP_RADIUS, anchor.position, false);
        cr.set_source_rgba(1.0, 1.0, 1.0, if glass.is_dark { 0.10 } else { 0.35 });
        cr.set_line_width(0.8);
        let _ = cr.stroke();
    }
}

fn paint_dock_glass(
    cr: &gtk4::cairo::Context,
    width: f64,
    height: f64,
    glass: HoverGlass,
    wallpaper: Option<&gtk4::gdk_pixbuf::Pixbuf>,
) {
    let (r, g, b) = glass.dock_bg;
    let opacity = glass.opacity.clamp(0.0, 1.0);
    match glass.mode {
        GlassMode::Glass => {
            if let Some(pixbuf) = wallpaper {
                let scale = f64::from(glass.scale.max(1));
                cr.save().ok();
                cr.scale(1.0 / scale, 1.0 / scale);
                cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
                let _ = cr.paint();
                cr.restore().ok();
            }
            let tint_alpha = (opacity * 0.34).clamp(0.14, 0.44);
            cr.set_source_rgba(r, g, b, tint_alpha);
            let _ = cr.paint();
            // The dock highlight peaks on its top edge. Carry that same
            // highlight into the panel foot so the join does not go dark.
            let top = if glass.is_dark { 0.26 } else { 0.52 };
            let sheen = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, height);
            sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, top);
            sheen.add_color_stop_rgba(0.32, 1.0, 1.0, 1.0, 0.05);
            sheen.add_color_stop_rgba(0.78, 1.0, 1.0, 1.0, 0.04);
            sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, top);
            let _ = cr.set_source(&sheen);
            let _ = cr.paint();
        }
        GlassMode::SemiMatte => {
            let alpha = opacity.clamp(0.58, 0.86);
            cr.set_source_rgba(r, g, b, alpha);
            let _ = cr.paint();
            let top = if glass.is_dark { 0.11 } else { 0.26 };
            let satin = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, height);
            satin.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, top);
            satin.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, 0.0);
            satin.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, top);
            let _ = cr.set_source(&satin);
            let _ = cr.paint();
        }
        GlassMode::Matte => {
            cr.set_source_rgba(r, g, b, 1.0);
            let _ = cr.paint();
        }
    }
    let _ = width;
}

fn joined_panel_path(
    cr: &gtk4::cairo::Context,
    w: f64,
    h: f64,
    flare: f64,
    radius: f64,
    position: DockPosition,
    close_for_fill: bool,
) {
    let r = radius.min(w * 0.25).min(h * 0.35).max(4.0);
    match position {
        DockPosition::Bottom => {
            let left = flare;
            let right = w - flare;
            let join = h + 0.5;
            let body_bottom = (h - flare).max(r + 1.0);
            let cove = (join - body_bottom).max(4.0);
            cr.new_sub_path();
            cr.move_to(left + r, 0.5);
            cr.line_to(right - r, 0.5);
            cr.arc(right - r, r, r, -std::f64::consts::FRAC_PI_2, 0.0);
            cr.line_to(right, body_bottom);
            // Concave quarter-circle: the side sweeps out and lands on the dock top.
            cr.arc_negative(
                right + cove,
                body_bottom,
                cove,
                std::f64::consts::PI,
                std::f64::consts::FRAC_PI_2,
            );
            if close_for_fill {
                cr.line_to(0.5, join);
            } else {
                cr.move_to(0.5, join);
            }
            cr.arc_negative(
                left - cove,
                body_bottom,
                cove,
                std::f64::consts::FRAC_PI_2,
                0.0,
            );
            cr.line_to(left, r);
            cr.arc(
                left + r,
                r,
                r,
                std::f64::consts::PI,
                std::f64::consts::PI * 1.5,
            );
            if close_for_fill {
                cr.close_path();
            }
        }
        DockPosition::Left => {
            let top = flare;
            let bottom = h - flare;
            let join = w - 0.6;
            cr.new_sub_path();
            cr.move_to(r, top);
            cr.line_to(join - flare, top);
            cr.curve_to(
                join - flare * 0.28,
                top,
                join,
                top - flare * 0.28,
                join,
                0.6,
            );
            if close_for_fill {
                cr.line_to(join, h - 0.6);
            } else {
                cr.move_to(join, h - 0.6);
            }
            cr.curve_to(
                join,
                bottom + flare * 0.28,
                join - flare * 0.28,
                bottom,
                join - flare,
                bottom,
            );
            cr.line_to(r, bottom);
            cr.arc(
                r,
                bottom - r,
                r,
                std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI,
            );
            cr.line_to(0.6, top + r);
            cr.arc(
                r,
                top + r,
                r,
                std::f64::consts::PI,
                std::f64::consts::PI * 1.5,
            );
            if close_for_fill {
                cr.close_path();
            }
        }
        DockPosition::Right => {
            let top = flare;
            let bottom = h - flare;
            cr.new_sub_path();
            cr.move_to(w - r, top);
            cr.line_to(flare, top);
            cr.curve_to(flare * 0.28, top, 0.6, top - flare * 0.28, 0.6, 0.6);
            if close_for_fill {
                cr.line_to(0.6, h - 0.6);
            } else {
                cr.move_to(0.6, h - 0.6);
            }
            cr.curve_to(
                0.6,
                bottom + flare * 0.28,
                flare * 0.28,
                bottom,
                flare,
                bottom,
            );
            cr.line_to(w - r, bottom);
            cr.arc(w - r, bottom - r, r, 0.0, std::f64::consts::FRAC_PI_2);
            cr.line_to(w - 0.6, top + r);
            cr.arc(w - r, top + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
            if close_for_fill {
                cr.close_path();
            }
        }
    }
}

fn window_xid(win: &gtk4::ApplicationWindow) -> Option<WindowId> {
    let surface = win.surface()?;
    let x11 = surface.downcast::<X11Surface>().ok()?;
    u32::try_from(x11.xid()).ok().map(WindowId)
}

fn add_header(box_: &gtk4::Box, icon_name: &str, title: &str) {
    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let icon = gtk4::Image::from_icon_name(icon_name);
    icon.set_pixel_size(22);
    let label = gtk4::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .build();
    label.add_css_class("iskele-flyout-title");
    row.append(&icon);
    row.append(&label);
    box_.append(&row);
}

fn add_title(box_: &gtk4::Box, text: &str) {
    let label = gtk4::Label::builder().label(text).xalign(0.0).build();
    label.add_css_class("iskele-flyout-title");
    box_.append(&label);
}

fn add_heading(box_: &gtk4::Box, text: &str) {
    let label = gtk4::Label::builder().label(text).xalign(0.0).build();
    label.add_css_class("iskele-dash-heading");
    box_.append(&label);
}

fn add_muted(box_: &gtk4::Box, text: &str) {
    let label = gtk4::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .build();
    label.add_css_class("iskele-flyout-muted");
    box_.append(&label);
}

fn format_clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn path_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn system_settings_shortcuts() -> Vec<(&'static str, Vec<Vec<String>>)> {
    vec![
        (
            "Displays",
            vec![
                vec!["cinnamon-settings".into(), "display".into()],
                vec!["xfce4-display-settings".into()],
                vec!["gnome-control-center".into(), "display".into()],
            ],
        ),
        (
            "Network",
            vec![
                vec!["cinnamon-settings".into(), "network".into()],
                vec!["nm-connection-editor".into()],
                vec!["gnome-control-center".into(), "network".into()],
            ],
        ),
        (
            "Sound",
            vec![
                vec!["cinnamon-settings".into(), "sound".into()],
                vec!["xfce4-mixer".into()],
                vec!["gnome-control-center".into(), "sound".into()],
            ],
        ),
        (
            "System Settings",
            vec![
                vec!["cinnamon-settings".into()],
                vec!["xfce4-settings-manager".into()],
                vec!["gnome-control-center".into()],
            ],
        ),
    ]
}

fn spawn_first(candidates: &[Vec<String>]) {
    for argv in candidates {
        let Some((prog, args)) = argv.split_first() else {
            continue;
        };
        if Command::new(prog)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor() -> HoverAnchor {
        HoverAnchor {
            dock_rect: Rect {
                x: 100,
                y: 900,
                width: 800,
                height: 80,
            },
            pill_top_y: 920,
            pill_left_x: 120,
            pill_right_x: 880,
            icon_center_x: 500,
            icon_center_y: 950,
            monitor: Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            position: DockPosition::Bottom,
            glass: HoverGlass {
                mode: GlassMode::Glass,
                opacity: 0.78,
                blur_radius: 24,
                dock_bg: (0.08, 0.10, 0.14),
                border: (1.0, 1.0, 1.0, 0.22),
                border_width: 1.0,
                is_dark: true,
                scale: 1,
            },
        }
    }

    #[test]
    fn joined_panel_lands_on_the_dock_top() {
        let anchor = anchor();
        let (width, height) = panel_window_size(PANEL_WIDTH, 180, DockPosition::Bottom);
        assert_eq!(width, PANEL_WIDTH + FLARE_PX * 2);
        assert_eq!(height, 180 + FLARE_PX);
        let rect = panel_screen_rect(anchor, width, height);
        assert_eq!(
            rect.y + i32::try_from(rect.height).unwrap(),
            anchor.pill_top_y + JOIN_OVERLAP_PX
        );
        assert!(rect.x < 500 && rect.x + width > 500);
    }

    #[test]
    fn scaled_panel_uses_physical_pixels_and_stays_above_the_dock() {
        let mut anchor = anchor();
        anchor.glass.scale = 2;
        anchor.pill_top_y = 1524;
        anchor.pill_left_x = 200;
        anchor.pill_right_x = 2200;
        anchor.icon_center_x = 900;
        anchor.monitor = Rect {
            x: 0,
            y: 0,
            width: 2520,
            height: 1680,
        };
        let (logical_w, logical_h) = panel_window_size(PANEL_WIDTH, 400, DockPosition::Bottom);
        let rect = panel_screen_rect(anchor, logical_w, logical_h);
        assert_eq!(rect.width, u32::try_from(logical_w * 2).unwrap());
        assert_eq!(rect.height, u32::try_from(logical_h * 2).unwrap());
        assert_eq!(
            rect.y + i32::try_from(rect.height).unwrap(),
            anchor.pill_top_y + JOIN_OVERLAP_PX
        );
        assert!(rect.y + i32::try_from(rect.height).unwrap() < 1680);
    }

    #[test]
    fn panel_input_stops_above_the_dock_icons() {
        let anchor = anchor();
        let rect = panel_screen_rect(anchor, 368, 270);
        let input = panel_input_rect(anchor, rect);
        assert_eq!(input.y, 0);
        assert_eq!(
            i32::try_from(input.height).unwrap_or(0),
            anchor.pill_top_y - rect.y
        );
        assert!(rect.y + i32::try_from(input.height).unwrap_or(0) <= anchor.pill_top_y);
    }

    #[test]
    fn reveal_grows_up_from_the_dock() {
        let full = 200;
        let start = revealed_height(full, 0.22, DockPosition::Bottom);
        let end = revealed_height(full, 1.0, DockPosition::Bottom);
        assert!(start < end);
        assert_eq!(end, full);
    }
}
