use std::fmt::Write;

use gtk::glib;
use gtk::prelude::*;
use stickle_core::{Color, MAX_FONT_SIZE, MIN_FONT_SIZE};

pub fn load() {
    let mut css = include_str!("style.css").to_owned();
    for size in MIN_FONT_SIZE..=MAX_FONT_SIZE {
        // Points, not pixels, so that the desktop's text size setting counts.
        let _ = writeln!(
            css,
            "textview.{} {{ font-size: {size}pt; }}",
            font_class(size)
        );
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

pub fn font_class(size: u32) -> String {
    format!("font-{size}")
}

pub fn set_color(widget: &impl IsA<gtk::Widget>, color: Color) {
    for other in Color::ALL {
        widget.remove_css_class(other.name());
    }
    widget.add_css_class(color.name());
}

/// Keeps the "dark" class on a window in step with the desktop's style.
pub fn follow_dark(window: &impl IsA<gtk::Widget>) {
    let update = |window: &gtk::Widget, style: &adw::StyleManager| {
        if style.is_dark() {
            window.add_css_class("dark");
        } else {
            window.remove_css_class("dark");
        }
    };
    let style = adw::StyleManager::default();
    let window = window.upcast_ref::<gtk::Widget>();
    update(window, &style);
    let handler = style.connect_dark_notify(glib::clone!(
        #[weak]
        window,
        move |style| update(&window, style)
    ));
    let handler = std::cell::Cell::new(Some(handler));
    window.connect_destroy(move |_| {
        if let Some(handler) = handler.take() {
            adw::StyleManager::default().disconnect(handler);
        }
    });
}
