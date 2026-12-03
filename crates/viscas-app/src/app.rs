//! Application setup: app-level actions and dialogs (key bindings are
//! dispatched by `keymap::live`).

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::ctx::AppCtx;
use crate::{prefs_window, settings, window};

pub const APP_ID: &str = "io.github.ancarsenat.Viscas";

/// GResource path of the embedded icons (hicolor layout below it).
const ICON_RESOURCE_PATH: &str = "/io/github/ancarsenat/Viscas/icons";

/// Registers the embedded app icon with the icon theme and makes it the
/// default window icon. Works wherever the binary runs; an installed
/// copy (see the README) only matters to the desktop's launcher and task
/// bar, which find the icon through the `.desktop` file.
pub fn install_icon() {
    register_resources();
    if let Some(display) = gtk::gdk::Display::default() {
        let theme = gtk::IconTheme::for_display(&display);
        theme.add_resource_path(ICON_RESOURCE_PATH);
        if !theme.has_icon(APP_ID) {
            gtk::glib::g_warning!("viscas", "the embedded app icon was not found");
        }
    }
    gtk::Window::set_default_icon_name(APP_ID);
}

/// Registers the embedded GResource bundle (once per process).
fn register_resources() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        gio::resources_register_include!("viscas.gresource").expect("embedded resources are valid");
    });
}

/// Creates the application with all actions and accelerators installed.
pub fn build() -> gtk::Application {
    let app = gtk::Application::builder().application_id(APP_ID).build();
    // One context for the application, shared by every window.
    let ctx = AppCtx::new();
    let startup_ctx = ctx.clone();
    app.connect_startup(move |app| setup(app, &startup_ctx));
    // Finish document saves and remember the export settings, write a
    // pending automatic preferences save, then tear the UI down while the
    // main loop and thread-locals still exist.
    let shutdown_ctx = ctx.clone();
    app.connect_shutdown(move |_| {
        crate::doc_ui::shutdown();
        crate::export::shutdown();
        settings::flush(&shutdown_ctx);
        teardown();
    });
    app.connect_activate(move |app| {
        let window = app
            .active_window()
            .unwrap_or_else(|| window::build(app, &ctx).upcast());
        window.present();
    });
    app
}

/// Destroys every window and releases the GTK objects held in
/// thread-locals.
///
/// Without this, objects that outlive `main` (the export dialog kept in a
/// thread-local, a window left open by `app.quit`) are finalized while the
/// thread-locals are destroyed after `main` returns; their `destroy`
/// handlers then touch thread-locals that are already gone, which panics
/// inside a GTK callback and aborts the process.
fn teardown() {
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            window.destroy();
        }
    }
    crate::editors::console::style::shutdown();
    crate::theme::shutdown();
    settings::shutdown();
}

fn setup(app: &gtk::Application, ctx: &AppCtx) {
    install_icon();
    settings::init(ctx);
    crate::intellisense::register_keys();
    crate::keymap::live::bind(ctx);
    crate::doc_ui::connect_prefs(ctx);

    // Quit goes through the window's close flow: one save prompt for the
    // shared document; Cancel aborts the whole quit.
    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &gtk::Application, _, _| {
            // Always through a main window's quit-request (its save prompt),
            // even when a dialog is active. Without a main window there is
            // no document UI to ask through: do nothing rather than quit
            // without the prompt.
            let main = app
                .active_window()
                .and_downcast::<gtk::ApplicationWindow>()
                .or_else(|| {
                    app.windows()
                        .into_iter()
                        .find_map(|w| w.downcast::<gtk::ApplicationWindow>().ok())
                });
            match main {
                Some(w) => {
                    if let Err(e) = WidgetExt::activate_action(&w, "win.quit-request", None) {
                        glib::g_warning!("viscas", "quit: {e}");
                    }
                }
                None => glib::g_debug!("viscas", "quit: no main window"),
            }
        })
        .build();
    let about = gio::ActionEntry::builder("about")
        .activate(|app: &gtk::Application, _, _| show_about(app))
        .build();
    let shortcuts = gio::ActionEntry::builder("shortcuts")
        .activate(|app: &gtk::Application, _, _| show_shortcuts(app))
        .build();
    let prefs_ctx = ctx.clone();
    let preferences = gio::ActionEntry::builder("preferences")
        .activate(move |app: &gtk::Application, _, _| prefs_window::present(app, &prefs_ctx, None))
        .build();
    app.add_action_entries([quit, about, shortcuts, preferences]);
}

fn show_about(app: &gtk::Application) {
    let icon = gtk::gdk::Display::default()
        .filter(|d| gtk::IconTheme::for_display(d).has_icon(APP_ID))
        .map_or("accessories-calculator", |_| APP_ID);
    let repo = env!("CARGO_PKG_REPOSITORY");
    let dialog = gtk::AboutDialog::builder()
        .program_name("Viscas")
        .logo_icon_name(icon)
        .comments("Visual computer algebra workstation")
        .version(env!("CARGO_PKG_VERSION"))
        .authors(["The Viscas contributors"])
        .website(repo)
        .license_type(gtk::License::Custom)
        .license(
            "Licensed under either of the Apache License 2.0 or the MIT license, at your option.",
        )
        .modal(true)
        .build();
    dialog.set_icon_name(Some(APP_ID));
    dialog.set_transient_for(app.active_window().as_ref());
    dialog.present();
}

/// Temporary shortcuts overview until a proper shortcuts dialog exists.
fn show_shortcuts(app: &gtk::Application) {
    let dialog = gtk::AlertDialog::builder()
        .message("Keyboard Shortcuts")
        .detail(crate::keymap::live::overview())
        .buttons(["Close"])
        .modal(true)
        .build();
    dialog.show(app.active_window().as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The icon theme looks icons up as `<resource path>/<size>/apps/<id>`.
    #[test]
    fn icons_are_embedded_in_the_hicolor_layout() {
        register_resources();
        for name in [APP_ID.to_owned(), format!("{APP_ID}-symbolic")] {
            let path = format!("{ICON_RESOURCE_PATH}/scalable/apps/{name}.svg");
            let data = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE)
                .unwrap_or_else(|e| panic!("{path}: {e}"));
            assert!(data.starts_with(b"<svg"), "{path}");
        }
    }
}
