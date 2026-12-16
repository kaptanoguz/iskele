//! Builds the settings window on the GTK main thread.
//!
//! Cargo's default test harness runs cases off the main thread, which GTK 4
//! rejects. This binary is the process main. CI has no display, so init is
//! skipped instead of failing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk4::gio::prelude::{ApplicationExt, ListModelExt};
use gtk4::glib::prelude::Cast;
use gtk4::prelude::{GtkWindowExt, WidgetExt};
use gtk4::{Application, DropDown, Stack, Switch, Widget};
use iskele_core::IskeleConfig;
use iskele_settings_ui::build_settings_window_at;

fn main() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("skip: no display, GTK settings window was not constructed");
        return;
    }
    if gtk4::init().is_err() {
        eprintln!("skip: GTK could not initialize");
        return;
    }

    let app = Application::builder()
        .application_id("io.github.kaptanoguz.iskele.settings.test")
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    if let Err(err) = app.register(None::<&gtk4::gio::Cancellable>) {
        eprintln!("skip: GTK application did not register: {err}");
        return;
    }
    let dir = std::env::temp_dir().join(format!("iskele-settings-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("config.toml");
    let seen = Arc::new(AtomicBool::new(false));
    let seen_flag = Arc::clone(&seen);
    let window = build_settings_window_at(
        &app,
        IskeleConfig::default(),
        Some(Box::new(move |_config| {
            seen_flag.store(true, Ordering::SeqCst);
        })),
        path.clone(),
    );

    check(
        window.title().as_deref() == Some("İskele Settings"),
        "window title",
    );
    check(!path.exists(), "construction must not write the config");

    let root: &Widget = window.upcast_ref();
    check(
        find_with_class(root, "iskele-settings-stack").is_some(),
        "settings stack",
    );
    check(
        find_with_class(root, "iskele-settings-sidebar").is_some(),
        "sidebar",
    );
    check(
        find_with_class(root, "iskele-settings-switcher").is_some(),
        "narrow switcher",
    );
    let stack = find_with_class(root, "iskele-settings-stack")
        .and_then(|widget| widget.downcast::<Stack>().ok())
        .expect("stack type");
    for name in [
        "position",
        "size",
        "appearance",
        "widgets",
        "top-strip",
        "cinnamon",
    ] {
        check(
            stack.child_by_name(name).is_some(),
            &format!("missing page {name}"),
        );
    }

    let summary = find_with_class(root, "iskele-appearance-summary").expect("appearance summary");
    let summary = summary.downcast::<gtk4::Label>().expect("summary label");
    let summary_text = summary.label();
    check(
        summary_text.contains("opacity"),
        &format!("summary text {summary_text}"),
    );

    let theme = find_by_tooltip(root, "Theme").expect("theme dropdown");
    let theme = theme.downcast::<DropDown>().expect("theme dropdown type");
    let theme_count = theme.model().map_or(0, |model| model.n_items());
    check(theme_count > 0, "theme selector is empty");

    let hide = find_by_tooltip(root, "Hide for fullscreen").expect("fullscreen switch");
    let hide = hide.downcast::<Switch>().expect("fullscreen switch type");
    check(hide.is_active(), "fullscreen hide defaults on");
    hide.set_active(false);
    check(seen.load(Ordering::SeqCst), "on_change callback");
    check(path.exists(), "save_config wrote the file");
    let body = std::fs::read_to_string(&path).expect("read config");
    check(
        body.contains("hide_for_fullscreen = false"),
        &format!("saved config missing flag:\n{body}"),
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn find_with_class(widget: &Widget, class_name: &str) -> Option<Widget> {
    if widget.has_css_class(class_name) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_with_class(&current, class_name) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_by_tooltip(widget: &Widget, tooltip: &str) -> Option<Widget> {
    if widget.tooltip_text().as_deref() == Some(tooltip) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_by_tooltip(&current, tooltip) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn check(condition: bool, message: &str) {
    assert!(condition, "{message}");
}
