//! The daemon's event stream: `GET /api/events`, a `text/event-stream` whose
//! first message is a snapshot of the status and then one message per event
//! line (`voiceless stream --json`, `voiceless ctl watch`).
//!
//! The feed runs on its own thread. It hands the window every line and
//! reconnects on its own: a daemon restart changes the console token, which
//! it reads again from the console shell.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::client::{ConsoleClient, Stream};

/// How often a reconnect wait looks whether the window is still there.
const STOP_SLICE: Duration = Duration::from_millis(200);
const CLOSED: &str = "the event stream closed";
const WRONG_TOKEN: &str = "missing or wrong console token";

/// Reuse both buffers across events. Only a blank line commits a message.
fn read_events(mut reader: impl std::io::BufRead, stop: &AtomicBool, mut emit: impl FnMut(&str)) {
    let mut line = String::new();
    let mut data = String::new();
    loop {
        line.clear();
        if !matches!(reader.read_line(&mut line), Ok(1..)) || stop.load(Ordering::Relaxed) {
            return;
        }
        let row = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(&line);
        for field in row.split('\r') {
            if field.is_empty() {
                if data.pop().is_some() && !data.is_empty() {
                    emit(&data);
                }
                data.clear();
            } else if let Some(value) = field.strip_prefix("data:") {
                data.push_str(value.strip_prefix(' ').unwrap_or(value));
                data.push('\n');
            } else if field == "data" {
                data.push('\n');
            }
        }
    }
}

/// What the feed hands to the window.
#[derive(Debug, Clone, PartialEq)]
pub enum FeedMsg {
    /// One message of the stream: a `snapshot` first, then events.
    Line(Value),
    /// The stream ended or could not be opened. The feed reconnects by
    /// itself; the window shows that it is no longer live.
    Disconnected { error: String },
}

/// The wait before the next connection attempt: a second, doubling to 30.
#[derive(Debug, Default)]
struct Backoff {
    delay: Option<Duration>,
}

impl Backoff {
    fn reset(&mut self) {
        self.delay = None;
    }

    fn next(&mut self) -> Duration {
        let delay = self.delay.map_or(Duration::from_secs(1), |delay| {
            (delay * 2).min(Duration::from_secs(30))
        });
        self.delay = Some(delay);
        delay
    }
}

type Wait = Box<dyn FnMut(Duration) + Send>;

/// Serves one window from the daemon's event stream.
pub struct EventFeed {
    client: ConsoleClient,
    backoff: Backoff,
    tx: crate::inbox::Sender<FeedMsg>,
    stop: Arc<AtomicBool>,
    wait: Wait,
}

/// Ends the feed thread: it stops once this handle is dropped (or `stop`
/// is called).
#[derive(Debug)]
pub struct FeedStop(Arc<AtomicBool>);

impl FeedStop {
    /// Ends the feed thread.
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Drop for FeedStop {
    fn drop(&mut self) {
        self.stop();
    }
}

impl EventFeed {
    /// Whether the window asked the feed to end.
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// `stop` ends the feed: between two streams within a fifth of a second,
    /// during a stream at its next line (the console keeps it alive every
    /// 15 s).
    fn new(
        client: ConsoleClient,
        tx: crate::inbox::Sender<FeedMsg>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            client,
            backoff: Backoff::default(),
            tx,
            stop,
            wait: Box::new(thread::sleep),
        }
    }

    /// Serves the window until it is stopped, reconnecting on its own.
    fn run(mut self) {
        let stop = self.stop.clone();
        self.wait = Box::new(move |wait| {
            let mut waited = Duration::ZERO;
            while !stop.load(Ordering::Relaxed) && waited < wait {
                let slice = wait.saturating_sub(waited).min(STOP_SLICE);
                thread::sleep(slice);
                waited += slice;
            }
        });
        while !self.stopped() {
            self.step();
        }
    }

    /// Serves one stream from its opening to its end, then waits as long as
    /// the backoff asks.
    pub fn step(&mut self) {
        let error = self.attempt();
        self.tx.send(FeedMsg::Disconnected { error }).ok();
        let wait = self.backoff.next();
        (self.wait)(wait);
    }

    /// Serves one stream to its end and says why it ended.
    fn attempt(&mut self) -> String {
        let mut can_refresh = true;
        loop {
            if self.stopped() {
                return CLOSED.to_owned();
            }
            match self.client.open_events() {
                Ok(stream) if stream.status == 200 => {
                    self.backoff.reset();
                    self.drain(stream);
                    return CLOSED.to_owned();
                }
                // The daemon restarted and expects a new token: read it and
                // open the stream again at once.
                Ok(stream) if stream.status == 403 && can_refresh => {
                    can_refresh = false;
                    match self.client.refresh_token() {
                        Ok(true) => continue,
                        Ok(false) => return WRONG_TOKEN.to_owned(),
                        Err(error) => return error.message,
                    }
                }
                Ok(stream) if stream.status == 403 => return WRONG_TOKEN.to_owned(),
                Ok(stream) => return refusal(stream.status),
                Err(error) => return error.message,
            }
        }
    }

    fn drain(&mut self, stream: Stream) {
        read_events(stream.reader, &self.stop, |payload| {
            if let Ok(value) = serde_json::from_str(payload) {
                let _ = self.tx.send(FeedMsg::Line(value));
            }
        });
    }
}

/// Why a stream that did not open with 200 will not answer this client.
fn refusal(status: u16) -> String {
    match status {
        503 => "the daemon is not running".to_owned(),
        status => format!("the event stream answered HTTP {status}"),
    }
}

/// Starts the feed on its own thread. It ends once the returned handle is
/// dropped; the channel closes with it.
pub fn spawn_feed(
    client: ConsoleClient,
    wake: &Arc<tokio::sync::Notify>,
) -> (mpsc::Receiver<FeedMsg>, FeedStop) {
    let (tx, rx) = crate::inbox::channel(wake);
    let stop = FeedStop(Arc::new(AtomicBool::new(false)));
    let feed = EventFeed::new(client, tx, Arc::clone(&stop.0));
    thread::Builder::new()
        .name("voiceless-events".to_owned())
        .spawn(move || feed.run())
        .expect("a thread can be started");
    (rx, stop)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;
    use crate::api::client::{ConsoleClient, Endpoint};
    use crate::api::fake::{Answer, FakeConsole, Script};

    const BASE: &str = "http://127.0.0.1:8790";
    const SHELL: &str =
        "<!doctype html><html><head><meta name=\"voiceless-token\" content=\"tok_2-def\">";
    const SNAPSHOT_LINE: &str = "data: {\"type\":\"snapshot\",\"status\":{\"runtime_id\":\"rt-1\",\"event_sequence\":4,\"state\":\"idle\",\"paused\":false},\"default_mode\":\"dictation\"}";

    fn snapshot() -> FeedMsg {
        FeedMsg::Line(json!({
            "type": "snapshot",
            "status": {"runtime_id": "rt-1", "event_sequence": 4, "state": "idle", "paused": false},
            "default_mode": "dictation",
        }))
    }

    fn client(fake: Arc<FakeConsole>) -> ConsoleClient {
        ConsoleClient::new(
            Endpoint {
                base: BASE.to_owned(),
                token: "tok_1".to_owned(),
            },
            fake,
        )
    }

    /// A feed that records how long it would wait instead of waiting.
    fn feed(
        fake: Arc<FakeConsole>,
    ) -> (
        EventFeed,
        Arc<Mutex<Vec<Duration>>>,
        mpsc::Receiver<FeedMsg>,
    ) {
        let (tx, rx) = crate::inbox::channel(&Default::default());
        let waits = Arc::new(Mutex::new(Vec::new()));
        let mut feed = EventFeed::new(client(fake), tx, Arc::new(AtomicBool::new(false)));
        feed.wait = Box::new({
            let waits = waits.clone();
            move |wait| waits.lock().unwrap().push(wait)
        });
        (feed, waits, rx)
    }

    /// Everything the feed sent so far, oldest first.
    fn sent(rx: &mpsc::Receiver<FeedMsg>) -> Vec<FeedMsg> {
        rx.try_iter().collect()
    }

    fn closed() -> FeedMsg {
        FeedMsg::Disconnected {
            error: CLOSED.to_owned(),
        }
    }

    fn one_second() -> Duration {
        Duration::from_secs(1)
    }

    #[test]
    fn sse_parser_joins_data_lines_and_ignores_comments() {
        let input = b"data: {\"type\":\"snapshot\"}\r\n\r\n: keep-alive\r\ndata: a\r\ndata: b\r\n\r\nid: 7\ndata: pending\ndata\ndata: end\n\ndata: incomplete\n";
        for size in [1, 18, input.len()] {
            let mut messages = Vec::new();
            let reader = std::io::BufReader::with_capacity(size, input.as_slice());
            read_events(reader, &AtomicBool::new(false), |text| {
                messages.push(text.to_owned())
            });
            assert_eq!(
                messages,
                [r#"{"type":"snapshot"}"#, "a\nb", "pending\n\nend"]
            );
        }
    }

    #[test]
    fn feed_forwards_the_snapshot_then_the_events_of_one_stream() {
        let fake = Arc::new(FakeConsole::new(
            [],
            [Script::Lines(vec![
                SNAPSHOT_LINE.to_owned(),
                String::new(),
                ": keep-alive".to_owned(),
                String::new(),
                "data: {\"type\":\"state\",\"state\":\"recording\",\"runtime_id\":\"rt-1\",\"event_sequence\":7}"
                    .to_owned(),
                String::new(),
                "data: not json".to_owned(),
                String::new(),
                "data: {\"type\":\"level\",".to_owned(),
                ": keep-alive".to_owned(),
                "data: \"rms\":0.25}".to_owned(),
                String::new(),
            ])],
        ));
        let (mut feed, waits, rx) = feed(fake);
        feed.step();
        assert_eq!(
            sent(&rx),
            vec![
                snapshot(),
                FeedMsg::Line(json!({
                    "type": "state",
                    "state": "recording",
                    "runtime_id": "rt-1",
                    "event_sequence": 7,
                })),
                FeedMsg::Line(json!({"type":"level", "rms":0.25})),
                closed(),
            ]
        );
        assert_eq!(*waits.lock().unwrap(), vec![one_second()]);
    }

    #[test]
    fn feed_reconnects_after_the_stream_ends_and_after_a_refusal() {
        let fake = Arc::new(FakeConsole::new(
            [],
            [
                Script::Lines(vec![SNAPSHOT_LINE.to_owned(), String::new()]),
                Script::Refused,
                Script::Lines(vec![SNAPSHOT_LINE.to_owned(), String::new()]),
            ],
        ));
        let (mut feed, waits, rx) = feed(fake);
        feed.step();
        feed.step();
        feed.step();
        assert_eq!(
            sent(&rx),
            vec![
                snapshot(),
                closed(),
                FeedMsg::Disconnected {
                    error: "connection refused".to_owned(),
                },
                snapshot(),
                closed(),
            ]
        );
        // A stream that opened resets the backoff; a refusal does not.
        assert_eq!(
            *waits.lock().unwrap(),
            vec![one_second(), Duration::from_secs(2), one_second()]
        );
    }

    #[test]
    fn feed_reads_a_new_token_after_a_refused_token() {
        let fake = Arc::new(FakeConsole::new(
            [("GET http://127.0.0.1:8790/", Answer::Text(SHELL.to_owned()))],
            [
                Script::Status(403),
                Script::Lines(vec![SNAPSHOT_LINE.to_owned(), String::new()]),
            ],
        ));
        let (mut feed, waits, rx) = feed(fake.clone());
        feed.step();
        // The refused token is not a disconnect: the stream is reopened at once.
        assert_eq!(sent(&rx), vec![snapshot(), closed()]);
        assert_eq!(*waits.lock().unwrap(), vec![one_second()]);
        let seen = fake.seen();
        assert_eq!(seen[0].header("x-voiceless-token"), Some("tok_1"));
        assert_eq!(seen[1].url_key(), "GET http://127.0.0.1:8790/");
        assert_eq!(seen[2].header("x-voiceless-token"), Some("tok_2-def"));
    }

    #[test]
    fn feed_reports_a_missing_daemon() {
        let fake = Arc::new(FakeConsole::new([], [Script::Status(503)]));
        let (mut feed, waits, rx) = feed(fake);
        feed.step();
        assert_eq!(
            sent(&rx),
            vec![FeedMsg::Disconnected {
                error: "the daemon is not running".to_owned(),
            }]
        );
        assert_eq!(*waits.lock().unwrap(), vec![one_second()]);
    }

    #[test]
    fn feed_reports_an_address_that_stopped_serving_the_console() {
        let fake = Arc::new(FakeConsole::new(
            [(
                "GET http://127.0.0.1:8790/",
                Answer::Text("<h1>another service</h1>".to_owned()),
            )],
            [Script::Status(403)],
        ));
        let (mut feed, waits, rx) = feed(fake);
        feed.step();
        assert_eq!(
            sent(&rx),
            vec![FeedMsg::Disconnected {
                error: WRONG_TOKEN.to_owned(),
            }]
        );
        assert_eq!(*waits.lock().unwrap(), vec![one_second()]);
    }

    #[test]
    fn backoff_doubles_to_thirty_seconds_and_starts_over() {
        let mut backoff = Backoff::default();
        let waits: Vec<Duration> = (0..8).map(|_| backoff.next()).collect();
        assert_eq!(
            waits,
            vec![
                one_second(),
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
                Duration::from_secs(16),
                Duration::from_secs(30),
                Duration::from_secs(30),
                Duration::from_secs(30),
            ]
        );
        backoff.reset();
        assert_eq!(backoff.next(), one_second());
    }

    #[test]
    fn dropping_the_stop_handle_ends_the_feed_thread() {
        let fake = Arc::new(FakeConsole::new(
            [],
            [Script::Lines(vec![SNAPSHOT_LINE.to_owned(), String::new()])],
        ));
        let (rx, stop) = spawn_feed(client(fake), &Default::default());
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), snapshot());
        drop(stop);
        // The channel closes when the thread has ended.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    assert!(Instant::now() < deadline, "the feed thread did not stop");
                }
                Ok(_) => {}
            }
        }
    }
}
