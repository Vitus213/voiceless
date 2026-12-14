//! All queues drained by one GPUI task share one notification. A permit is
//! retained across the gap between draining the queues and awaiting more work.
use std::sync::{Arc, mpsc};
use tokio::sync::Notify;

#[derive(Clone)]
pub(crate) struct Sender<T>(mpsc::Sender<T>, Arc<Notify>);

pub(crate) fn channel<T>(wake: &Arc<Notify>) -> (Sender<T>, mpsc::Receiver<T>) {
    let (tx, rx) = mpsc::channel();
    (Sender(tx, wake.clone()), rx)
}

impl<T> Sender<T> {
    pub(crate) fn send(&self, message: T) -> Result<(), mpsc::SendError<T>> {
        self.0.send(message)?;
        self.1.notify_one();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn queued_bursts_wake_the_consumer_even_before_it_waits() {
        let wake = Arc::new(Notify::new());
        let (events, rx) = channel(&wake);
        let (actions, tray) = channel(&wake);
        events.send("ready").unwrap();
        events.send("completed").unwrap();
        assert!(wake.notified().now_or_never().is_some());
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["ready", "completed"]);
        assert!(wake.notified().now_or_never().is_none());
        actions.send("open").unwrap();
        assert!(wake.notified().now_or_never().is_some());
        assert_eq!(tray.try_recv().unwrap(), "open");
    }
}
