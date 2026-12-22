//! GTK 4.14 settings window. Widget construction stays behind the public builders.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Once;

use gtk4::cairo;
use gtk4::gdk::prelude::SurfaceExt;
use gtk4::glib::WeakRef;
use gtk4::glib::object::IsA;
use gtk4::prelude::{
    BoxExt, ButtonExt, DrawingAreaExtManual, EditableExt, EntryExt, GtkWindowExt, NativeExt,
    ObjectExt, RangeExt, ScaleExt, WidgetExt,
};
use gtk4::{
    Align, Application, ApplicationWindow, Button, DrawingArea, DropDown, FlowBox, Image, Label,
    Orientation, PolicyType, Scale, ScrolledWindow, SelectionMode, SpinButton, Stack, StackSidebar,
    StackSwitcher, Switch,
};
use iskele_core::{
    DesktopRepository, GlassMode, IskeleConfig, PinnedItem, ThemeProvider, WidgetId,
    WidgetPlacement,
};
use iskele_desktop::LocalDesktopRepository;
use iskele_theme::DefaultThemeProvider;

use crate::model::{
    ControlKind, FieldId, StripZone, SystemShortcut, ThemeChoice, WidgetPreset, add_pinned_app,
    add_zone_widget, appearance_summary, apply_widget_preset, choice_index, choice_labels,
    has_system_item, icon_pack_text, move_item, number_spec, number_value, prepare_config,
    preview_css, remove_pinned_item, remove_zone_widget, sections, set_choice, set_icon_pack,
    set_number, set_system_item, set_toggle, set_weather_city, theme_catalog, toggle_value,
    use_sidebar, weather_city_text, widget_description, widget_icon_name, widget_label,
    widgets_not_in_zone,
};

const CHROME_CSS: &str = "
.iskele-settings-sidebar {
  background-color: alpha(@theme_fg_color, 0.04);
}
.iskele-card {
  border-radius: 12px;
  background-color: alpha(@theme_fg_color, 0.045);
  border: 1px solid alpha(@theme_fg_color, 0.08);
}
.iskele-group-title {
  font-weight: bold;
}
.iskele-preview {
  min-height: 92px;
  padding: 0;
  margin-top: 4px;
}
.iskele-status {
  font-size: 12px;
}
.iskele-settings-switcher {
  padding: 6px 12px;
}
.iskele-settings-visual-card {
  border-radius: 12px;
  background-color: alpha(@theme_fg_color, 0.045);
  border: 2px solid alpha(@theme_fg_color, 0.10);
  padding: 8px;
}
.iskele-settings-visual-card-selected {
  border-color: @iskele_accent;
  background-color: alpha(@iskele_accent, 0.12);
}
.iskele-preset-btn {
  border-radius: 9px;
  padding: 5px 11px;
  font-weight: 600;
}
";

type SettingsListener = Rc<dyn Fn(&IskeleConfig)>;

struct Session {
    config: IskeleConfig,
    path: PathBuf,
    on_change: Option<SettingsListener>,
}

struct Dependents {
    max_scale: WeakRef<SpinButton>,
    max_scale_slider: WeakRef<Scale>,
    radius: WeakRef<SpinButton>,
    radius_slider: WeakRef<Scale>,
    opacity: WeakRef<SpinButton>,
    opacity_slider: WeakRef<Scale>,
    blur: WeakRef<SpinButton>,
    blur_slider: WeakRef<Scale>,
    glass_dd: WeakRef<DropDown>,
    theme_dd: WeakRef<DropDown>,
    glass_cards: RefCell<Vec<(GlassMode, WeakRef<Button>)>>,
    theme_cards: RefCell<Vec<(String, WeakRef<Button>)>>,
    preview_canvas: WeakRef<DrawingArea>,
    summary: WeakRef<Label>,
    preview_css: gtk4::CssProvider,
    status: WeakRef<Label>,
}

/// Builds the İskele settings window and saves changes to the default config path.
///
/// The optional callback is available from [`build_settings_window_with`]. This
/// two-argument form is what `iskele-ui` already calls. The window uses GTK 4.14
/// widgets only and does not expose AI widget settings.
#[must_use]
pub fn build_settings_window(app: &Application, initial_config: IskeleConfig) -> ApplicationWindow {
    build_settings_window_with(app, initial_config, None)
}

/// Same as [`build_settings_window`], with an optional change callback.
///
/// `on_change` runs after the in-memory config is updated and after
/// [`iskele_core::config::save_config`] is attempted. It observes the updated config
/// even when the write fails.
#[must_use]
pub fn build_settings_window_with(
    app: &Application,
    initial_config: IskeleConfig,
    on_change: Option<crate::SettingsCallback>,
) -> ApplicationWindow {
    build_settings_window_at(
        app,
        initial_config,
        on_change,
        crate::model::config_path_or_default(None),
    )
}

/// Same as [`build_settings_window_with`], writing TOML to `config_path`.
#[must_use]
pub fn build_settings_window_at(
    app: &Application,
    initial_config: IskeleConfig,
    on_change: Option<crate::SettingsCallback>,
    config_path: PathBuf,
) -> ApplicationWindow {
    assemble(app, initial_config, on_change, config_path)
}

fn assemble(
    app: &Application,
    mut initial_config: IskeleConfig,
    on_change: Option<crate::SettingsCallback>,
    config_path: PathBuf,
) -> ApplicationWindow {
    install_chrome_css();
    prepare_config(&mut initial_config);
    let theme_id = initial_config.appearance.theme_id.clone();
    let catalog = Rc::new(theme_catalog(Some(theme_id.as_str())));
    let session = Rc::new(RefCell::new(Session {
        config: initial_config,
        path: config_path,
        on_change: on_change.map(Rc::from),
    }));
    let deps = Rc::new(Dependents {
        max_scale: WeakRef::new(),
        max_scale_slider: WeakRef::new(),
        radius: WeakRef::new(),
        radius_slider: WeakRef::new(),
        opacity: WeakRef::new(),
        opacity_slider: WeakRef::new(),
        blur: WeakRef::new(),
        blur_slider: WeakRef::new(),
        glass_dd: WeakRef::new(),
        theme_dd: WeakRef::new(),
        glass_cards: RefCell::new(Vec::new()),
        theme_cards: RefCell::new(Vec::new()),
        preview_canvas: WeakRef::new(),
        summary: WeakRef::new(),
        preview_css: gtk4::CssProvider::new(),
        status: WeakRef::new(),
    });
    attach_provider(&deps.preview_css, gtk4::STYLE_PROVIDER_PRIORITY_USER);

    let window = ApplicationWindow::builder()
        .application(app)
        .title("İskele Settings")
        .default_width(920)
        .default_height(700)
        .build();
    window.add_css_class("iskele-settings");
    window.set_size_request(380, 480);
    window.set_titlebar(Some(&gtk4::HeaderBar::new()));

    let stack = Stack::new();
    stack.add_css_class("iskele-settings-stack");
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    for section in sections() {
        let page = build_page(section, &session, &deps, &catalog);
        stack.add_titled(&page, Some(section.id), section.sidebar);
        if section.id == "appearance" {
            let items_page = build_dock_items_page(&session, &deps);
            stack.add_titled(&items_page, Some("items"), "Dock Items");
        }
    }

    let sidebar = StackSidebar::builder()
        .stack(&stack)
        .vexpand(true)
        .width_request(196)
        .build();
    sidebar.add_css_class("iskele-settings-sidebar");

    let switcher = StackSwitcher::builder().stack(&stack).hexpand(true).build();
    switcher.add_css_class("iskele-settings-switcher");
    switcher.set_visible(false);

    let scrolled = ScrolledWindow::builder()
        .child(&stack)
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();

    let body = gtk4::Box::new(Orientation::Horizontal, 0);
    body.set_vexpand(true);
    body.append(&sidebar);
    body.append(&scrolled);

    let path_text = session.borrow().path.display().to_string();
    let status = Label::new(Some(&format!("Changes save to {path_text}")));
    status.set_halign(Align::Start);
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_margin_start(16);
    status.set_margin_end(16);
    status.set_margin_top(8);
    status.set_margin_bottom(10);
    status.add_css_class("dim-label");
    status.add_css_class("iskele-status");
    deps.status.set(Some(&status));

    let root = gtk4::Box::new(Orientation::Vertical, 0);
    root.append(&switcher);
    root.append(&body);
    root.append(&status);
    window.set_child(Some(&root));

    attach_responsive(&window, &sidebar, &switcher);
    let config = session.borrow().config.clone();
    sync_dependents(&config, &deps);
    window
}

fn install_chrome_css() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Some(display) = gtk4::gdk::Display::default() else {
            return;
        };
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(CHROME_CSS);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
}

fn attach_provider(provider: &gtk4::CssProvider, priority: u32) {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    gtk4::style_context_add_provider_for_display(&display, provider, priority);
}

fn attach_responsive(window: &ApplicationWindow, sidebar: &StackSidebar, switcher: &StackSwitcher) {
    let sidebar = sidebar.downgrade();
    let switcher = switcher.downgrade();
    window.connect_realize(move |window| {
        let Some(surface) = window.surface() else {
            return;
        };
        apply_shell(&sidebar, &switcher, surface.width());
        let sidebar = sidebar.clone();
        let switcher = switcher.clone();
        surface.connect_layout(move |_surface, width, _height| {
            apply_shell(&sidebar, &switcher, width);
        });
    });
}

fn apply_shell(sidebar: &WeakRef<StackSidebar>, switcher: &WeakRef<StackSwitcher>, width: i32) {
    let show_sidebar = use_sidebar(width);
    if let Some(sidebar) = sidebar.upgrade() {
        sidebar.set_visible(show_sidebar);
    }
    if let Some(switcher) = switcher.upgrade() {
        switcher.set_visible(!show_sidebar && width > 0);
    }
}

fn build_page(
    section: &crate::model::SectionSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    themes: &Rc<Vec<ThemeChoice>>,
) -> gtk4::Box {
    let page = page_shell(section);
    if section.id == "appearance" {
        page.append(&build_preview(state, deps));
        page.append(&build_surface_visual_cards(state, deps));
        page.append(&build_theme_swatch_grid(state, deps, themes));
    }
    let controls = section.controls;
    let mut start = 0;
    while start < controls.len() {
        if is_collection(controls[start].field.kind()) {
            add_collection(&page, controls[start].field, state, deps);
            start += 1;
            continue;
        }
        let group = controls[start].group;
        let end = controls[start..]
            .iter()
            .position(|control| control.group != group || is_collection(control.field.kind()))
            .map_or(controls.len(), |offset| start + offset);
        page.append(&build_card(&controls[start..end], state, deps, themes));
        start = end;
    }
    page
}

fn page_shell(section: &crate::model::SectionSpec) -> gtk4::Box {
    let page = gtk4::Box::new(Orientation::Vertical, 16);
    page.set_margin_top(20);
    page.set_margin_bottom(24);
    page.set_margin_start(20);
    page.set_margin_end(20);
    page.add_css_class("iskele-page");

    let title = Label::new(Some(section.title));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_wrap(true);
    title.add_css_class("title-2");
    page.append(&title);

    let description = Label::new(Some(section.description));
    description.set_halign(Align::Start);
    description.set_xalign(0.0);
    description.set_wrap(true);
    description.set_max_width_chars(56);
    description.add_css_class("dim-label");
    page.append(&description);
    page
}

fn is_collection(kind: ControlKind) -> bool {
    matches!(kind, ControlKind::DockWidgets | ControlKind::TopStripZones)
}

fn build_card(
    controls: &[crate::model::ControlSpec],
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    themes: &Rc<Vec<ThemeChoice>>,
) -> gtk4::Box {
    let card = gtk4::Box::new(Orientation::Vertical, 0);
    card.add_css_class("iskele-card");
    if let Some(group) = controls.first().map(|control| control.group) {
        if !group.is_empty() {
            let caption = Label::new(Some(group));
            caption.set_halign(Align::Start);
            caption.set_xalign(0.0);
            caption.set_margin_top(10);
            caption.set_margin_bottom(2);
            caption.set_margin_start(12);
            caption.set_margin_end(12);
            caption.add_css_class("iskele-group-title");
            card.append(&caption);
        }
    }
    for (index, control) in controls.iter().enumerate() {
        if index > 0 {
            card.append(&gtk4::Separator::new(Orientation::Horizontal));
        }
        add_scalar(&card, control, state, deps, themes);
    }
    card
}

fn add_scalar(
    card: &gtk4::Box,
    control: &crate::model::ControlSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    themes: &Rc<Vec<ThemeChoice>>,
) {
    match control.field.kind() {
        ControlKind::Choice => add_choice_row(card, control, state, deps, themes),
        ControlKind::Toggle => add_toggle_row(card, control, state, deps),
        ControlKind::Number => add_number_row(card, control, state, deps),
        ControlKind::Text => add_text_row(card, control, state, deps),
        ControlKind::DockWidgets | ControlKind::TopStripZones => {}
    }
}

fn add_choice_row(
    card: &gtk4::Box,
    control: &crate::model::ControlSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    themes: &Rc<Vec<ThemeChoice>>,
) {
    let labels = choice_labels(control.field, themes);
    if labels.is_empty() {
        return;
    }
    let borrowed: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = DropDown::from_strings(&borrowed);
    let selected = choice_index(control.field, &state.borrow().config, themes);
    dropdown.set_selected(selected);
    dropdown.set_tooltip_text(Some(control.title));
    dropdown.add_css_class(&field_class(control.field));
    dropdown.set_width_request(220);
    match control.field {
        FieldId::GlassMode => deps.glass_dd.set(Some(&dropdown)),
        FieldId::Theme => deps.theme_dd.set(Some(&dropdown)),
        _ => {}
    }
    let field = control.field;
    let state = Rc::clone(state);
    let deps = Rc::clone(deps);
    let themes = Rc::clone(themes);
    dropdown.connect_selected_notify(move |dropdown| {
        let selected = dropdown.selected();
        if selected == gtk4::INVALID_LIST_POSITION {
            return;
        }
        let index = selected as usize;
        commit(&state, &deps, |config| {
            set_choice(config, field, index, &themes);
        });
    });
    card.append(&preference_row(control.title, control.subtitle, &dropdown));
}

fn add_toggle_row(
    card: &gtk4::Box,
    control: &crate::model::ControlSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) {
    let active = toggle_value(&state.borrow().config, control.field);
    let switch = Switch::new();
    switch.set_active(active);
    switch.set_valign(Align::Center);
    switch.set_tooltip_text(Some(control.title));
    switch.add_css_class(&field_class(control.field));
    let field = control.field;
    let state = Rc::clone(state);
    let deps = Rc::clone(deps);
    switch.connect_active_notify(move |switch| {
        let active = switch.is_active();
        commit(&state, &deps, |config| set_toggle(config, field, active));
    });
    card.append(&preference_row(control.title, control.subtitle, &switch));
}

fn add_number_row(
    card: &gtk4::Box,
    control: &crate::model::ControlSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) {
    let Some(spec) = number_spec(control.field) else {
        return;
    };
    let initial = number_value(&state.borrow().config, control.field);

    let wrap = gtk4::Box::new(Orientation::Horizontal, 10);
    wrap.set_valign(Align::Center);

    let scale = Scale::with_range(Orientation::Horizontal, spec.min, spec.max, spec.step);
    scale.set_draw_value(false);
    scale.set_width_request(148);
    scale.set_value(initial);
    scale.set_valign(Align::Center);

    let spin = SpinButton::with_range(spec.min, spec.max, spec.step);
    spin.set_digits(spec.digits);
    spin.set_numeric(true);
    spin.set_value(initial);
    spin.set_width_chars(7);
    spin.set_tooltip_text(Some(control.title));
    spin.add_css_class(&field_class(control.field));
    match control.field {
        FieldId::MaxScale => {
            deps.max_scale.set(Some(&spin));
            deps.max_scale_slider.set(Some(&scale));
        }
        FieldId::RadiusPx => {
            deps.radius.set(Some(&spin));
            deps.radius_slider.set(Some(&scale));
        }
        FieldId::Opacity => {
            deps.opacity.set(Some(&spin));
            deps.opacity_slider.set(Some(&scale));
        }
        FieldId::BlurRadius => {
            deps.blur.set(Some(&spin));
            deps.blur_slider.set(Some(&scale));
        }
        _ => {}
    }

    let field = control.field;
    let state_sp = Rc::clone(state);
    let deps_sp = Rc::clone(deps);
    let scale_sync = scale.downgrade();
    spin.connect_value_changed(move |spin| {
        let value = spin.value();
        if let Some(s) = scale_sync.upgrade()
            && (s.value() - value).abs() > 1e-6
        {
            s.set_value(value);
        }
        commit(&state_sp, &deps_sp, |config| {
            set_number(config, field, value);
        });
    });

    let spin_sync = spin.downgrade();
    scale.connect_value_changed(move |sc| {
        let value = sc.value();
        if let Some(sp) = spin_sync.upgrade()
            && (sp.value() - value).abs() > 1e-6
        {
            sp.set_value(value);
        }
    });

    wrap.append(&scale);
    wrap.append(&spin);
    card.append(&preference_row(control.title, control.subtitle, &wrap));
}

fn add_text_row(
    card: &gtk4::Box,
    control: &crate::model::ControlSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) {
    match control.field {
        FieldId::IconPack => {
            let entry = gtk4::Entry::new();
            entry.set_text(&icon_pack_text(&state.borrow().config));
            entry.set_placeholder_text(Some("System theme"));
            entry.set_width_request(220);
            entry.set_tooltip_text(Some(control.title));
            entry.add_css_class(&field_class(FieldId::IconPack));
            let state = Rc::clone(state);
            let deps = Rc::clone(deps);
            entry.connect_changed(move |entry| {
                let trimmed = entry.text().trim().to_owned();
                let changed = {
                    let current = state.borrow().config.appearance.icon_pack.clone();
                    match &current {
                        Some(value) => value != &trimmed,
                        None => !trimmed.is_empty(),
                    }
                };
                if !changed {
                    return;
                }
                commit(&state, &deps, |config| set_icon_pack(config, &trimmed));
            });
            card.append(&preference_row(control.title, control.subtitle, &entry));
        }
        FieldId::WeatherCity => {
            let wrap = gtk4::Box::new(Orientation::Horizontal, 6);
            wrap.set_valign(Align::Center);

            let entry = gtk4::Entry::new();
            entry.set_text(&weather_city_text(&state.borrow().config));
            entry.set_placeholder_text(Some("e.g. Yalova, Istanbul"));
            entry.set_width_request(185);
            entry.set_tooltip_text(Some(control.title));
            entry.add_css_class(&field_class(FieldId::WeatherCity));

            let apply_btn = Button::with_label("Apply");
            apply_btn.add_css_class("suggested-action");
            apply_btn.set_valign(Align::Center);

            let commit_city = {
                let entry = entry.clone();
                let state = Rc::clone(state);
                let deps = Rc::clone(deps);
                Rc::new(move || {
                    let raw = entry.text().to_string();
                    let next = if raw.trim().is_empty() {
                        "Istanbul".to_owned()
                    } else {
                        raw.trim().to_owned()
                    };
                    if entry.text().as_str() != next {
                        entry.set_text(&next);
                    }
                    let changed = state.borrow().config.weather_city != next;
                    if !changed {
                        return;
                    }
                    commit(&state, &deps, |config| set_weather_city(config, &next));
                })
            };

            let on_click = Rc::clone(&commit_city);
            apply_btn.connect_clicked(move |_| on_click());
            let on_enter = Rc::clone(&commit_city);
            entry.connect_activate(move |_| on_enter());

            wrap.append(&entry);
            wrap.append(&apply_btn);
            card.append(&preference_row(control.title, control.subtitle, &wrap));
        }
        _ => {}
    }
}

fn field_class(field: FieldId) -> String {
    format!("iskele-field-{}", field.name())
}

fn preference_row(title: &str, subtitle: &str, control: &impl IsA<gtk4::Widget>) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 12);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.set_margin_top(8);
    row.set_margin_bottom(8);
    let text = gtk4::Box::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_halign(Align::Start);
    let title_label = Label::new(Some(title));
    title_label.set_halign(Align::Start);
    title_label.set_xalign(0.0);
    title_label.set_wrap(true);
    title_label.add_css_class("heading");
    text.append(&title_label);
    if !subtitle.is_empty() {
        let subtitle_label = Label::new(Some(subtitle));
        subtitle_label.set_halign(Align::Start);
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_wrap(true);
        subtitle_label.set_max_width_chars(42);
        subtitle_label.add_css_class("dim-label");
        subtitle_label.add_css_class("caption");
        text.append(&subtitle_label);
    }
    row.append(&text);
    let control = control.as_ref();
    control.set_halign(Align::End);
    control.set_valign(Align::Center);
    row.append(control);
    row
}

fn build_preview(state: &Rc<RefCell<Session>>, deps: &Dependents) -> gtk4::Box {
    let wrap = gtk4::Box::new(Orientation::Vertical, 8);

    let canvas = DrawingArea::builder()
        .content_height(106)
        .hexpand(true)
        .build();
    canvas.add_css_class("iskele-dock");
    canvas.add_css_class("iskele-preview");
    let st_draw = Rc::clone(state);
    canvas.set_draw_func(move |_da, cr, w, h| {
        let cfg = st_draw.borrow().config.clone();
        draw_live_dock_preview(cr, f64::from(w), f64::from(h), &cfg);
    });
    deps.preview_canvas.set(Some(&canvas));
    wrap.append(&canvas);

    let summary = Label::new(None);
    summary.set_halign(Align::Start);
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    summary.add_css_class("dim-label");
    summary.add_css_class("iskele-appearance-summary");
    deps.summary.set(Some(&summary));
    wrap.append(&summary);
    wrap
}

fn build_surface_visual_cards(state: &Rc<RefCell<Session>>, deps: &Rc<Dependents>) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 10);
    row.set_homogeneous(true);
    let current = state.borrow().config.appearance.glass_mode;

    for (idx, (mode, title, subtitle)) in [
        (GlassMode::Glass, "Glass", "Blurred wallpaper + rim"),
        (GlassMode::SemiMatte, "Semi-Matte", "Translucent satin"),
        (GlassMode::Matte, "Matte", "Solid opaque surface"),
    ]
    .into_iter()
    .enumerate()
    {
        let btn = Button::new();
        btn.add_css_class("iskele-settings-visual-card");
        if current == mode {
            btn.add_css_class("iskele-settings-visual-card-selected");
        }
        let col = gtk4::Box::new(Orientation::Vertical, 6);
        let thumb = DrawingArea::builder()
            .content_width(140)
            .content_height(56)
            .build();
        thumb.set_draw_func(move |_da, cr, w, h| {
            draw_surface_mini(cr, f64::from(w), f64::from(h), mode);
        });
        let name_lbl = Label::new(Some(title));
        name_lbl.set_xalign(0.0);
        name_lbl.add_css_class("heading");
        let sub_lbl = Label::new(Some(subtitle));
        sub_lbl.set_xalign(0.0);
        sub_lbl.add_css_class("dim-label");
        sub_lbl.add_css_class("caption");
        col.append(&thumb);
        col.append(&name_lbl);
        col.append(&sub_lbl);
        btn.set_child(Some(&col));

        let st_c = Rc::clone(state);
        let deps_c = Rc::clone(deps);
        btn.connect_clicked(move |_| {
            if let Some(dd) = deps_c.glass_dd.upgrade() {
                dd.set_selected(idx as u32);
            } else {
                commit(&st_c, &deps_c, |cfg| cfg.appearance.glass_mode = mode);
            }
        });
        deps.glass_cards.borrow_mut().push((mode, btn.downgrade()));
        row.append(&btn);
    }
    row
}

fn build_theme_swatch_grid(
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    themes: &Rc<Vec<ThemeChoice>>,
) -> FlowBox {
    let flow = FlowBox::builder()
        .max_children_per_line(3)
        .min_children_per_line(3)
        .column_spacing(8)
        .row_spacing(8)
        .selection_mode(SelectionMode::None)
        .build();
    let provider = DefaultThemeProvider;
    let active_id = state.borrow().config.appearance.theme_id.clone();

    for (idx, choice) in themes.iter().enumerate() {
        let Some(def) = provider.get_theme(&choice.id) else {
            continue;
        };
        let btn = Button::new();
        btn.add_css_class("iskele-settings-visual-card");
        if choice.id == active_id {
            btn.add_css_class("iskele-settings-visual-card-selected");
        }
        let row = gtk4::Box::new(Orientation::Horizontal, 8);
        let bg_hex = def.palette.dock_bg.clone();
        let accent_hex = def.palette.accent.clone();
        let dot = DrawingArea::builder()
            .content_width(22)
            .content_height(22)
            .build();
        dot.set_draw_func(move |_da, cr, w, h| {
            let cx = f64::from(w) * 0.5;
            let cy = f64::from(h) * 0.5;
            let (r, g, b) = parse_rgb(&bg_hex).unwrap_or((0.1, 0.12, 0.16));
            cr.new_path();
            cr.set_source_rgb(r, g, b);
            cr.arc(cx, cy, 9.5, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            let (ar, ag, ab) = parse_rgb(&accent_hex).unwrap_or((0.3, 0.64, 1.0));
            cr.new_path();
            cr.set_source_rgb(ar, ag, ab);
            cr.arc(cx + 3.0, cy + 3.0, 4.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        });
        let lbl = Label::new(Some(&choice.name));
        row.append(&dot);
        row.append(&lbl);
        btn.set_child(Some(&row));

        let tid = choice.id.clone();
        let st_c = Rc::clone(state);
        let deps_c = Rc::clone(deps);
        btn.connect_clicked(move |_| {
            if let Some(dd) = deps_c.theme_dd.upgrade() {
                dd.set_selected(idx as u32);
            } else {
                commit(&st_c, &deps_c, |cfg| {
                    cfg.appearance.theme_id.clone_from(&tid);
                });
            }
        });
        deps.theme_cards
            .borrow_mut()
            .push((choice.id.clone(), btn.downgrade()));
        flow.insert(&btn, -1);
    }
    flow
}

fn build_dock_items_page(state: &Rc<RefCell<Session>>, deps: &Rc<Dependents>) -> gtk4::Box {
    let page = gtk4::Box::new(Orientation::Vertical, 16);
    page.set_margin_top(20);
    page.set_margin_bottom(24);
    page.set_margin_start(20);
    page.set_margin_end(20);
    page.add_css_class("iskele-page");

    let title = Label::new(Some("Dock Items"));
    title.set_halign(Align::Start);
    title.add_css_class("title-2");
    page.append(&title);

    let desc = Label::new(Some(
        "Manage system shortcuts (Linux Mint menu, Downloads, Trash) and pinned applications.",
    ));
    desc.set_halign(Align::Start);
    desc.set_wrap(true);
    desc.add_css_class("dim-label");
    page.append(&desc);

    let sys_card = gtk4::Box::new(Orientation::Vertical, 0);
    sys_card.add_css_class("iskele-card");
    let sys_cap = Label::new(Some("System Shortcuts"));
    sys_cap.set_halign(Align::Start);
    sys_cap.set_margin_top(10);
    sys_cap.set_margin_start(12);
    sys_cap.set_margin_bottom(4);
    sys_cap.add_css_class("iskele-group-title");
    sys_card.append(&sys_cap);

    for (idx, (shortcut, label, sub)) in [
        (
            SystemShortcut::Launcher,
            "Linux Mint Menu",
            "Applications launcher icon on the left side.",
        ),
        (
            SystemShortcut::DownloadsStack,
            "Downloads Stack",
            "Quick grid popover for your Downloads folder.",
        ),
        (
            SystemShortcut::ShowDesktop,
            "Show Desktop",
            "Minimize or restore all open windows.",
        ),
        (
            SystemShortcut::Trash,
            "Trash",
            "Freedesktop trash status and empty action.",
        ),
        (
            SystemShortcut::Expo,
            "Expo / Workspaces",
            "Cinnamon workspace overview trigger.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if idx > 0 {
            sys_card.append(&gtk4::Separator::new(Orientation::Horizontal));
        }
        let sw = Switch::new();
        sw.set_active(has_system_item(&state.borrow().config, shortcut));
        sw.set_valign(Align::Center);
        let st_c = Rc::clone(state);
        let deps_c = Rc::clone(deps);
        sw.connect_active_notify(move |s| {
            commit(&st_c, &deps_c, |cfg| {
                set_system_item(cfg, shortcut, s.is_active());
            });
        });
        sys_card.append(&preference_row(label, sub, &sw));
    }
    page.append(&sys_card);

    let mut repo = LocalDesktopRepository::default();
    let _ = repo.refresh();
    let repo = Rc::new(repo);

    let apps_card = gtk4::Box::new(Orientation::Vertical, 0);
    apps_card.add_css_class("iskele-card");
    let apps_cap = Label::new(Some("Pinned Applications"));
    apps_cap.set_halign(Align::Start);
    apps_cap.set_margin_top(10);
    apps_cap.set_margin_start(12);
    apps_cap.set_margin_bottom(4);
    apps_cap.add_css_class("iskele-group-title");
    apps_card.append(&apps_cap);

    let list = gtk4::Box::new(Orientation::Vertical, 0);
    apps_card.append(&list);
    rebuild_pinned_apps_list(&list, state, deps, &repo);
    page.append(&apps_card);

    page
}

fn rebuild_pinned_apps_list(
    list: &gtk4::Box,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    repo: &Rc<LocalDesktopRepository>,
) {
    clear_box(list);
    let items: Vec<(usize, String)> = state
        .borrow()
        .config
        .pinned_items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| match item {
            PinnedItem::App { desktop_id } => Some((idx, desktop_id.clone())),
            _ => None,
        })
        .collect();

    if items.is_empty() {
        let empty = Label::new(Some("No pinned applications yet. Add one below."));
        empty.set_halign(Align::Start);
        empty.set_margin_start(12);
        empty.set_margin_top(8);
        empty.set_margin_bottom(8);
        empty.add_css_class("dim-label");
        list.append(&empty);
    }

    for (pos, (cfg_idx, desktop_id)) in items.iter().enumerate() {
        if pos > 0 {
            list.append(&gtk4::Separator::new(Orientation::Horizontal));
        }
        let app = repo.find_by_id(desktop_id);
        let row = gtk4::Box::new(Orientation::Horizontal, 10);
        row.set_margin_start(12);
        row.set_margin_end(12);
        row.set_margin_top(7);
        row.set_margin_bottom(7);

        let icon = Image::from_icon_name(
            app.and_then(|a| a.icon.as_deref())
                .unwrap_or("application-x-executable"),
        );
        icon.set_pixel_size(22);
        row.append(&icon);

        let lbl = Label::new(Some(app.map_or(desktop_id.as_str(), |a| a.name.as_str())));
        lbl.set_halign(Align::Start);
        lbl.set_hexpand(true);
        row.append(&lbl);

        let remove = small_button("Remove", "Unpin from dock");
        let st_r = Rc::clone(state);
        let deps_r = Rc::clone(deps);
        let list_w = list.downgrade();
        let repo_r = Rc::clone(repo);
        let idx_copy = *cfg_idx;
        remove.connect_clicked(move |_| {
            let changed = {
                let mut sess = st_r.borrow_mut();
                remove_pinned_item(&mut sess.config, idx_copy)
            };
            if changed {
                persist(&st_r, &deps_r);
                if let Some(l) = list_w.upgrade() {
                    rebuild_pinned_apps_list(&l, &st_r, &deps_r, &repo_r);
                }
            }
        });
        row.append(&remove);
        list.append(&row);
    }

    // Add application picker
    let mut available: Vec<(String, String)> = repo
        .apps()
        .iter()
        .filter(|a| !a.no_display)
        .map(|a| (a.desktop_id.clone(), a.name.clone()))
        .collect();
    available.sort_by_key(|a| a.1.to_lowercase());
    if !available.is_empty() {
        list.append(&gtk4::Separator::new(Orientation::Horizontal));
        let add_row = gtk4::Box::new(Orientation::Horizontal, 8);
        add_row.set_margin_start(12);
        add_row.set_margin_end(12);
        add_row.set_margin_top(8);
        add_row.set_margin_bottom(10);
        let labels: Vec<&str> = available.iter().map(|(_, n)| n.as_str()).collect();
        let dd = DropDown::from_strings(&labels);
        dd.set_hexpand(true);
        let add_btn = Button::with_label("Pin App");
        add_btn.add_css_class("suggested-action");

        let dd_c = dd.clone();
        let st_a = Rc::clone(state);
        let deps_a = Rc::clone(deps);
        let list_w = list.downgrade();
        let repo_a = Rc::clone(repo);
        add_btn.connect_clicked(move |_| {
            let sel = dd_c.selected();
            if sel == gtk4::INVALID_LIST_POSITION {
                return;
            }
            let Some((id, _)) = available.get(sel as usize) else {
                return;
            };
            let changed = {
                let mut sess = st_a.borrow_mut();
                add_pinned_app(&mut sess.config, id)
            };
            if changed {
                persist(&st_a, &deps_a);
                if let Some(l) = list_w.upgrade() {
                    rebuild_pinned_apps_list(&l, &st_a, &deps_a, &repo_a);
                }
            }
        });
        add_row.append(&dd);
        add_row.append(&add_btn);
        list.append(&add_row);
    }
}

fn draw_live_dock_preview(cr: &cairo::Context, w: f64, h: f64, cfg: &IskeleConfig) {
    let provider = DefaultThemeProvider;
    let theme = provider
        .get_theme(&cfg.appearance.theme_id)
        .or_else(|| provider.builtin_themes().into_iter().next())
        .expect("builtin theme");

    rounded_rect_path(cr, 0.0, 0.0, w, h, 14.0);
    cr.clip();

    // Rich diagonal wallpaper backdrop
    let bg = cairo::LinearGradient::new(0.0, 0.0, w, h);
    bg.add_color_stop_rgb(0.0, 0.14, 0.38, 0.56);
    bg.add_color_stop_rgb(0.55, 0.22, 0.62, 0.66);
    bg.add_color_stop_rgb(1.0, 0.88, 0.58, 0.32);
    let _ = cr.set_source(&bg);
    let _ = cr.paint();

    cr.new_path();
    cr.set_source_rgba(1.0, 0.94, 0.76, 0.40);
    cr.arc(w * 0.75, h * 0.62, 42.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();

    let pw = (w - 48.0).min(460.0);
    let ph = 44.0;
    let px = (w - pw) * 0.5;
    let py = h - ph - 12.0;
    let rad = cfg.geometry.corner_radius.min(ph * 0.5);
    let (dr, dg, db) = parse_rgb(&theme.palette.dock_bg).unwrap_or((0.08, 0.1, 0.13));

    rounded_rect_path(cr, px, py, pw, ph, rad);
    match cfg.appearance.glass_mode {
        GlassMode::Glass => {
            cr.set_source_rgba(
                dr,
                dg,
                db,
                (cfg.appearance.opacity * 0.38).clamp(0.16, 0.52),
            );
            let _ = cr.fill_preserve();
            let sheen = cairo::LinearGradient::new(px, py, px, py + ph);
            sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, if theme.is_dark { 0.28 } else { 0.52 });
            sheen.add_color_stop_rgba(0.4, 1.0, 1.0, 1.0, 0.04);
            let _ = cr.set_source(&sheen);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, if theme.is_dark { 0.45 } else { 0.80 });
            cr.set_line_width(1.2);
            let _ = cr.stroke();
        }
        GlassMode::SemiMatte => {
            cr.set_source_rgba(dr, dg, db, cfg.appearance.opacity.clamp(0.58, 0.86));
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, if theme.is_dark { 0.18 } else { 0.45 });
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
        GlassMode::Matte => {
            cr.set_source_rgb(dr, dg, db);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
    }

    // Mini icons + modular cards inside preview pill
    let colors = [
        (0.24, 0.68, 0.36), // Mint accent
        (0.18, 0.58, 1.0),
        (1.0, 0.38, 0.34),
        (0.98, 0.72, 0.22),
        (0.62, 0.42, 0.96),
    ];
    for (i, (r, g, b)) in colors.iter().enumerate() {
        rounded_rect_path(cr, px + 14.0 + i as f64 * 32.0, py + 10.0, 24.0, 24.0, 6.0);
        cr.set_source_rgb(*r, *g, *b);
        let _ = cr.fill();
    }
    let card_alpha = if theme.is_dark { 0.14 } else { 0.22 };
    let card_x = px + 186.0;
    if pw > 260.0 {
        rounded_rect_path(cr, card_x, py + 9.0, 110.0, 26.0, 8.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, card_alpha);
        let _ = cr.fill();
        rounded_rect_path(cr, card_x + 118.0, py + 9.0, 74.0, 26.0, 8.0);
        cr.set_source_rgba(0.14, 0.52, 1.0, 0.32);
        let _ = cr.fill();
        rounded_rect_path(cr, card_x + 200.0, py + 9.0, 58.0, 26.0, 8.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, card_alpha);
        let _ = cr.fill();
    }
}

fn draw_surface_mini(cr: &cairo::Context, w: f64, h: f64, mode: GlassMode) {
    rounded_rect_path(cr, 0.0, 0.0, w, h, 8.0);
    cr.clip();
    let bg = cairo::LinearGradient::new(0.0, 0.0, w, h);
    bg.add_color_stop_rgb(0.0, 0.14, 0.42, 0.62);
    bg.add_color_stop_rgb(0.6, 0.24, 0.64, 0.68);
    bg.add_color_stop_rgb(1.0, 0.90, 0.62, 0.34);
    let _ = cr.set_source(&bg);
    let _ = cr.paint();

    let pw = w - 20.0;
    let ph = 20.0;
    rounded_rect_path(cr, 10.0, h - ph - 7.0, pw, ph, 7.0);
    match mode {
        GlassMode::Glass => {
            cr.set_source_rgba(0.12, 0.18, 0.24, 0.30);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.62);
            cr.set_line_width(1.1);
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

fn add_collection(
    page: &gtk4::Box,
    field: FieldId,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) {
    match field {
        FieldId::DockWidgets => add_dock_widgets(page, state, deps),
        FieldId::TopStripZones => add_zones(page, state, deps),
        FieldId::Position
        | FieldId::HideMode
        | FieldId::HideForFullscreen
        | FieldId::MultiMonitor
        | FieldId::ReserveStrut
        | FieldId::IconSize
        | FieldId::IconSpacing
        | FieldId::CornerRadius
        | FieldId::MarginEdge
        | FieldId::MagnificationEnabled
        | FieldId::MaxScale
        | FieldId::RadiusPx
        | FieldId::HoverLift
        | FieldId::HoverPanel
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::DurationMs
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
        | FieldId::WeatherCity
        | FieldId::TopStripEnabled
        | FieldId::DynamicIsland
        | FieldId::TopStripHeight
        | FieldId::AutoHideCinnamonPanel
        | FieldId::RestorePanelOnExit => {}
    }
}

fn add_dock_widgets(page: &gtk4::Box, state: &Rc<RefCell<Session>>, deps: &Rc<Dependents>) {
    let list = gtk4::Box::new(Orientation::Vertical, 0);
    list.add_css_class("iskele-card");

    let preset_row = gtk4::Box::new(Orientation::Horizontal, 8);
    for preset in WidgetPreset::ALL {
        let btn = Button::with_label(preset.label());
        btn.add_css_class("iskele-preset-btn");
        let st_c = Rc::clone(state);
        let deps_c = Rc::clone(deps);
        let list_w = list.downgrade();
        btn.connect_clicked(move |_| {
            {
                let mut sess = st_c.borrow_mut();
                apply_widget_preset(&mut sess.config, preset);
            }
            persist(&st_c, &deps_c);
            if let Some(l) = list_w.upgrade() {
                rebuild_dock_widgets(&l, &st_c, &deps_c);
            }
        });
        preset_row.append(&btn);
    }
    page.append(&preset_row);
    page.append(&list);
    rebuild_dock_widgets(&list, state, deps);
}

fn rebuild_dock_widgets(list: &gtk4::Box, state: &Rc<RefCell<Session>>, deps: &Rc<Dependents>) {
    clear_box(list);
    let widgets = state.borrow().config.dock_widgets.clone();
    for (index, placement) in widgets.iter().enumerate() {
        if index > 0 {
            list.append(&gtk4::Separator::new(Orientation::Horizontal));
        }
        list.append(&dock_row(index, placement, list, state, deps));
    }
}

fn dock_row(
    index: usize,
    placement: &WidgetPlacement,
    list: &gtk4::Box,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Vertical, 6);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.set_margin_top(8);
    row.set_margin_bottom(8);

    let top = gtk4::Box::new(Orientation::Horizontal, 10);
    let icon = Image::from_icon_name(widget_icon_name(placement.id));
    icon.set_valign(Align::Center);
    top.append(&icon);
    let text_col = gtk4::Box::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    let name = Label::new(Some(widget_label(placement.id)));
    name.set_halign(Align::Start);
    name.add_css_class("heading");
    let sub = Label::new(Some(widget_description(placement.id)));
    sub.set_halign(Align::Start);
    sub.set_wrap(true);
    sub.add_css_class("dim-label");
    sub.add_css_class("caption");
    text_col.append(&name);
    text_col.append(&sub);
    top.append(&text_col);
    let (show_wrap, show_switch) = labeled_switch("Show", placement.enabled);
    let show_tip = format!("Show {}", widget_label(placement.id));
    show_switch.set_tooltip_text(Some(&show_tip));
    top.append(&show_wrap);
    row.append(&top);

    let bottom = gtk4::Box::new(Orientation::Horizontal, 8);
    let (compact_wrap, compact_switch) = labeled_switch("Compact", placement.compact);
    let compact_tip = format!("Compact {}", widget_label(placement.id));
    compact_switch.set_tooltip_text(Some(&compact_tip));
    bottom.append(&compact_wrap);
    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bottom.append(&spacer);
    let up = small_button("Up", "Move up");
    let down = small_button("Down", "Move down");
    let count = state.borrow().config.dock_widgets.len();
    up.set_sensitive(index > 0);
    down.set_sensitive(index + 1 < count);
    bottom.append(&up);
    bottom.append(&down);
    row.append(&bottom);

    bind_widget_flag(&show_switch, index, true, Rc::clone(state), Rc::clone(deps));
    bind_widget_flag(
        &compact_switch,
        index,
        false,
        Rc::clone(state),
        Rc::clone(deps),
    );
    bind_move(&up, list, index, -1, state, deps, Refresh::Dock);
    bind_move(&down, list, index, 1, state, deps, Refresh::Dock);
    row
}

fn bind_widget_flag(
    switch: &Switch,
    index: usize,
    enabled_flag: bool,
    state: Rc<RefCell<Session>>,
    deps: Rc<Dependents>,
) {
    switch.connect_active_notify(move |switch| {
        let active = switch.is_active();
        if set_widget_flag(&state, index, enabled_flag, active) {
            persist(&state, &deps);
        }
    });
}

fn set_widget_flag(
    state: &Rc<RefCell<Session>>,
    index: usize,
    enabled_flag: bool,
    active: bool,
) -> bool {
    let mut session = state.borrow_mut();
    let Some(widget) = session.config.dock_widgets.get_mut(index) else {
        return false;
    };
    let slot = if enabled_flag {
        &mut widget.enabled
    } else {
        &mut widget.compact
    };
    if *slot == active {
        return false;
    }
    *slot = active;
    true
}

fn add_zones(page: &gtk4::Box, state: &Rc<RefCell<Session>>, deps: &Rc<Dependents>) {
    for zone in StripZone::ALL {
        let card = gtk4::Box::new(Orientation::Vertical, 0);
        card.add_css_class("iskele-card");
        let title = Label::new(Some(zone.title()));
        title.set_halign(Align::Start);
        title.set_margin_top(10);
        title.set_margin_start(12);
        title.set_margin_bottom(2);
        title.add_css_class("iskele-group-title");
        card.append(&title);
        let body = gtk4::Box::new(Orientation::Vertical, 0);
        card.append(&body);
        page.append(&card);
        rebuild_zone(&body, zone, state, deps);
    }
}

fn rebuild_zone(
    body: &gtk4::Box,
    zone: StripZone,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) {
    clear_box(body);
    let widgets = zone.widgets(&state.borrow().config).to_vec();
    if widgets.is_empty() {
        let empty = Label::new(Some("No widgets in this group."));
        empty.set_halign(Align::Start);
        empty.set_margin_start(12);
        empty.set_margin_top(8);
        empty.set_margin_bottom(8);
        empty.add_css_class("dim-label");
        body.append(&empty);
    }
    for (index, id) in widgets.into_iter().enumerate() {
        if index > 0 {
            body.append(&gtk4::Separator::new(Orientation::Horizontal));
        }
        body.append(&zone_row(index, id, zone, body, state, deps));
    }
    body.append(&zone_add_row(zone, body, state, deps));
}

fn zone_row(
    index: usize,
    id: WidgetId,
    zone: StripZone,
    body: &gtk4::Box,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    let name = Label::new(Some(widget_label(id)));
    name.set_halign(Align::Start);
    name.set_hexpand(true);
    row.append(&name);
    let up = small_button("Up", "Move up");
    let down = small_button("Down", "Move down");
    let remove = small_button("Remove", "Remove from this group");
    let count = zone.widgets(&state.borrow().config).len();
    up.set_sensitive(index > 0);
    down.set_sensitive(index + 1 < count);
    row.append(&up);
    row.append(&down);
    row.append(&remove);
    let refresh = Refresh::Zone(zone);
    bind_move(&up, body, index, -1, state, deps, refresh);
    bind_move(&down, body, index, 1, state, deps, refresh);
    let state = Rc::clone(state);
    let deps = Rc::clone(deps);
    let body_weak = body.downgrade();
    remove.connect_clicked(move |_| {
        let changed = {
            let mut session = state.borrow_mut();
            remove_zone_widget(zone.widgets_mut(&mut session.config), index)
        };
        if changed {
            persist(&state, &deps);
            schedule_refresh(
                body_weak.clone(),
                Rc::clone(&state),
                Rc::clone(&deps),
                refresh,
            );
        }
    });
    row
}

fn zone_add_row(
    zone: StripZone,
    body: &gtk4::Box,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.set_margin_top(8);
    row.set_margin_bottom(10);
    let available = widgets_not_in_zone(zone.widgets(&state.borrow().config));
    if available.is_empty() {
        let label = Label::new(Some("Every widget is already in this group."));
        label.set_halign(Align::Start);
        label.set_hexpand(true);
        label.add_css_class("dim-label");
        row.append(&label);
        return row;
    }
    let labels: Vec<String> = available
        .iter()
        .copied()
        .map(widget_label)
        .map(str::to_owned)
        .collect();
    let borrowed: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = DropDown::from_strings(&borrowed);
    dropdown.set_hexpand(true);
    dropdown.set_tooltip_text(Some("Widget to add"));
    let button = Button::with_label("Add");
    button.set_tooltip_text(Some("Add widget"));
    let dropdown_handle = dropdown.clone();
    let state = Rc::clone(state);
    let deps = Rc::clone(deps);
    let body_weak = body.downgrade();
    button.connect_clicked(move |_| {
        let selected = dropdown_handle.selected();
        if selected == gtk4::INVALID_LIST_POSITION {
            return;
        }
        let Some(&id) = available.get(selected as usize) else {
            return;
        };
        let changed = {
            let mut session = state.borrow_mut();
            add_zone_widget(zone.widgets_mut(&mut session.config), id)
        };
        if changed {
            persist(&state, &deps);
            schedule_refresh(
                body_weak.clone(),
                Rc::clone(&state),
                Rc::clone(&deps),
                Refresh::Zone(zone),
            );
        }
    });
    row.append(&dropdown);
    row.append(&button);
    row
}

#[derive(Clone, Copy)]
enum Refresh {
    Dock,
    Zone(StripZone),
}

fn bind_move(
    button: &Button,
    container: &gtk4::Box,
    index: usize,
    delta: isize,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    refresh: Refresh,
) {
    let state = Rc::clone(state);
    let deps = Rc::clone(deps);
    let container = container.downgrade();
    button.connect_clicked(move |_| {
        let changed = {
            let mut session = state.borrow_mut();
            match refresh {
                Refresh::Dock => move_item(&mut session.config.dock_widgets, index, delta),
                Refresh::Zone(zone) => {
                    move_item(zone.widgets_mut(&mut session.config), index, delta)
                }
            }
        };
        if changed {
            persist(&state, &deps);
            schedule_refresh(
                container.clone(),
                Rc::clone(&state),
                Rc::clone(&deps),
                refresh,
            );
        }
    });
}

fn schedule_refresh(
    container: WeakRef<gtk4::Box>,
    state: Rc<RefCell<Session>>,
    deps: Rc<Dependents>,
    refresh: Refresh,
) {
    gtk4::glib::idle_add_local_once(move || {
        let Some(container) = container.upgrade() else {
            return;
        };
        match refresh {
            Refresh::Dock => rebuild_dock_widgets(&container, &state, &deps),
            Refresh::Zone(zone) => rebuild_zone(&container, zone, &state, &deps),
        }
    });
}

fn labeled_switch(caption: &str, active: bool) -> (gtk4::Box, Switch) {
    let wrap = gtk4::Box::new(Orientation::Horizontal, 6);
    let label = Label::new(Some(caption));
    let switch = Switch::new();
    switch.set_active(active);
    switch.set_valign(Align::Center);
    wrap.append(&label);
    wrap.append(&switch);
    (wrap, switch)
}

fn small_button(label: &str, tooltip: &str) -> Button {
    let button = Button::with_label(label);
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button
}

fn clear_box(container: &gtk4::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn commit(
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
    mutate: impl FnOnce(&mut IskeleConfig),
) {
    {
        let mut session = state.borrow_mut();
        mutate(&mut session.config);
    }
    persist(state, deps);
}

fn persist(state: &Rc<RefCell<Session>>, deps: &Rc<Dependents>) {
    let (saved, path_text, config, callback) = {
        let mut session = state.borrow_mut();
        let path = session.path.clone();
        let saved = crate::model::apply_change(&mut session.config, &path, None, prepare_config);
        (
            saved,
            session.path.display().to_string(),
            session.config.clone(),
            session.on_change.clone(),
        )
    };
    if let Some(status) = deps.status.upgrade() {
        match &saved {
            Ok(()) => status.set_text(&format!("Saved {path_text}")),
            Err(err) => status.set_text(&format!("Could not save {path_text}: {err}")),
        }
    }
    sync_dependents(&config, deps);
    if let Some(callback) = callback {
        callback(&config);
    }
}

fn sync_dependents(config: &IskeleConfig, deps: &Dependents) {
    let magnified = config.magnification.enabled;
    if let Some(spin) = deps.max_scale.upgrade() {
        spin.set_sensitive(magnified);
    }
    if let Some(scale) = deps.max_scale_slider.upgrade() {
        scale.set_sensitive(magnified);
    }
    if let Some(spin) = deps.radius.upgrade() {
        spin.set_sensitive(magnified);
    }
    if let Some(scale) = deps.radius_slider.upgrade() {
        scale.set_sensitive(magnified);
    }
    let show_opacity = config.appearance.glass_mode != iskele_core::GlassMode::Matte;
    if let Some(spin) = deps.opacity.upgrade() {
        spin.set_sensitive(show_opacity);
    }
    if let Some(scale) = deps.opacity_slider.upgrade() {
        scale.set_sensitive(show_opacity);
    }
    let show_blur = config.appearance.glass_mode == iskele_core::GlassMode::Glass;
    if let Some(spin) = deps.blur.upgrade() {
        spin.set_sensitive(show_blur);
    }
    if let Some(scale) = deps.blur_slider.upgrade() {
        scale.set_sensitive(show_blur);
    }
    for (mode, btn_ref) in deps.glass_cards.borrow().iter() {
        if let Some(btn) = btn_ref.upgrade() {
            if *mode == config.appearance.glass_mode {
                btn.add_css_class("iskele-settings-visual-card-selected");
            } else {
                btn.remove_css_class("iskele-settings-visual-card-selected");
            }
        }
    }
    for (tid, btn_ref) in deps.theme_cards.borrow().iter() {
        if let Some(btn) = btn_ref.upgrade() {
            if *tid == config.appearance.theme_id {
                btn.add_css_class("iskele-settings-visual-card-selected");
            } else {
                btn.remove_css_class("iskele-settings-visual-card-selected");
            }
        }
    }
    if let Some(canvas) = deps.preview_canvas.upgrade() {
        canvas.queue_draw();
    }
    if let Some(summary) = deps.summary.upgrade() {
        summary.set_text(&appearance_summary(config));
    }
    if let Some(css) = preview_css(config) {
        deps.preview_css.load_from_string(&css);
    }
}
