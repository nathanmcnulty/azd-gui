//! All widgets, signal handlers and dismissal stay on the GTK main thread.
use gtk::{prelude::*, Dialog, DialogFlags, Entry, Label, ResponseType, ScrolledWindow};
use std::{cell::Cell, rc::Rc};
use tauri::Manager;
use tokio::sync::oneshot;

pub(in crate::application_ownership) async fn deployment_id(
    app: &tauri::AppHandle,
) -> Option<String> {
    show(app, "Select an existing ARM deployment", "Verify ID", None).await
}

pub(in crate::application_ownership) async fn confirm(
    app: &tauri::AppHandle,
    title: &'static str,
    accept: &'static str,
    message: String,
) -> bool {
    show(app, title, accept, Some(message)).await.is_some()
}

async fn show(
    app: &tauri::AppHandle,
    title: &'static str,
    accept: &'static str,
    message: Option<String>,
) -> Option<String> {
    let window = app.get_webview_window("main")?;
    let (reply, receive) = oneshot::channel();
    app.run_on_main_thread(move || {
        gtk::glib::MainContext::default().spawn_local(async move {
            // The parent or the command may already have gone away while
            // this task was queued. Do not display a detached modal.
            if reply.is_closed() {
                return;
            }
            let Ok(parent) = window.gtk_window() else {
                return;
            };
            if !parent.is_realized() || !parent.is_visible() {
                return;
            }
            let dialog = Dialog::with_buttons(
                Some(title),
                Some(&parent),
                DialogFlags::MODAL | DialogFlags::DESTROY_WITH_PARENT,
                &[
                    ("Cancel", ResponseType::Cancel),
                    (accept, ResponseType::Accept),
                ],
            );
            dialog.set_default_response(ResponseType::Cancel);
            // Destruction with the parent need not emit a dialog response.
            let (notify, destroyed) = oneshot::channel();
            let notify = Rc::new(Cell::new(Some(notify)));
            let signal = notify.clone();
            dialog.connect_destroy(move |_| {
                if let Some(tx) = signal.take() {
                    let _ = tx.send(());
                }
            });
            let content = dialog.content_area();
            content.set_spacing(12);
            content.set_border_width(16);
            let entry = if let Some(text) = message {
                let label = Label::new(Some(&text));
                label.set_line_wrap(true);
                label.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
                label.set_xalign(0.0);
                let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
                scroll.set_min_content_width(540);
                scroll.set_min_content_height(320);
                scroll.add(&label);
                content.add(&scroll);
                None
            } else {
                content.add(&Label::new(Some(
                    "Paste the full deployment resource ID for this resource group.",
                )));
                let entry = Entry::new();
                entry.set_width_chars(68);
                entry.set_placeholder_text(Some(
                    "/subscriptions/…/resourceGroups/…/providers/Microsoft.Resources/deployments/…",
                ));
                content.add(&entry);
                Some(entry)
            };
            content.show_all();
            if let Some(entry) = &entry {
                entry.grab_focus();
            }
            super::modal::serve(
                reply,
                destroyed,
                async {
                    // Escape and window close produce non-accept responses.
                    if dialog.run_future().await != ResponseType::Accept || !parent.is_realized() {
                        return None;
                    }
                    Some(
                        entry
                            .as_ref()
                            .map(|field| field.text().to_string())
                            .unwrap_or_default(),
                    )
                },
                || {
                    // Parent destruction has already dismissed the dialog.
                    if notify.take().is_some() {
                        dialog.hide();
                        dialog.close();
                    }
                },
            )
            .await;
        });
    })
    .ok()?;
    receive.await.ok().flatten()
}
