//! The host owns the deadline. GTK owns the widgets and listens for loss of
//! the host receiver, including when the initiating command future is dropped.
use super::*;
use std::future::Future;
#[cfg(target_os = "linux")]
use tokio::sync::oneshot;
use tokio::time;

pub(in crate::application_ownership) async fn before_expiry<T>(
    issued: Instant,
    interaction: impl Future<Output = T>,
) -> Option<T> {
    let deadline = time::Instant::from_std(issued + REVIEW_LIFETIME);
    if time::Instant::now() >= deadline {
        return None;
    }
    // A ready response can win a timeout on the same poll. Check again
    // before returning anything to the caller, even an affirmative decision.
    time::timeout_at(deadline, interaction)
        .await
        .ok()
        .filter(|_| time::Instant::now() < deadline)
}

// Runs entirely on the GTK main context. The host awaits only the receiving
// end of reply. Dropping that end wakes this task without another UI event.
#[cfg(target_os = "linux")]
pub(super) async fn serve<T>(
    mut reply: oneshot::Sender<Option<T>>,
    destroyed: oneshot::Receiver<()>,
    response: impl Future<Output = Option<T>>,
    dismiss: impl FnOnce(),
) {
    let answer = tokio::select! {
        biased;
        _ = reply.closed() => None,
        _ = destroyed => None,
        answer = response => answer,
    };
    dismiss();
    let _ = reply.send(answer);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[tokio::test(start_paused = true)]
    async fn only_remaining_budget_is_available_and_late_accept_cannot_win() {
        for late in [false, true] {
            // Both cases use the same absolute lifetime. The second reply
            // is ready when the timer is polled, just beyond the deadline.
            let issued =
                time::Instant::now().into_std() - (REVIEW_LIFETIME - Duration::from_secs(4));
            let (send, receive) = oneshot::channel();
            let mut host = Box::pin(before_expiry(issued, receive));
            tokio::select! {
                biased;
                _ = &mut host => panic!("returned before the deadline"),
                _ = tokio::task::yield_now() => {}
            }
            time::advance(Duration::from_secs(5)).await;
            if late {
                send.send(true).unwrap();
            }
            tokio::select! {
                biased;
                result = &mut host => assert!(result.is_none()),
                _ = tokio::task::yield_now() => panic!("dialog was given a fresh lifetime"),
            }
        }
    }

    #[tokio::test]
    async fn destruction_and_caller_cancellation_dismiss_without_a_response() {
        for destroy in [false, true] {
            let (reply, mut host) = oneshot::channel();
            let (destroyed, event) = oneshot::channel();
            let (accept, response) = oneshot::channel::<bool>();
            let dismissed = Cell::new(0);
            let mut ui = Box::pin(serve(reply, event, async { response.await.ok() }, || {
                dismissed.set(dismissed.get() + 1);
            }));
            tokio::select! {
                biased;
                _ = &mut ui => panic!("dismissed an active dialog"),
                _ = tokio::task::yield_now() => {}
            }
            if destroy {
                destroyed.send(()).unwrap();
            } else {
                host.close();
            }
            // Cancellation must beat a concurrently ready affirmative reply.
            accept.send(true).unwrap();
            ui.await;
            assert_eq!(dismissed.get(), 1);
            assert_eq!(host.await.ok().flatten(), None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_closes_the_ui_channel_and_rejects_later_input() {
        let (reply, host) = oneshot::channel();
        let (_destroyed, event) = oneshot::channel();
        let (accept, response) = oneshot::channel::<bool>();
        let dismissed = Cell::new(false);
        let ui = serve(reply, event, async { response.await.ok() }, || {
            dismissed.set(true)
        });
        let (result, ()) = tokio::join!(before_expiry(Instant::now(), host), ui);
        assert!(result.is_none());
        assert!(dismissed.get());
        assert!(accept.send(true).is_err());
    }
}
