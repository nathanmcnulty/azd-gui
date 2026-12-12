//! Linux native text entry. Only the main window owns the modal. No IPC.
use gtk::{prelude::*, Dialog, DialogFlags, Entry, Label, ResponseType};
use tauri::Manager;

pub(super) async fn deployment_id(app: &tauri::AppHandle) -> Option<String> {
    let window = app.get_webview_window("main")?;
    let (send, receive) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let Ok(parent) = window.gtk_window() else {
            return;
        };
        gtk::glib::MainContext::default().spawn_local(async move {
            let dialog = Dialog::with_buttons(
                Some("Select an existing ARM deployment"),
                Some(&parent),
                DialogFlags::MODAL | DialogFlags::DESTROY_WITH_PARENT,
                &[
                    ("Cancel", ResponseType::Cancel),
                    ("Verify ID", ResponseType::Accept),
                ],
            );
            dialog.set_default_response(ResponseType::Cancel);
            let content = dialog.content_area();
            content.set_spacing(12);
            content.set_border_width(16);
            content.add(&Label::new(Some(
                "Paste the full deployment resource ID for this resource group.",
            )));
            let entry = Entry::new();
            entry.set_width_chars(68);
            entry.set_placeholder_text(Some(
                "/subscriptions/…/resourceGroups/…/providers/Microsoft.Resources/deployments/…",
            ));
            content.add(&entry);
            content.show_all();
            entry.grab_focus();
            let result = (dialog.run_future().await == ResponseType::Accept)
                .then(|| entry.text().to_string());
            dialog.close();
            let _ = send.send(result);
        });
    })
    .ok()?;
    receive.await.ok().flatten()
}
