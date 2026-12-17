//! Optional top status strip and Dynamic Island window.

use crate::widget_worker::WidgetWorker;
use crate::widgets_bar::WidgetsBar;
use gdk4_x11::X11Surface;
use gtk4::prelude::*;
use iskele_core::{
    MonitorInfo, Rect, TopStripConfig, WidgetId, WidgetPlacement, WidgetSnapshot, WindowId,
};
use iskele_x11::X11Shell;
use std::collections::HashMap;
use std::rc::Rc;

/// Top status bar hosting left/center (Dynamic Island)/right widget bars.
pub struct TopStripWindow {
    window: gtk4::ApplicationWindow,
    left_bar: WidgetsBar,
    center_bar: WidgetsBar,
    right_bar: WidgetsBar,
    center_box: gtk4::Box,
    height_px: u32,
}

impl TopStripWindow {
    /// Creates the top strip window (initially hidden unless `config.enabled` is true).
    pub fn new(
        app: &gtk4::Application,
        config: &TopStripConfig,
        worker: &Rc<WidgetWorker>,
        shell: &Rc<X11Shell>,
        monitor: &MonitorInfo,
    ) -> Self {
        let left_bar = WidgetsBar::new(
            &placements_for(&config.left_widgets, false),
            gtk4::Orientation::Horizontal,
            gtk4::PositionType::Bottom,
            worker,
        );
        let center_bar = WidgetsBar::new(
            &placements_for(&config.center_widgets, true),
            gtk4::Orientation::Horizontal,
            gtk4::PositionType::Bottom,
            worker,
        );
        let right_bar = WidgetsBar::new(
            &placements_for(&config.right_widgets, false),
            gtk4::Orientation::Horizontal,
            gtk4::PositionType::Bottom,
            worker,
        );

        let root_box = gtk4::CenterBox::new();
        root_box.add_css_class("iskele-top-strip");
        root_box.set_start_widget(Some(left_bar.widget()));

        let center_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .margin_top(2)
            .margin_bottom(2)
            .build();
        if config.dynamic_island {
            center_box.add_css_class("iskele-island");
        }
        center_box.append(center_bar.widget());
        root_box.set_center_widget(Some(&center_box));
        root_box.set_end_widget(Some(right_bar.widget()));

        let height_i32 = i32::try_from(config.height_px.max(24)).unwrap_or(30);
        let width_i32 = i32::try_from(monitor.geometry.width).unwrap_or(1280);

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("İskele Top Strip")
            .decorated(false)
            .resizable(false)
            .default_width(width_i32)
            .default_height(height_i32)
            .child(&root_box)
            .build();
        window.add_css_class("iskele-window");

        let mon_clone = monitor.clone();
        let height_u32 = config.height_px.max(24);
        let shell_clone = Rc::clone(shell);
        window.connect_realize(move |win| {
            sync_top_strip_x11(win, &shell_clone, &mon_clone, height_u32);
        });

        let strip = Self {
            window,
            left_bar,
            center_bar,
            right_bar,
            center_box,
            height_px: height_u32,
        };
        strip.set_visible(config.enabled);
        strip
    }

    pub fn set_visible(&self, visible: bool) {
        if visible {
            self.window.present();
        } else {
            self.window.set_visible(false);
        }
    }

    pub fn apply_config(
        &mut self,
        config: &TopStripConfig,
        worker: &Rc<WidgetWorker>,
        shell: &X11Shell,
        monitor: &MonitorInfo,
    ) {
        self.height_px = config.height_px.max(24);
        self.left_bar
            .set_placements(&placements_for(&config.left_widgets, false), worker);
        self.center_bar
            .set_placements(&placements_for(&config.center_widgets, true), worker);
        self.right_bar
            .set_placements(&placements_for(&config.right_widgets, false), worker);

        if config.dynamic_island {
            self.center_box.add_css_class("iskele-island");
        } else {
            self.center_box.remove_css_class("iskele-island");
        }

        self.set_visible(config.enabled);
        if config.enabled {
            sync_top_strip_x11(&self.window, shell, monitor, self.height_px);
        }
    }

    pub fn update_snapshots<S: std::hash::BuildHasher>(
        &self,
        snapshots: &HashMap<WidgetId, WidgetSnapshot, S>,
    ) {
        self.left_bar.update_snapshots(snapshots);
        self.center_bar.update_snapshots(snapshots);
        self.right_bar.update_snapshots(snapshots);
    }
}

fn sync_top_strip_x11(
    win: &gtk4::ApplicationWindow,
    shell: &X11Shell,
    monitor: &MonitorInfo,
    logical_height_px: u32,
) {
    let scale = win.scale_factor().max(1);
    let scale_u32 = u32::try_from(scale).unwrap_or(1);
    let logical_w = (i32::try_from(monitor.geometry.width).unwrap_or(1280) / scale).max(200);
    let logical_h = i32::try_from(logical_height_px).unwrap_or(30);
    win.set_default_size(logical_w, logical_h);

    if let Some(surface) = win.surface()
        && let Ok(x11_surf) = surface.downcast::<X11Surface>()
        && let Ok(xid) = u32::try_from(x11_surf.xid())
    {
        let wid = WindowId(xid);
        let phys_height = logical_height_px.saturating_mul(scale_u32);
        let _ = shell.configure_dock_window(wid);
        let rect = Rect {
            x: monitor.geometry.x,
            y: monitor.geometry.y,
            width: monitor.geometry.width,
            height: phys_height,
        };
        let _ = shell.move_resize_window(wid, rect);
        let _ = shell.set_top_strip_strut(wid, monitor, phys_height);
    }
}

fn placements_for(ids: &[WidgetId], compact: bool) -> Vec<WidgetPlacement> {
    ids.iter()
        .map(|&id| WidgetPlacement {
            id,
            enabled: true,
            compact,
            settings: iskele_core::WidgetPlacement::default().settings,
        })
        .collect()
}
