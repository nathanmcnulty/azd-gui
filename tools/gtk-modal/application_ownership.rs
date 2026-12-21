use super::AppHandle;
use gtk::{gdk, glib, prelude::*, Button, Dialog, Entry, ResponseType, Window, WindowType};
use std::{
    cell::Cell,
    future::Future,
    rc::Rc,
    task::{Context, Waker},
    time::{Duration, Instant},
};
use tokio::time;

#[path = "../../src-tauri/src/application_ownership/admission/modal.rs"]
mod modal;
#[path = "../../src-tauri/src/application_ownership/admission/picker.rs"]
mod picker;

// A synthetic ticket leaves two seconds of virtual time. GTK progress and
// the watchdog always use real time, independent of Tokio's paused clock.
const REVIEW_LIFETIME: Duration = Duration::from_secs(300);
const REMAINING: Duration = Duration::from_secs(2);
const INPUT: &str = "fixture-only locator";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Escape,
    Close,
    DestroyParent,
    Drop,
    Timeout,
    LateAccept,
    Accept,
}

fn pump_until(mut condition: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let until = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(Instant::now() < until, "GTK event watchdog expired");
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn mapped_dialog() -> Option<Dialog> {
    let mut dialogs = Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<Dialog>().ok())
        .filter(|d| d.is_mapped());
    let first = dialogs.next();
    assert!(dialogs.next().is_none(), "multiple modals");
    first
}

fn escape(dialog: &Dialog) {
    let native = dialog.window().unwrap();
    native.focus(0);
    native.display().sync();
    for kind in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
        assert!(gdk::test_simulate_key(
            &native,
            1,
            1,
            *gdk::keys::constants::Escape,
            gdk::ModifierType::empty(),
            kind,
        ));
    }
    native.display().flush();
}

async fn exercise(confirming: bool, event: Event) {
    let parent = Window::new(WindowType::Toplevel);
    let gone = Rc::new(Cell::new(false));
    let observed = gone.clone();
    parent.connect_destroy(move |_| observed.set(true));
    parent.show_all();
    pump_until(|| parent.is_mapped());
    let app = AppHandle(parent.clone());
    let issued = time::Instant::now().into_std() - (REVIEW_LIFETIME - REMAINING);
    let mut host = Box::pin(modal::before_expiry(issued, async {
        if confirming {
            picker::confirm(&app, "Fixture review", "Approve", "No operation".into()).await
        } else {
            match picker::deployment_id(&app).await {
                Some(input) => {
                    assert_eq!(input, INPUT);
                    true
                }
                None => false,
            }
        }
    }));
    // Keep the host parked until the requested ordering has been established.
    assert!(host
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    pump_until(|| mapped_dialog().is_some());
    let dialog = mapped_dialog().unwrap();
    assert_eq!(dialog.transient_for().as_ref(), Some(&parent));
    assert!(dialog.is_modal());
    let entry = dialog
        .content_area()
        .children()
        .into_iter()
        .find_map(|w| w.downcast::<Entry>().ok());
    assert_eq!(entry.is_none(), confirming);
    if let Some(entry) = entry {
        entry.set_text(INPUT);
    }
    let destroyed = Rc::new(Cell::new(false));
    let observed = destroyed.clone();
    dialog.connect_destroy(move |_| observed.set(true));
    let escaped = Rc::new(Cell::new(false));
    let observed = escaped.clone();
    dialog.connect_key_press_event(move |_, key| {
        if key.keyval() == gdk::keys::constants::Escape {
            observed.set(true);
        }
        glib::Propagation::Proceed
    });
    let deleted = Rc::new(Cell::new(false));
    let observed = deleted.clone();
    dialog.connect_delete_event(move |_, _| {
        observed.set(true);
        glib::Propagation::Proceed
    });
    let accepted = Rc::new(Cell::new(false));
    let observed = accepted.clone();
    dialog.connect_response(move |_, answer| {
        if answer == ResponseType::Accept {
            observed.set(true);
        }
    });

    let mut remaining = Some(host);
    match event {
        Event::Escape => escape(&dialog),
        Event::Close => dialog.close(),
        Event::DestroyParent => {
            // SAFETY: GTK thread, no further queries on this parent or dialog.
            // GTK must tear down the transient child even without a response.
            unsafe { parent.destroy() };
        }
        Event::Drop => drop(remaining.take()),
        Event::Timeout => {
            time::advance(REMAINING + Duration::from_millis(100)).await;
            let deadline_check = time::Instant::now();
            assert_eq!(remaining.take().unwrap().await, None);
            assert_eq!(
                time::Instant::now(),
                deadline_check,
                "deadline was extended"
            );
        }
        Event::LateAccept | Event::Accept => {
            if event == Event::LateAccept {
                time::advance(REMAINING + Duration::from_millis(100)).await;
            }
            dialog
                .widget_for_response(ResponseType::Accept)
                .unwrap()
                .downcast::<Button>()
                .unwrap()
                .emit_clicked();
        }
    }
    pump_until(|| destroyed.get());
    if let Some(mut host) = remaining {
        let expected = match event {
            Event::Accept => Some(true),
            Event::LateAccept => None,
            _ => Some(false),
        };
        pump_until(|| {
            let result = host.as_mut().poll(&mut Context::from_waker(Waker::noop()));
            if let std::task::Poll::Ready(answer) = result {
                assert_eq!(answer, expected);
                true
            } else {
                false
            }
        });
    }
    assert_eq!(escaped.get(), event == Event::Escape);
    if event == Event::Close {
        assert!(deleted.get());
    }
    assert_eq!(
        accepted.get(),
        matches!(event, Event::Accept | Event::LateAccept)
    );
    assert_eq!(gone.get(), event == Event::DestroyParent);
    assert!(mapped_dialog().is_none());
    if event != Event::DestroyParent {
        parent.close();
        pump_until(|| gone.get());
    }
}

pub(super) async fn run() {
    for confirming in [false, true] {
        for event in [
            Event::Escape,
            Event::Close,
            Event::DestroyParent,
            Event::Drop,
            Event::Timeout,
            Event::LateAccept,
            Event::Accept,
        ] {
            eprintln!("GTK confirming={confirming} event={event:?}");
            exercise(confirming, event).await;
        }
    }
    println!("14 dialog cases passed");
}
