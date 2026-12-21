//! Standalone Xvfb probe. Only Tauri's parent lookup and handoff are replaced.
//! GTK, the GLib queue, both dialogs and the Tokio deadline are real.
extern crate self as tauri;

use gtk::{glib, prelude::*, Window};

mod application_ownership;

struct AppHandle(Window);

trait Manager {
    fn get_webview_window(&self, name: &str) -> Option<Self>
    where
        Self: Sized;
}

impl Manager for AppHandle {
    fn get_webview_window(&self, name: &str) -> Option<Self> {
        (name == "main").then(|| Self(self.0.clone()))
    }
}

impl AppHandle {
    fn gtk_window(&self) -> Result<Window, ()> {
        Ok(self.0.clone())
    }

    fn run_on_main_thread(&self, callback: impl FnOnce() + 'static) -> Result<(), ()> {
        assert!(gtk::is_initialized_main_thread());
        callback();
        Ok(())
    }
}

fn main() {
    assert_eq!(std::env::var("AZD_GUI_GTK_FIXTURE").as_deref(), Ok("xvfb"));
    gtk::init().expect("GTK requires the isolated X display");
    assert!(glib::MainContext::default().is_owner());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    runtime.block_on(application_ownership::run());
    assert!(Window::list_toplevels().iter().all(|w| !w.is_visible()));
    assert!(std::fs::read_dir(".").unwrap().next().is_none());
}
