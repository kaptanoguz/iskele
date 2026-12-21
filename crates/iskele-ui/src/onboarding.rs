//! First-launch setup wizard for choosing surface style (Glass / Semi-Matte / Matte),
//! theme, pinned dock items, and CoolDock-style modular non-AI widgets.

use gtk4::cairo;
use gtk4::prelude::*;
use iskele_core::{
    DesktopApp, DesktopRepository, DockPosition, FolderStackViewMode, GlassMode, HideMode,
    IskeleConfig, PinnedItem, ThemeDefinition, ThemeProvider, WidgetId, WidgetPlacement,
};
use iskele_desktop::LocalDesktopRepository;
use iskele_theme::DefaultThemeProvider;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// One-click widget preset bundles shown in Step 3 of the setup wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetPreset {
    Minimal,
    Studio,
    Productivity,
    System,
}

/// Returns widget placements matching `preset` (strictly non-AI built-in widgets).
pub fn preset_widgets(preset: WidgetPreset) -> Vec<WidgetPlacement> {
    let items: &[(WidgetId, bool)] = match preset {
        WidgetPreset::Minimal => &[(WidgetId::QuickSettings, false), (WidgetId::Clock, false)],
        WidgetPreset::Studio => &[
            (WidgetId::Media, false),
            (WidgetId::SystemStats, true),
            (WidgetId::DayProgress, false),
            (WidgetId::QuickSettings, false),
            (WidgetId::Screenshot, false),
            (WidgetId::Clock, false),
        ],
        WidgetPreset::Productivity => &[
            (WidgetId::Media, true),
            (WidgetId::Focus, false),
            (WidgetId::Stopwatch, false),
            (WidgetId::DayProgress, false),
            (WidgetId::Weather, false),
            (WidgetId::Clock, false),
        ],
        WidgetPreset::System => &[
            (WidgetId::SystemStats, false),
            (WidgetId::NetSpeed, false),
            (WidgetId::Battery, false),
            (WidgetId::Storage, false),
            (WidgetId::Audio, false),
            (WidgetId::QuickSettings, false),
            (WidgetId::Clock, false),
        ],
    };
    items
        .iter()
        .map(|&(id, compact)| WidgetPlacement {
            id,
            enabled: true,
            compact,
            settings: serde_json::Value::Object(serde_json::Map::new()),
        })
        .collect()
}

/// User selections gathered across the 3 steps of the setup wizard.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct WizardSelection {
    pub glass_mode: GlassMode,
    pub theme_id: String,
    pub position: DockPosition,
    pub hide_mode: HideMode,
    pub magnification_enabled: bool,
    pub include_launcher: bool,
    pub include_show_desktop: bool,
    pub include_trash: bool,
    pub include_downloads_stack: bool,
    pub include_expo: bool,
    pub selected_app_ids: Vec<String>,
    pub enabled_widgets: Vec<WidgetId>,
    pub compact_overrides: Vec<WidgetId>,
    pub enable_top_strip: bool,
}

impl WizardSelection {
    /// Seeds a wizard selection from an existing configuration and default Studio widgets.
    pub fn from_config(cfg: &IskeleConfig) -> Self {
        let mut include_launcher = false;
        let mut include_show_desktop = false;
        let mut include_trash = false;
        let mut include_downloads_stack = false;
        let mut include_expo = false;
        let mut selected_app_ids = Vec::new();

        for item in &cfg.pinned_items {
            match item {
                PinnedItem::Launcher => include_launcher = true,
                PinnedItem::ShowDesktop => include_show_desktop = true,
                PinnedItem::Trash => include_trash = true,
                PinnedItem::FolderStack { .. } => include_downloads_stack = true,
                PinnedItem::Expo => include_expo = true,
                PinnedItem::App { desktop_id } => selected_app_ids.push(desktop_id.clone()),
                PinnedItem::Separator | PinnedItem::AppGroup { .. } => {}
            }
        }

        if !cfg.onboarding_completed && selected_app_ids.is_empty() {
            include_launcher = true;
            include_show_desktop = true;
            include_trash = true;
            include_downloads_stack = true;
        }

        let (enabled_widgets, compact_overrides) = if cfg.onboarding_completed {
            (
                cfg.dock_widgets
                    .iter()
                    .filter(|w| w.enabled)
                    .map(|w| w.id)
                    .collect(),
                cfg.dock_widgets
                    .iter()
                    .filter(|w| w.compact)
                    .map(|w| w.id)
                    .collect(),
            )
        } else {
            let studio = preset_widgets(WidgetPreset::Studio);
            (
                studio.iter().map(|w| w.id).collect(),
                studio.iter().filter(|w| w.compact).map(|w| w.id).collect(),
            )
        };

        Self {
            glass_mode: cfg.appearance.glass_mode,
            theme_id: cfg.appearance.theme_id.clone(),
            position: cfg.position,
            hide_mode: cfg.hide_mode,
            magnification_enabled: cfg.magnification.enabled,
            include_launcher,
            include_show_desktop,
            include_trash,
            include_downloads_stack,
            include_expo,
            selected_app_ids,
            enabled_widgets,
            compact_overrides,
            enable_top_strip: cfg.top_strip.enabled,
        }
    }
}

/// Applies `sel` onto `base`, setting `onboarding_completed = true` and constructing
/// ordered `pinned_items` and `dock_widgets`.
pub fn build_config_from_selection(base: &IskeleConfig, sel: &WizardSelection) -> IskeleConfig {
    let mut cfg = base.clone();
    cfg.onboarding_completed = true;
    cfg.position = sel.position;
    cfg.hide_mode = sel.hide_mode;
    cfg.magnification.enabled = sel.magnification_enabled;
    cfg.appearance.glass_mode = sel.glass_mode;
    cfg.appearance.theme_id.clone_from(&sel.theme_id);
    cfg.top_strip.enabled = sel.enable_top_strip;

    let mut pinned = Vec::new();
    if sel.include_launcher {
        pinned.push(PinnedItem::Launcher);
    }
    for id in &sel.selected_app_ids {
        if !pinned
            .iter()
            .any(|p| matches!(p, PinnedItem::App { desktop_id } if desktop_id == id))
        {
            pinned.push(PinnedItem::App {
                desktop_id: id.clone(),
            });
        }
    }
    if sel.include_downloads_stack
        || sel.include_show_desktop
        || sel.include_trash
        || sel.include_expo
    {
        if !pinned.is_empty() {
            pinned.push(PinnedItem::Separator);
        }
        if sel.include_downloads_stack
            && let Some(downloads) = dirs::download_dir().or_else(dirs::home_dir)
        {
            pinned.push(PinnedItem::FolderStack {
                path: downloads,
                label: "Downloads".to_owned(),
                view_mode: FolderStackViewMode::Grid,
            });
        }
        if sel.include_expo {
            pinned.push(PinnedItem::Expo);
        }
        if sel.include_show_desktop {
            pinned.push(PinnedItem::ShowDesktop);
        }
        if sel.include_trash {
            pinned.push(PinnedItem::Trash);
        }
    }
    cfg.pinned_items = pinned;

    // Preserve canonical CoolDock card order while honoring user selections.
    let mut placements = Vec::new();
    for id in WIDGET_CATALOG_ORDER {
        if sel.enabled_widgets.contains(id) {
            placements.push(WidgetPlacement {
                id: *id,
                enabled: true,
                compact: sel.compact_overrides.contains(id),
                settings: serde_json::Value::Object(serde_json::Map::new()),
            });
        }
    }
    cfg.dock_widgets = placements;
    cfg
}

const WIDGET_CATALOG_ORDER: &[WidgetId] = &[
    WidgetId::Media,
    WidgetId::SystemStats,
    WidgetId::NetSpeed,
    WidgetId::DayProgress,
    WidgetId::Focus,
    WidgetId::Stopwatch,
    WidgetId::Countdown,
    WidgetId::Weather,
    WidgetId::Battery,
    WidgetId::BluetoothBattery,
    WidgetId::Storage,
    WidgetId::Audio,
    WidgetId::QuickSettings,
    WidgetId::KeyboardLayout,
    WidgetId::Screenshot,
    WidgetId::Tray,
    WidgetId::Clock,
];

/// Detects up to 10 popular starter desktop applications installed on the machine.
pub fn detect_starter_apps(repo: &LocalDesktopRepository) -> Vec<DesktopApp> {
    let preferred = [
        "firefox",
        "chromium",
        "google-chrome",
        "brave",
        "nemo",
        "org.gnome.Terminal",
        "gnome-terminal",
        "code",
        "cinnamon-settings",
        "libreoffice-writer",
        "gnome-calculator",
        "spotify",
        "rhythmbox",
        "celluloid",
        "gimp",
    ];
    let all = repo.apps();
    let mut picked: Vec<DesktopApp> = Vec::new();

    for key in preferred {
        if picked.len() >= 10 {
            break;
        }
        let key_lc = key.to_ascii_lowercase();
        if let Some(app) = all.iter().find(|a| {
            !a.no_display
                && a.desktop_id.to_ascii_lowercase().contains(&key_lc)
                && !picked.iter().any(|p| p.desktop_id == a.desktop_id)
        }) {
            picked.push(app.clone());
        }
    }
    if picked.len() < 8 {
        for app in all {
            if picked.len() >= 10 {
                break;
            }
            if !app.no_display && !picked.iter().any(|p| p.desktop_id == app.desktop_id) {
                picked.push(app.clone());
            }
        }
    }
    picked
}

/// Builds the 3-step GTK 4.14 first-launch setup wizard window.
pub fn build_onboarding_window(
    app: &gtk4::Application,
    initial_config: IskeleConfig,
    on_complete: Box<dyn Fn(IskeleConfig) + 'static>,
) -> gtk4::ApplicationWindow {
    let mut repo = LocalDesktopRepository::default();
    let _ = repo.refresh();
    let starter_apps = detect_starter_apps(&repo);

    let mut initial_sel = WizardSelection::from_config(&initial_config);
    if !initial_config.onboarding_completed && initial_sel.selected_app_ids.is_empty() {
        for a in starter_apps.iter().take(5) {
            initial_sel.selected_app_ids.push(a.desktop_id.clone());
        }
    }

    let sel = Rc::new(RefCell::new(initial_sel));
    let base_cfg = Rc::new(initial_config);
    let themes = DefaultThemeProvider.builtin_themes();
    let on_complete = Rc::new(on_complete);

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("Welcome to İskele — Setup")
        .default_width(800)
        .default_height(640)
        .resizable(true)
        .build();
    window.set_titlebar(Some(&gtk4::HeaderBar::new()));

    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(14)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(22)
        .margin_end(22)
        .build();

    // Header title + step pills
    let header_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .build();
    let title = gtk4::Label::builder()
        .label("Set up İskele")
        .xalign(0.0)
        .hexpand(true)
        .build();
    title.add_css_class("title-2");
    header_box.append(&title);

    let pill1 = step_pill("1. Surface & Theme", true);
    let pill2 = step_pill("2. Apps & Items", false);
    let pill3 = step_pill("3. Live Widgets", false);
    header_box.append(&pill1);
    header_box.append(&pill2);
    header_box.append(&pill3);
    root.append(&header_box);

    let stack = gtk4::Stack::builder()
        .transition_type(gtk4::StackTransitionType::SlideLeftRight)
        .transition_duration(200)
        .hexpand(true)
        .vexpand(true)
        .build();

    let step1 = build_step_appearance(&sel, &themes);
    let step2 = build_step_items(&sel, &starter_apps);
    let step3 = build_step_widgets(&sel);

    stack.add_named(&step1, Some("appearance"));
    stack.add_named(&step2, Some("items"));
    stack.add_named(&step3, Some("widgets"));
    root.append(&stack);

    root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    // Footer buttons
    let footer = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .build();

    let skip_btn = gtk4::Button::with_label("Skip (Use Defaults)");
    skip_btn.add_css_class("flat");
    let back_btn = gtk4::Button::with_label("← Back");
    back_btn.set_visible(false);
    let next_btn = gtk4::Button::with_label("Next →");
    next_btn.add_css_class("suggested-action");

    let spacer = gtk4::Box::builder().hexpand(true).build();
    footer.append(&skip_btn);
    footer.append(&spacer);
    footer.append(&back_btn);
    footer.append(&next_btn);
    root.append(&footer);

    let current_step = Rc::new(RefCell::new(0_u8));
    let sync_nav = {
        let stack = stack.clone();
        let back_btn = back_btn.clone();
        let next_btn = next_btn.clone();
        let pill1 = pill1.clone();
        let pill2 = pill2.clone();
        let pill3 = pill3.clone();
        move |idx: u8| {
            let name = match idx {
                0 => "appearance",
                1 => "items",
                _ => "widgets",
            };
            stack.set_visible_child_name(name);
            back_btn.set_visible(idx > 0);
            next_btn.set_label(if idx >= 2 {
                "Finish & Launch İskele"
            } else {
                "Next →"
            });
            set_active_pill(&pill1, idx == 0);
            set_active_pill(&pill2, idx == 1);
            set_active_pill(&pill3, idx == 2);
        }
    };

    let cs_back = Rc::clone(&current_step);
    let sn_back = sync_nav.clone();
    back_btn.connect_clicked(move |_| {
        let mut s = cs_back.borrow_mut();
        if *s > 0 {
            *s -= 1;
            sn_back(*s);
        }
    });

    let cs_next = Rc::clone(&current_step);
    let sn_next = sync_nav;
    let sel_finish = Rc::clone(&sel);
    let base_finish = Rc::clone(&base_cfg);
    let cb_finish = Rc::clone(&on_complete);
    let win_finish = window.clone();
    next_btn.connect_clicked(move |_| {
        let idx = *cs_next.borrow();
        if idx < 2 {
            let next = idx + 1;
            *cs_next.borrow_mut() = next;
            sn_next(next);
        } else {
            let cfg = build_config_from_selection(&base_finish, &sel_finish.borrow());
            cb_finish(cfg);
            win_finish.close();
        }
    });

    let base_skip = Rc::clone(&base_cfg);
    let cb_skip = Rc::clone(&on_complete);
    let win_skip = window.clone();
    skip_btn.connect_clicked(move |_| {
        let mut cfg = (*base_skip).clone();
        cfg.onboarding_completed = true;
        cb_skip(cfg);
        win_skip.close();
    });

    window.set_child(Some(&root));
    window
}

fn step_pill(text: &str, active: bool) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(text));
    lbl.add_css_class("iskele-step-pill");
    if active {
        lbl.add_css_class("iskele-step-pill-active");
    }
    lbl
}

fn set_active_pill(pill: &gtk4::Label, active: bool) {
    if active {
        pill.add_css_class("iskele-step-pill-active");
    } else {
        pill.remove_css_class("iskele-step-pill-active");
    }
}

fn build_step_appearance(
    sel: &Rc<RefCell<WizardSelection>>,
    themes: &[ThemeDefinition],
) -> gtk4::Box {
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .build();

    let intro = gtk4::Label::builder()
        .label("Choose how İskele looks on your Cinnamon desktop — liquid glass, translucent semi-matte, or solid matte.")
        .xalign(0.0)
        .wrap(true)
        .build();
    intro.add_css_class("dim-label");
    page.append(&intro);

    // 3 surface style visual preview cards
    let surface_lbl = section_label("Surface Style");
    page.append(&surface_lbl);

    let cards_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .homogeneous(true)
        .build();

    let surface_btns: Rc<RefCell<Vec<(GlassMode, gtk4::Button)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mode_specs = [
        (
            GlassMode::Glass,
            "Glass",
            "Blurred wallpaper & specular rim",
        ),
        (
            GlassMode::SemiMatte,
            "Semi-Matte",
            "Balanced satin translucent finish",
        ),
        (GlassMode::Matte, "Matte", "Solid opaque high-contrast dock"),
    ];

    for (mode, name, desc) in mode_specs {
        let btn = gtk4::Button::new();
        btn.add_css_class("iskele-wizard-card");
        if sel.borrow().glass_mode == mode {
            btn.add_css_class("iskele-wizard-card-selected");
        }

        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .build();

        let thumb = gtk4::DrawingArea::builder()
            .content_width(196)
            .content_height(78)
            .build();
        thumb.set_draw_func(move |_da, cr, w, h| {
            draw_surface_thumbnail(cr, f64::from(w), f64::from(h), mode);
        });
        col.append(&thumb);

        let name_lbl = gtk4::Label::builder().label(name).xalign(0.0).build();
        name_lbl.add_css_class("heading");
        let desc_lbl = gtk4::Label::builder()
            .label(desc)
            .xalign(0.0)
            .wrap(true)
            .build();
        desc_lbl.add_css_class("dim-label");
        desc_lbl.add_css_class("caption");
        col.append(&name_lbl);
        col.append(&desc_lbl);

        btn.set_child(Some(&col));
        cards_row.append(&btn);
        surface_btns.borrow_mut().push((mode, btn));
    }

    for (mode, btn) in surface_btns.borrow().iter() {
        let mode_copy = *mode;
        let sel_c = Rc::clone(sel);
        let all_btns = Rc::clone(&surface_btns);
        btn.connect_clicked(move |_| {
            sel_c.borrow_mut().glass_mode = mode_copy;
            for (m, b) in all_btns.borrow().iter() {
                if *m == mode_copy {
                    b.add_css_class("iskele-wizard-card-selected");
                } else {
                    b.remove_css_class("iskele-wizard-card-selected");
                }
            }
        });
    }
    page.append(&cards_row);

    // Theme selector grid
    page.append(&section_label("Color Theme"));
    let theme_flow = gtk4::FlowBox::builder()
        .max_children_per_line(3)
        .min_children_per_line(3)
        .column_spacing(10)
        .row_spacing(10)
        .selection_mode(gtk4::SelectionMode::None)
        .build();
    let theme_btns: Rc<RefCell<Vec<(String, gtk4::Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for theme in themes {
        let btn = gtk4::Button::new();
        btn.add_css_class("iskele-wizard-card");
        if sel.borrow().theme_id == theme.id {
            btn.add_css_class("iskele-wizard-card-selected");
        }
        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .build();
        let bg_hex = theme.palette.dock_bg.clone();
        let accent_hex = theme.palette.accent.clone();
        let swatch = gtk4::DrawingArea::builder()
            .content_width(24)
            .content_height(24)
            .build();
        swatch.set_draw_func(move |_da, cr, w, h| {
            let cx = f64::from(w) * 0.5;
            let cy = f64::from(h) * 0.5;
            let (r, g, b) = parse_rgb(&bg_hex).unwrap_or((0.1, 0.12, 0.16));
            cr.set_source_rgb(r, g, b);
            cr.arc(cx, cy, 10.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            let (ar, ag, ab) = parse_rgb(&accent_hex).unwrap_or((0.3, 0.64, 1.0));
            cr.set_source_rgb(ar, ag, ab);
            cr.arc(cx + 3.0, cy + 3.0, 4.5, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        });
        let name_lbl = gtk4::Label::new(Some(&theme.name));
        row.append(&swatch);
        row.append(&name_lbl);
        btn.set_child(Some(&row));
        theme_flow.insert(&btn, -1);
        theme_btns.borrow_mut().push((theme.id.clone(), btn));
    }

    for (tid, btn) in theme_btns.borrow().iter() {
        let tid_copy = tid.clone();
        let sel_c = Rc::clone(sel);
        let all_btns = Rc::clone(&theme_btns);
        btn.connect_clicked(move |_| {
            sel_c.borrow_mut().theme_id.clone_from(&tid_copy);
            for (id, b) in all_btns.borrow().iter() {
                if id == &tid_copy {
                    b.add_css_class("iskele-wizard-card-selected");
                } else {
                    b.remove_css_class("iskele-wizard-card-selected");
                }
            }
        });
    }
    page.append(&theme_flow);

    // Behavior strip
    let behavior_card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(16)
        .build();
    behavior_card.add_css_class("iskele-wizard-section");

    let pos_dd = gtk4::DropDown::from_strings(&["Bottom", "Left", "Right"]);
    pos_dd.set_selected(match sel.borrow().position {
        DockPosition::Bottom => 0,
        DockPosition::Left => 1,
        DockPosition::Right => 2,
    });
    let sel_pos = Rc::clone(sel);
    pos_dd.connect_selected_notify(move |dd| {
        sel_pos.borrow_mut().position = match dd.selected() {
            1 => DockPosition::Left,
            2 => DockPosition::Right,
            _ => DockPosition::Bottom,
        };
    });
    behavior_card.append(&labeled_ctrl("Position", &pos_dd));

    let hide_dd = gtk4::DropDown::from_strings(&["IntelliHide", "Auto Hide", "Always Visible"]);
    hide_dd.set_selected(match sel.borrow().hide_mode {
        HideMode::IntelliHide => 0,
        HideMode::AutoHide => 1,
        HideMode::AlwaysVisible => 2,
    });
    let sel_hide = Rc::clone(sel);
    hide_dd.connect_selected_notify(move |dd| {
        sel_hide.borrow_mut().hide_mode = match dd.selected() {
            1 => HideMode::AutoHide,
            2 => HideMode::AlwaysVisible,
            _ => HideMode::IntelliHide,
        };
    });
    behavior_card.append(&labeled_ctrl("Visibility", &hide_dd));

    let mag_sw = gtk4::Switch::builder()
        .active(sel.borrow().magnification_enabled)
        .valign(gtk4::Align::Center)
        .build();
    let sel_mag = Rc::clone(sel);
    mag_sw.connect_active_notify(move |sw| {
        sel_mag.borrow_mut().magnification_enabled = sw.is_active();
    });
    behavior_card.append(&labeled_ctrl("Hover Zoom", &mag_sw));

    page.append(&behavior_card);
    page
}

fn build_step_items(sel: &Rc<RefCell<WizardSelection>>, starter_apps: &[DesktopApp]) -> gtk4::Box {
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(14)
        .build();

    let intro = gtk4::Label::builder()
        .label(
            "Pick the system shortcuts and installed apps you want pinned to your dock right away.",
        )
        .xalign(0.0)
        .wrap(true)
        .build();
    intro.add_css_class("dim-label");
    page.append(&intro);

    page.append(&section_label("System Items"));
    let sys_card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(16)
        .build();
    sys_card.add_css_class("iskele-wizard-section");

    let sys_grid = gtk4::FlowBox::builder()
        .max_children_per_line(3)
        .column_spacing(18)
        .row_spacing(8)
        .hexpand(true)
        .selection_mode(gtk4::SelectionMode::None)
        .build();

    for (label, initial, getter) in [
        ("Applications Menu", sel.borrow().include_launcher, 0_u8),
        (
            "Downloads Stack",
            sel.borrow().include_downloads_stack,
            1_u8,
        ),
        ("Show Desktop", sel.borrow().include_show_desktop, 2_u8),
        ("Trash", sel.borrow().include_trash, 3_u8),
        ("Expo / Workspaces", sel.borrow().include_expo, 4_u8),
    ] {
        let chk = gtk4::CheckButton::with_label(label);
        chk.set_active(initial);
        let sel_c = Rc::clone(sel);
        chk.connect_toggled(move |cb| {
            let mut s = sel_c.borrow_mut();
            let v = cb.is_active();
            match getter {
                0 => s.include_launcher = v,
                1 => s.include_downloads_stack = v,
                2 => s.include_show_desktop = v,
                3 => s.include_trash = v,
                _ => s.include_expo = v,
            }
        });
        sys_grid.insert(&chk, -1);
    }
    sys_card.append(&sys_grid);
    page.append(&sys_card);

    page.append(&section_label("Pinned Applications"));
    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .build();
    let app_grid = gtk4::FlowBox::builder()
        .max_children_per_line(2)
        .min_children_per_line(2)
        .column_spacing(10)
        .row_spacing(8)
        .selection_mode(gtk4::SelectionMode::None)
        .build();

    for app in starter_apps {
        let chk = gtk4::CheckButton::new();
        chk.set_active(sel.borrow().selected_app_ids.contains(&app.desktop_id));
        let row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .build();
        let icon_name = app.icon.as_deref().unwrap_or("application-x-executable");
        let img = gtk4::Image::from_icon_name(icon_name);
        img.set_pixel_size(24);
        let lbl = gtk4::Label::builder()
            .label(&app.name)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        row.append(&img);
        row.append(&lbl);
        chk.set_child(Some(&row));

        let id = app.desktop_id.clone();
        let sel_c = Rc::clone(sel);
        chk.connect_toggled(move |cb| {
            let mut s = sel_c.borrow_mut();
            if cb.is_active() {
                if !s.selected_app_ids.contains(&id) {
                    s.selected_app_ids.push(id.clone());
                }
            } else {
                s.selected_app_ids.retain(|x| x != &id);
            }
        });

        let wrap = gtk4::Box::builder().build();
        wrap.add_css_class("iskele-wizard-section");
        wrap.append(&chk);
        app_grid.insert(&wrap, -1);
    }

    scroll.set_child(Some(&app_grid));
    page.append(&scroll);
    page
}

type WidgetEntry = (WidgetId, &'static str, &'static str);

fn build_step_widgets(sel: &Rc<RefCell<WizardSelection>>) -> gtk4::Box {
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .build();

    let intro = gtk4::Label::builder()
        .label("Choose which live CoolDock-style modular cards appear on your dock. Start with a preset or toggle individually.")
        .xalign(0.0)
        .wrap(true)
        .build();
    intro.add_css_class("dim-label");
    page.append(&intro);

    let preset_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let checks_map: Rc<RefCell<HashMap<WidgetId, gtk4::CheckButton>>> =
        Rc::new(RefCell::new(HashMap::new()));

    for (label, preset) in [
        ("Minimal", WidgetPreset::Minimal),
        ("CoolDock Studio", WidgetPreset::Studio),
        ("Productivity", WidgetPreset::Productivity),
        ("System Monitor", WidgetPreset::System),
    ] {
        let btn = gtk4::Button::with_label(label);
        let sel_c = Rc::clone(sel);
        let map_c = Rc::clone(&checks_map);
        btn.connect_clicked(move |_| {
            let preset_list = preset_widgets(preset);
            {
                let mut s = sel_c.borrow_mut();
                s.enabled_widgets = preset_list.iter().map(|w| w.id).collect();
                s.compact_overrides = preset_list
                    .iter()
                    .filter(|w| w.compact)
                    .map(|w| w.id)
                    .collect();
            }
            for (&wid, chk) in map_c.borrow().iter() {
                let on = preset_list.iter().any(|w| w.id == wid);
                chk.set_active(on);
            }
        });
        preset_row.append(&btn);
    }
    page.append(&preset_row);

    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .build();
    let list_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .build();

    let groups: &[(&str, &[WidgetEntry])] = &[
        (
            "Media & Controls",
            &[
                (
                    WidgetId::Media,
                    "Now Playing",
                    "Album art, progress & inline controls",
                ),
                (
                    WidgetId::QuickSettings,
                    "Quick Toggles",
                    "Wi-Fi, Bluetooth, DND & Brightness pills",
                ),
                (
                    WidgetId::Screenshot,
                    "Screenshot Pill",
                    "Region, Window & Fullscreen capture",
                ),
                (
                    WidgetId::Audio,
                    "Audio",
                    "Volume level, mute & output sink selector",
                ),
                (
                    WidgetId::Tray,
                    "System Tray",
                    "StatusNotifier background app icons",
                ),
            ],
        ),
        (
            "Time & Focus",
            &[
                (
                    WidgetId::Clock,
                    "Clock & Calendar",
                    "2-line clock with date & calendar flyout",
                ),
                (
                    WidgetId::Weather,
                    "Weather",
                    "Current temp, wind & 4-day forecast",
                ),
                (
                    WidgetId::DayProgress,
                    "Day Progress",
                    "3×10 dots showing elapsed % of today & year",
                ),
                (
                    WidgetId::Focus,
                    "Focus / Pomodoro",
                    "Session timer with inline start/stop",
                ),
                (
                    WidgetId::Stopwatch,
                    "Stopwatch",
                    "Live tenths stopwatch with inline buttons",
                ),
                (
                    WidgetId::Countdown,
                    "Countdown",
                    "Quick timer pill with start/pause/reset",
                ),
            ],
        ),
        (
            "System & Hardware",
            &[
                (
                    WidgetId::SystemStats,
                    "CPU & RAM",
                    "Live sparkline & circular ring gauges",
                ),
                (
                    WidgetId::NetSpeed,
                    "Network Speed",
                    "Dual-curve Rx/Tx throughput graph",
                ),
                (WidgetId::Battery, "Battery", "Circular charge ring gauge"),
                (
                    WidgetId::BluetoothBattery,
                    "Bluetooth Devices",
                    "Connected devices & battery level",
                ),
                (
                    WidgetId::Storage,
                    "Disk Storage",
                    "Circular mount usage ring gauge",
                ),
                (
                    WidgetId::KeyboardLayout,
                    "Keyboard Layout",
                    "1-click layout switcher keycap",
                ),
            ],
        ),
    ];

    for (group_title, items) in groups {
        list_box.append(&section_label(group_title));
        let grid = gtk4::FlowBox::builder()
            .max_children_per_line(2)
            .min_children_per_line(2)
            .column_spacing(10)
            .row_spacing(8)
            .selection_mode(gtk4::SelectionMode::None)
            .build();

        for &(wid, name, desc) in *items {
            let chk = gtk4::CheckButton::new();
            chk.set_active(sel.borrow().enabled_widgets.contains(&wid));

            let col = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(1)
                .build();
            let title_lbl = gtk4::Label::builder().label(name).xalign(0.0).build();
            title_lbl.add_css_class("heading");
            let desc_lbl = gtk4::Label::builder()
                .label(desc)
                .xalign(0.0)
                .wrap(true)
                .build();
            desc_lbl.add_css_class("dim-label");
            desc_lbl.add_css_class("caption");
            col.append(&title_lbl);
            col.append(&desc_lbl);
            chk.set_child(Some(&col));

            let sel_c = Rc::clone(sel);
            chk.connect_toggled(move |cb| {
                let mut s = sel_c.borrow_mut();
                if cb.is_active() {
                    if !s.enabled_widgets.contains(&wid) {
                        s.enabled_widgets.push(wid);
                    }
                } else {
                    s.enabled_widgets.retain(|x| *x != wid);
                }
            });

            checks_map.borrow_mut().insert(wid, chk.clone());
            let wrap = gtk4::Box::builder().build();
            wrap.add_css_class("iskele-wizard-section");
            wrap.append(&chk);
            grid.insert(&wrap, -1);
        }
        list_box.append(&grid);
    }

    let strip_card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .build();
    strip_card.add_css_class("iskele-wizard-section");
    let strip_lbl = gtk4::Label::builder()
        .label("Enable optional Top Status Strip (Dynamic Island)")
        .xalign(0.0)
        .hexpand(true)
        .build();
    let strip_sw = gtk4::Switch::builder()
        .active(sel.borrow().enable_top_strip)
        .valign(gtk4::Align::Center)
        .build();
    let sel_strip = Rc::clone(sel);
    strip_sw.connect_active_notify(move |sw| {
        sel_strip.borrow_mut().enable_top_strip = sw.is_active();
    });
    strip_card.append(&strip_lbl);
    strip_card.append(&strip_sw);
    list_box.append(&strip_card);

    scroll.set_child(Some(&list_box));
    page.append(&scroll);
    page
}

fn section_label(text: &str) -> gtk4::Label {
    let lbl = gtk4::Label::builder().label(text).xalign(0.0).build();
    lbl.add_css_class("heading");
    lbl
}

fn labeled_ctrl(text: &str, widget: &impl IsA<gtk4::Widget>) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk4::Align::Center)
        .build();
    let l = gtk4::Label::new(Some(text));
    l.add_css_class("dim-label");
    b.append(&l);
    b.append(widget);
    b
}

/// Draws a miniature desktop wallpaper + dock pill illustrating Glass / Semi-Matte / Matte.
fn draw_surface_thumbnail(cr: &cairo::Context, w: f64, h: f64, mode: GlassMode) {
    // Rounded thumbnail frame
    rounded_rect(cr, 0.0, 0.0, w, h, 10.0);
    cr.clip();

    // Rich diagonal sunset/ocean gradient representing a desktop wallpaper
    let bg = cairo::LinearGradient::new(0.0, 0.0, w, h);
    bg.add_color_stop_rgb(0.0, 0.14, 0.42, 0.62);
    bg.add_color_stop_rgb(0.55, 0.24, 0.64, 0.68);
    bg.add_color_stop_rgb(1.0, 0.90, 0.62, 0.34);
    let _ = cr.set_source(&bg);
    let _ = cr.paint();

    // Soft bright bokeh blobs to highlight translucency differences
    cr.set_source_rgba(1.0, 0.95, 0.78, 0.45);
    cr.arc(w * 0.72, h * 0.62, 26.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    cr.set_source_rgba(0.32, 0.85, 0.96, 0.38);
    cr.arc(w * 0.26, h * 0.68, 22.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();

    // Miniature dock pill at bottom center
    let pw = w - 24.0;
    let ph = 28.0;
    let px = 12.0;
    let py = h - ph - 8.0;

    rounded_rect(cr, px, py, pw, ph, 10.0);
    match mode {
        GlassMode::Glass => {
            cr.set_source_rgba(0.12, 0.18, 0.24, 0.34);
            let _ = cr.fill_preserve();
            let sheen = cairo::LinearGradient::new(px, py, px, py + ph);
            sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.32);
            sheen.add_color_stop_rgba(0.5, 1.0, 1.0, 1.0, 0.05);
            sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.02);
            let _ = cr.set_source(&sheen);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.55);
            cr.set_line_width(1.2);
            let _ = cr.stroke();
        }
        GlassMode::SemiMatte => {
            cr.set_source_rgba(0.09, 0.11, 0.15, 0.72);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
        GlassMode::Matte => {
            cr.set_source_rgb(0.08, 0.09, 0.12);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
    }

    // Mini colored app icons + mini widget card inside the preview pill
    let colors = [
        (0.24, 0.62, 1.0),
        (1.0, 0.42, 0.34),
        (0.24, 0.82, 0.46),
        (0.98, 0.72, 0.22),
    ];
    for (i, (r, g, b)) in colors.iter().enumerate() {
        let ix = px + 8.0 + i as f64 * 19.0;
        let iy = py + 7.0;
        rounded_rect(cr, ix, iy, 14.0, 14.0, 4.0);
        cr.set_source_rgb(*r, *g, *b);
        let _ = cr.fill();
    }
    rounded_rect(cr, px + 88.0, py + 6.0, 42.0, 16.0, 5.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
    let _ = cr.fill();
    rounded_rect(cr, px + 135.0, py + 6.0, 28.0, 16.0, 5.0);
    cr.set_source_rgba(0.20, 0.58, 1.0, 0.38);
    let _ = cr.fill();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let deg = std::f64::consts::PI / 180.0;
    cr.new_sub_path();
    cr.arc(x + w - rad, y + rad, rad, -90.0 * deg, 0.0);
    cr.arc(x + w - rad, y + h - rad, rad, 0.0, 90.0 * deg);
    cr.arc(x + rad, y + h - rad, rad, 90.0 * deg, 180.0 * deg);
    cr.arc(x + rad, y + rad, rad, 180.0 * deg, 270.0 * deg);
    cr.close_path();
}

fn parse_rgb(hex: &str) -> Option<(f64, f64, f64)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_contain_only_non_ai_widgets() {
        for preset in [
            WidgetPreset::Minimal,
            WidgetPreset::Studio,
            WidgetPreset::Productivity,
            WidgetPreset::System,
        ] {
            let list = preset_widgets(preset);
            assert!(list.len() >= 2);
            for w in &list {
                let dbg = format!("{:?}", w.id).to_ascii_lowercase();
                assert!(!dbg.contains("ai"));
                assert!(!dbg.contains("llm"));
                assert!(!dbg.contains("quota"));
            }
        }
    }

    #[test]
    fn build_config_sets_onboarding_completed_and_surface_mode() {
        let base = IskeleConfig::default();
        for mode in [GlassMode::Glass, GlassMode::SemiMatte, GlassMode::Matte] {
            let sel = WizardSelection {
                glass_mode: mode,
                theme_id: "oled-obsidian".to_owned(),
                position: DockPosition::Bottom,
                hide_mode: HideMode::IntelliHide,
                magnification_enabled: true,
                include_launcher: true,
                include_show_desktop: true,
                include_trash: true,
                include_downloads_stack: false,
                include_expo: false,
                selected_app_ids: vec!["firefox.desktop".to_owned()],
                enabled_widgets: vec![WidgetId::Media, WidgetId::Clock, WidgetId::SystemStats],
                compact_overrides: vec![WidgetId::SystemStats],
                enable_top_strip: true,
            };
            let built = build_config_from_selection(&base, &sel);
            assert!(built.onboarding_completed);
            assert_eq!(built.appearance.glass_mode, mode);
            assert_eq!(built.appearance.theme_id, "oled-obsidian");
            assert!(built.top_strip.enabled);
            assert!(built.pinned_items.iter().any(
                |p| matches!(p, PinnedItem::App { desktop_id } if desktop_id == "firefox.desktop")
            ));
            assert!(built.pinned_items.contains(&PinnedItem::Trash));
            let stats = built
                .dock_widgets
                .iter()
                .find(|w| w.id == WidgetId::SystemStats)
                .expect("stats present");
            assert!(stats.compact);
        }
    }
}
