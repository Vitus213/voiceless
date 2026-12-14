//! Bounded WebSocket transport for cloud recognition. Only the protocol owns
//! the handshake, packet format and mapping from one frame to recognition events.

use std::io;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, MappedMutexGuard, Mutex, MutexGuard};
use tokio_tungstenite::{tungstenite, MaybeTlsStream, WebSocketStream};
use tungstenite::Message;

use crate::realtime::RealtimeEvent;

pub(crate) struct CloudSocket<P> {
    writer: Mutex<Option<Writer<P>>>,
    events: Mutex<mpsc::Receiver<io::Result<RealtimeEvent>>>,
    name: &'static str,
}

pub(crate) struct Writer<P> {
    pub state: P,
    frames: mpsc::Sender<Message>,
    name: &'static str,
}

impl<P> Writer<P> {
    pub async fn send(&self, message: Message) -> io::Result<()> {
        self.frames
            .send(message)
            .await
            .map_err(|_| closed(self.name))
    }
}

fn closed(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, format!("{name} writer closed"))
}

pub(crate) fn socket_error(error: tungstenite::Error) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, error.to_string())
}

impl<P> CloudSocket<P> {
    pub fn start<I>(
        socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
        name: &'static str,
        capacities: (usize, usize),
        state: P,
        initial: Option<RealtimeEvent>,
        mut decode: impl FnMut(Message) -> io::Result<I> + Send + 'static,
    ) -> Self
    where
        I: IntoIterator<Item = RealtimeEvent> + Send,
        I::IntoIter: Send,
    {
        let (mut sink, mut source) = socket.split();
        let (frames, mut queue) = mpsc::channel(capacities.0);
        let (tx, events) = mpsc::channel(capacities.1);
        if let Some(event) = initial {
            tx.try_send(Ok(event)).expect("fresh event queue");
        }
        tokio::spawn(async move {
            while let Some(frame) = queue.recv().await {
                if sink.send(frame).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        tokio::spawn(async move {
            let error = loop {
                let next = tokio::select! {
                    _ = tx.closed() => return,
                    next = source.next() => next,
                };
                let message = match next {
                    Some(Ok(Message::Close(Some(frame)))) if !frame.reason.is_empty() => {
                        break io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            frame.reason.to_string(),
                        );
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            format!("{name} socket closed"),
                        )
                    }
                    Some(Ok(message)) => message,
                    Some(Err(error)) => break socket_error(error),
                };
                let events = match decode(message) {
                    Ok(events) => events,
                    Err(error) => break error,
                };
                for event in events {
                    if tx.send(Ok(event)).await.is_err() {
                        return;
                    }
                }
            };
            let _ = tx.send(Err(error)).await;
        });
        Self {
            writer: Mutex::new(Some(Writer {
                state,
                frames,
                name,
            })),
            events: Mutex::new(events),
            name,
        }
    }

    pub async fn writer(&self) -> io::Result<MappedMutexGuard<'_, Writer<P>>> {
        MutexGuard::try_map(self.writer.lock().await, |w| {
            w.as_mut().filter(|w| !w.frames.is_closed())
        })
        .map_err(|_| closed(self.name))
    }

    /// The only sender and any uncommitted packet leave together. Accepted
    /// frames drain in order before the sink closes, even on session drop.
    pub async fn cancel(&self) -> io::Result<()> {
        match self.writer.lock().await.take() {
            Some(writer) if !writer.frames.is_closed() => Ok(()),
            _ => Err(closed(self.name)),
        }
    }

    pub async fn next_event(&self) -> io::Result<RealtimeEvent> {
        self.events.lock().await.recv().await.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("{} event task closed", self.name),
            )
        })?
    }
}
