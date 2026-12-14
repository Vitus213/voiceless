//! A scripted console for the client and feed tests: answers by
//! `METHOD url`, event streams in order, and a record of every request.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use serde_json::Value;

use super::client::{ApiError, Request, Response, Stream, Transport};

pub enum Answer {
    Json(u16, Value),
    Revalidate(Value),
    Text(String),
}

/// What opening the event stream does next.
pub enum Script {
    /// It opens with this status and carries no lines.
    Status(u16),
    /// It opens, delivers these lines, then the daemon closes it.
    Lines(Vec<String>),
    /// Nothing answers.
    Refused,
}

#[derive(Default)]
pub struct FakeConsole {
    answers: BTreeMap<String, Answer>,
    streams: Mutex<VecDeque<Script>>,
    seen: Mutex<Vec<Request>>,
}

impl FakeConsole {
    pub fn new(
        answers: impl IntoIterator<Item = (&'static str, Answer)>,
        streams: impl IntoIterator<Item = Script>,
    ) -> Self {
        Self {
            answers: answers
                .into_iter()
                .map(|(key, answer)| (key.to_owned(), answer))
                .collect(),
            streams: Mutex::new(streams.into_iter().collect()),
            seen: Mutex::new(Vec::new()),
        }
    }

    /// Every request the console was given, oldest first.
    pub fn seen(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }
}

impl Transport for FakeConsole {
    fn send(&self, request: &Request) -> Result<Response, ApiError> {
        self.seen.lock().unwrap().push(request.clone());
        match self.answers.get(&request.url_key()) {
            Some(Answer::Json(status, value)) => Ok(Response::json(*status, value.clone())),
            Some(Answer::Revalidate(value)) => {
                if request.header("if-none-match") == Some(value["revision"].to_string().as_str()) {
                    Ok(Response::json(304, Value::Null))
                } else {
                    Ok(Response::json(200, value.clone()))
                }
            }
            Some(Answer::Text(text)) => Ok(Response {
                status: 200,
                body: text.clone(),
            }),
            None => Err(ApiError::not_connected("connection refused")),
        }
    }

    fn stream(&self, request: &Request) -> Result<Stream, ApiError> {
        self.seen.lock().unwrap().push(request.clone());
        match self.streams.lock().unwrap().pop_front() {
            Some(Script::Lines(lines)) => Ok(Stream {
                status: 200,
                reader: Box::new(std::io::Cursor::new(lines.join("\n") + "\n")),
            }),
            Some(Script::Status(status)) => Ok(Stream {
                status,
                reader: Box::new(std::io::empty()),
            }),
            Some(Script::Refused) | None => Err(ApiError::not_connected("connection refused")),
        }
    }
}
