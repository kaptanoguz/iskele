//! GTK 4.14 settings window. Widget construction stays behind the public builders.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Once;

use gtk4::gdk::prelude::SurfaceExt;
use gtk4::glib::WeakRef;
use gtk4::glib::object::IsA;
use gtk4::prelude::{
    BoxExt, ButtonExt, EditableExt, EntryExt, GtkWindowExt, NativeExt, ObjectExt, WidgetExt,
};
use gtk4::{
    Align, Application, ApplicationWindow, Button, DropDown, Label, Orientation, PolicyType,
    ScrolledWindow, SpinButton, Stack, StackSidebar, StackSwitcher, Switch,
};
use iskele_core::{IskeleConfig, WidgetId, WidgetPlacement};

use crate::model::{
    ControlKind, FieldId, StripZone, ThemeChoice, add_zone_widget, appearance_summary,
    choice_index, choice_labels, icon_pack_text, move_item, number_spec, number_value,
    prepare_config, preview_css, remove_zone_widget, sections, set_choice, set_icon_pack,
    set_number, set_toggle, theme_catalog, toggle_value, use_sidebar, widget_label,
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
  min-height: 84px;
  padding: 16px;
  margin-top: 4px;
}
.iskele-status {
  font-size: 12px;
}
.iskele-settings-switcher {
  padding: 6px 12px;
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
    radius: WeakRef<SpinButton>,
    opacity: WeakRef<SpinButton>,
    blur: WeakRef<SpinButton>,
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
        radius: WeakRef::new(),
        opacity: WeakRef::new(),
        blur: WeakRef::new(),
        summary: WeakRef::new(),
        preview_css: gtk4::CssProvider::new(),
        status: WeakRef::new(),
    });
    attach_provider(&deps.preview_css, gtk4::STYLE_PROVIDER_PRIORITY_USER);

    let window = ApplicationWindow::builder()
        .application(app)
        .title("İskele Settings")
        .default_width(880)
        .default_height(680)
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
    if section.id == "appearance" {
        page.append(&build_preview(deps));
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
    let spin = SpinButton::with_range(spec.min, spec.max, spec.step);
    spin.set_digits(spec.digits);
    spin.set_numeric(true);
    spin.set_value(number_value(&state.borrow().config, control.field));
    spin.set_width_chars(7);
    spin.set_tooltip_text(Some(control.title));
    spin.add_css_class(&field_class(control.field));
    match control.field {
        FieldId::MaxScale => deps.max_scale.set(Some(&spin)),
        FieldId::RadiusPx => deps.radius.set(Some(&spin)),
        FieldId::Opacity => deps.opacity.set(Some(&spin)),
        FieldId::BlurRadius => deps.blur.set(Some(&spin)),
        _ => {}
    }
    let field = control.field;
    let state = Rc::clone(state);
    let deps = Rc::clone(deps);
    spin.connect_value_changed(move |spin| {
        let value = spin.value();
        commit(&state, &deps, |config| set_number(config, field, value));
    });
    card.append(&preference_row(control.title, control.subtitle, &spin));
}

fn add_text_row(
    card: &gtk4::Box,
    control: &crate::model::ControlSpec,
    state: &Rc<RefCell<Session>>,
    deps: &Rc<Dependents>,
) {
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

fn build_preview(deps: &Dependents) -> gtk4::Box {
    let wrap = gtk4::Box::new(Orientation::Vertical, 8);
    let preview = gtk4::Box::new(Orientation::Vertical, 4);
    preview.add_css_class("iskele-dock");
    preview.add_css_class("iskele-preview");
    let sample = Label::new(Some("Dock"));
    sample.set_halign(Align::Start);
    preview.append(&sample);
    wrap.append(&preview);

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
        | FieldId::LaunchBounce
        | FieldId::RestoreBounce
        | FieldId::AttentionBounce
        | FieldId::DurationMs
        | FieldId::Theme
        | FieldId::GlassMode
        | FieldId::Opacity
        | FieldId::BlurRadius
        | FieldId::IconPack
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

    let top = gtk4::Box::new(Orientation::Horizontal, 12);
    let name = Label::new(Some(widget_label(placement.id)));
    name.set_halign(Align::Start);
    name.set_hexpand(true);
    name.add_css_class("heading");
    top.append(&name);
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
    if let Some(spin) = deps.radius.upgrade() {
        spin.set_sensitive(magnified);
    }
    if let Some(spin) = deps.opacity.upgrade() {
        spin.set_sensitive(config.appearance.glass_mode != iskele_core::GlassMode::Matte);
    }
    if let Some(spin) = deps.blur.upgrade() {
        spin.set_sensitive(config.appearance.glass_mode == iskele_core::GlassMode::Glass);
    }
    if let Some(summary) = deps.summary.upgrade() {
        summary.set_text(&appearance_summary(config));
    }
    if let Some(css) = preview_css(config) {
        deps.preview_css.load_from_string(&css);
    }
}
