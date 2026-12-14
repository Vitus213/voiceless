//! Client for the daemon's loopback console API.
//!
//! Every request carries the per-start token the console embeds in
//! `<meta name="voiceless-token">` of the page it serves at `/`. The address
//! comes from the daemon (`ConsoleUrl()` over D-Bus) or from `[console]`.

use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Weak};
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::data::ConfigSnapshot;

/// How long one console request may take before it is reported as failed.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// The console is on this machine; a connection takes longer only when the
/// daemon is gone.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// The header the console's `/api/*` middleware reads the token from.
const TOKEN_HEADER: &str = "x-voiceless-token";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// One console request, `url` included, so that a transport never has to
/// know where the console is.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub body: Option<String>,
    pub headers: Vec<(&'static str, String)>,
}

#[cfg(test)]
impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// `METHOD url`: what a request is recognized by.
    pub fn url_key(&self) -> String {
        format!("{} {}", self.method.as_str(), self.url)
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

#[cfg(test)]
impl Response {
    pub fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: value.to_string(),
        }
    }
}

/// A failed console request. `status` is `None` when nothing answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
    /// The error body when it was JSON, e.g. a save conflict's `conflicts`
    /// and the current `config`.
    pub body: Value,
}

impl ApiError {
    pub fn not_connected(message: impl Into<String>) -> Self {
        Self {
            status: None,
            message: message.into(),
            body: Value::Null,
        }
    }

    #[cfg(test)]
    /// The daemon is not serving the console at all.
    pub fn is_not_connected(&self) -> bool {
        self.status.is_none()
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(status) if self.body.is_null() => write!(f, "HTTP {status}: {}", self.message),
            Some(_) => f.write_str(&self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ApiError {}

/// Sends one request or opens one event stream. The console is reached
/// through [`LoopbackTransport`]; tests script one.
pub trait Transport: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response, ApiError>;
    fn send_long(&self, request: &Request) -> Result<Response, ApiError> {
        self.send(request)
    }
    fn download_to(&self, request: &Request, file: &mut File) -> Result<(), ApiError> {
        use std::io::Write;
        let response = self.send(request)?;
        if !(200..300).contains(&response.status) {
            return Err(status_error(
                response.status,
                serde_json::from_str(&response.body).unwrap_or_default(),
            ));
        }
        file.write_all(response.body.as_bytes()).map_err(io_error)
    }
    fn upload_file(&self, request: &Request, _file: &mut File) -> Result<Response, ApiError> {
        self.send(request)
    }
    fn stream(&self, request: &Request) -> Result<Stream, ApiError>;
}

/// An open event stream and its HTTP status.
pub struct Stream {
    pub status: u16,
    pub reader: Box<dyn BufRead + Send>,
}

/// Where the console listens and the token its current start expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// `http://127.0.0.1:<port>`, no trailing slash.
    pub base: String,
    pub token: String,
}

/// The console's per-start token, embedded in the shell it serves at `/`.
pub fn parse_token(shell: &str) -> Option<String> {
    const OPEN: &str = r#"<meta name="voiceless-token" content=""#;
    let (value, _) = shell.split_once(OPEN)?.1.split_once('"')?;
    let plain = !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    plain.then(|| value.to_owned())
}

/// None of the candidate addresses serves the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverError {
    attempts: Vec<(String, ApiError)>,
}

impl fmt::Display for DiscoverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the console did not answer")?;
        for (base, error) in &self.attempts {
            write!(f, "; {base}: {error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for DiscoverError {}

/// `Some("")` is the controller reporting that it has no console. A failed
/// D-Bus probe still permits discovery at the configured loopback address.
fn discover_console(
    controller_url: Option<&str>,
    config: &ConfigSnapshot,
    transport: &dyn Transport,
) -> Result<Option<Endpoint>, DiscoverError> {
    if controller_url == Some("") {
        return Ok(None);
    }
    if controller_url.is_none() && !config.console_enabled {
        return Ok(None);
    }
    let fallback = (config.console_enabled && config.console_port != 0)
        .then(|| configured_address(&config.console_host, config.console_port))
        .flatten();
    discover(
        controller_url.into_iter().chain(
            fallback
                .as_deref()
                .filter(|base| controller_url.map(|url| url.trim_end_matches('/')) != Some(*base)),
        ),
        transport,
    )
    .map(Some)
}

fn configured_address(host: &str, port: u16) -> Option<String> {
    let address = (host, port).to_socket_addrs().ok()?.next()?;
    let ip = match address.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() || ip == Ipv4Addr::LOCALHOST => {
            Ipv4Addr::LOCALHOST.into()
        }
        IpAddr::V6(ip) if ip.is_unspecified() || ip == Ipv6Addr::LOCALHOST => {
            Ipv6Addr::LOCALHOST.into()
        }
        _ => return None,
    };
    Some(format!("http://{}", SocketAddr::new(ip, port)))
}

fn loopback_url(url: &str) -> bool {
    url.strip_prefix("http://")
        .and_then(|authority| authority.parse::<SocketAddr>().ok())
        .is_some_and(|address| address.ip().is_loopback() && address.port() != 0)
}

pub fn connect() -> Result<Option<ConsoleClient>, DiscoverError> {
    connect_with_config(&crate::data::load_config())
}

pub(crate) fn connect_with_config(
    config: &ConfigSnapshot,
) -> Result<Option<ConsoleClient>, DiscoverError> {
    let transport = Arc::new(LoopbackTransport::new());
    let url = crate::data::query_controller_string("ConsoleUrl");
    discover_console(url.as_deref(), config, transport.as_ref())
        .map(|endpoint| endpoint.map(|endpoint| ConsoleClient::new(endpoint, transport)))
}

/// The first candidate address that serves the Voiceless console shell.
/// A daemon restart changes the token, so it is read from the shell every
/// time the endpoint is (re)discovered.
pub fn discover<'a>(
    candidates: impl IntoIterator<Item = &'a str>,
    transport: &dyn Transport,
) -> Result<Endpoint, DiscoverError> {
    let mut attempts = Vec::new();
    for candidate in candidates {
        let base = candidate.trim_end_matches('/').to_owned();
        if !loopback_url(&base) {
            attempts.push((
                base,
                ApiError::not_connected("expected a loopback HTTP address"),
            ));
            continue;
        }
        let request = Request {
            method: Method::Get,
            url: format!("{base}/"),
            body: None,
            headers: Vec::new(),
        };
        let failure = match transport.send(&request) {
            Ok(Response { status: 200, body }) => match parse_token(&body) {
                Some(token) => return Ok(Endpoint { base, token }),
                None => ApiError::not_connected("the page is not the Voiceless console"),
            },
            Ok(response) => ApiError {
                status: Some(response.status),
                message: format!("HTTP {}", response.status),
                body: Value::Null,
            },
            Err(error) => error,
        };
        attempts.push((base, failure));
    }
    Err(DiscoverError { attempts })
}

#[derive(serde::Deserialize, PartialEq, Eq)]
pub(crate) struct MaskedConfig {
    pub revision: String,
    #[serde(flatten)]
    pub fields: serde_json::Map<String, Value>,
}

#[derive(Default)]
struct LastConfig {
    endpoint: Weak<Endpoint>,
    settings: Weak<MaskedConfig>,
}

/// The console API behind one endpoint.
#[derive(Clone)]
pub struct ConsoleClient {
    endpoint: Arc<RwLock<Option<Arc<Endpoint>>>>,
    last_config: Arc<Mutex<LastConfig>>,
    transport: Arc<dyn Transport>,
}

impl ConsoleClient {
    pub fn new(endpoint: Endpoint, transport: Arc<dyn Transport>) -> Self {
        Self {
            endpoint: Arc::new(RwLock::new(Some(Arc::new(endpoint)))),
            last_config: Default::default(),
            transport,
        }
    }

    pub fn endpoint(&self) -> Option<Arc<Endpoint>> {
        self.endpoint.read().clone()
    }

    /// Update every mounted page's client when the daemon moves or disables its console.
    pub fn set_endpoint(&self, endpoint: Option<Arc<Endpoint>>) {
        *self.endpoint.write() = endpoint;
    }

    fn require_endpoint(&self) -> Result<Arc<Endpoint>, ApiError> {
        self.endpoint()
            .ok_or_else(|| ApiError::not_connected("the console is disabled"))
    }

    /// Reads the token of the console's current start from its shell.
    /// `false` when the address no longer serves the console.
    pub fn refresh_token(&self) -> Result<bool, ApiError> {
        let endpoint = self.require_endpoint()?;
        Ok(self.refresh_endpoint(&endpoint)?.is_some())
    }

    fn refresh_endpoint(
        &self,
        endpoint: &Arc<Endpoint>,
    ) -> Result<Option<Arc<Endpoint>>, ApiError> {
        let request = Request {
            method: Method::Get,
            url: format!("{}/", endpoint.base),
            body: None,
            headers: Vec::new(),
        };
        let response = self.transport.send(&request)?;
        let Some(token) = (response.status == 200)
            .then(|| parse_token(&response.body))
            .flatten()
        else {
            return Ok(None);
        };

        let mut current = self.endpoint.write();
        let Some(current) = current
            .as_mut()
            .filter(|current| current.base == endpoint.base)
        else {
            return Ok(None);
        };
        if Arc::ptr_eq(current, endpoint) && current.token != token {
            *current = Arc::new(Endpoint {
                base: endpoint.base.clone(),
                token,
            });
        }
        Ok(Some(current.clone()))
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        self.request(Method::Get, path, None::<&Value>)
    }

    pub fn put<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T, ApiError> {
        self.request(Method::Put, path, Some(body))
    }

    pub fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, ApiError> {
        self.request(Method::Post, path, body)
    }

    pub fn post_long<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, ApiError> {
        self.retry_token(|endpoint| {
            let request = Self::json_request(endpoint, Method::Post, path, body);
            json_response(self.transport.send_long(&request)?)
        })
    }

    pub fn get_file(&self, path: &str) -> Result<tempfile::NamedTempFile, ApiError> {
        let mut file = tempfile::NamedTempFile::new().map_err(io_error)?;
        self.download(Method::Get, path, None, file.as_file_mut())?;
        Ok(file)
    }

    pub fn post_download(&self, path: &str, body: &Value) -> Result<File, ApiError> {
        let mut file = tempfile::tempfile().map_err(io_error)?;
        self.download(Method::Post, path, Some(body), &mut file)?;
        Ok(file)
    }

    fn download(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        file: &mut File,
    ) -> Result<(), ApiError> {
        self.retry_token(|endpoint| {
            let mut request = Self::json_request(endpoint, method, path, body);
            request.headers.retain(|(name, _)| *name != "accept");
            self.transport.download_to(&request, file)
        })?;
        file.rewind().map_err(io_error)
    }

    pub fn upload_file(
        &self,
        path: &str,
        filename: &str,
        mut file: File,
    ) -> Result<Value, ApiError> {
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_file() {
            return Err(ApiError::not_connected(
                "the selected source is not a regular file",
            ));
        }
        let length = metadata.len();
        self.retry_token(|endpoint| {
            file.rewind().map_err(io_error)?;
            let mut request = Self::json_request(endpoint, Method::Post, path, None::<&Value>);
            request.headers.extend([
                ("content-type", "application/octet-stream".to_owned()),
                ("content-length", length.to_string()),
                ("x-voiceless-filename", encode_component(filename)),
            ]);
            json_response(self.transport.upload_file(&request, &mut file)?)
        })
    }

    /// Keep the requested base alive until the response arrives. Older consoles
    /// always send a full response, which takes precedence over the local copy.
    pub(crate) fn config(&self) -> Result<Arc<MaskedConfig>, ApiError> {
        self.retry_token(|endpoint| {
            let base = {
                let last = self.last_config.lock();
                last.settings.upgrade().filter(|config| {
                    std::ptr::eq(last.endpoint.as_ptr(), endpoint.as_ref())
                        && config.revision.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            };
            let mut request =
                Self::json_request(endpoint, Method::Get, "/api/config", None::<&Value>);
            if let Some(base) = &base {
                request
                    .headers
                    .push(("if-none-match", format!("\"{}\"", base.revision)));
            }
            let response = self.transport.send(&request)?;
            if response.status == 304
                && let Some(base) = &base
            {
                return Ok(base.clone());
            }
            let current: MaskedConfig = json_response(response)?;
            let mut last = self.last_config.lock();
            if let Some(previous) = last.settings.upgrade()
                && *previous == current
            {
                last.endpoint = Arc::downgrade(endpoint);
                return Ok(previous);
            }
            let current = Arc::new(current);
            last.endpoint = Arc::downgrade(endpoint);
            last.settings = Arc::downgrade(&current);
            Ok(current)
        })
    }

    pub fn apply_config(&self, revision: &str) -> Result<Option<Value>, ApiError> {
        #[derive(serde::Deserialize)]
        struct Reply {
            config_apply: Option<Value>,
        }
        let reply: Reply = self.post(
            "/api/engine/reload",
            Some(&serde_json::json!({ "revision": revision })),
        )?;
        Ok(reply.config_apply.filter(Value::is_object))
    }

    pub fn delete(&self, path: &str) -> Result<Value, ApiError> {
        self.request(Method::Delete, path, None::<&Value>)
    }

    /// Saves edited settings against the revision they were read at. Only
    /// the named fields travel. JSON null removes a field from `config.toml`.
    pub fn put_config_fields(
        &self,
        revision: &str,
        fields: &serde_json::Map<String, Value>,
    ) -> Result<Value, ApiError> {
        #[derive(serde::Serialize)]
        struct Update<'a> {
            revision: &'a str,
            fields: &'a serde_json::Map<String, Value>,
        }
        self.request(
            Method::Put,
            "/api/config",
            Some(&Update { revision, fields }),
        )
    }

    /// The daemon's event stream (`GET /api/events`); the first message is
    /// a snapshot of the status, then one message per event line.
    pub fn open_events(&self) -> Result<Stream, ApiError> {
        let endpoint = self.require_endpoint()?;
        let request = Request {
            method: Method::Get,
            url: format!("{}/api/events", endpoint.base),
            body: None,
            headers: vec![
                (TOKEN_HEADER, endpoint.token.clone()),
                ("accept", "text/event-stream".to_owned()),
            ],
        };
        self.transport.stream(&request)
    }

    fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Result<T, ApiError> {
        self.retry_token(|endpoint| {
            json_response(
                self.transport
                    .send(&Self::json_request(endpoint, method, path, body))?,
            )
        })
    }

    fn retry_token<T>(
        &self,
        mut send: impl FnMut(&Arc<Endpoint>) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let endpoint = self.require_endpoint()?;
        let result = send(&endpoint);
        if result.as_ref().is_err_and(|error| {
            error.status == Some(403) && error.message == "missing or wrong console token"
        }) && let Some(refreshed) = self.refresh_endpoint(&endpoint)?
        {
            return send(&refreshed);
        }
        result
    }

    fn json_request(
        endpoint: &Endpoint,
        method: Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Request {
        let mut headers = vec![
            (TOKEN_HEADER, endpoint.token.clone()),
            ("accept", "application/json".to_owned()),
        ];
        if body.is_some() {
            headers.push(("content-type", "application/json".to_owned()));
        }
        Request {
            method,
            url: format!("{}{}", endpoint.base, path),
            body: body.map(|data| serde_json::to_string(data).expect("valid JSON fields")),
            headers,
        }
    }
}

pub fn encode_component(text: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn io_error(error: std::io::Error) -> ApiError {
    ApiError::not_connected(error.to_string())
}

fn status_error(status: u16, body: Value) -> ApiError {
    let message = body
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("HTTP {status}"));
    ApiError {
        status: Some(status),
        message,
        body,
    }
}

fn json_response<T: DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    if !(200..300).contains(&response.status) {
        return Err(status_error(
            response.status,
            serde_json::from_str(&response.body).unwrap_or_default(),
        ));
    }
    let body = if response.body.trim().is_empty() {
        "null"
    } else {
        &response.body
    };
    // Serde's data errors can quote a transcript or a credential.
    serde_json::from_str(body).map_err(|error| ApiError {
        status: Some(response.status),
        message: format!(
            "Invalid console response at line {}, column {}",
            error.line(),
            error.column()
        ),
        body: Value::Null,
    })
}

/// The console over loopback HTTP. Never through a proxy from the
/// environment, which would hand the token to another machine.
pub struct LoopbackTransport {
    requests: ureq::Agent,
    streams: ureq::Agent,
    long: ureq::Agent,
}

impl Default for LoopbackTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopbackTransport {
    pub fn new() -> Self {
        let requests = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build();
        // A stream stays open for as long as the daemon runs: no overall
        // timeout, or it would be cut while the user is away.
        let streams = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout_read(Duration::from_secs(25))
            .timeout_connect(CONNECT_TIMEOUT)
            .build();
        let long = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .build();
        Self {
            requests,
            streams,
            long,
        }
    }
}

impl Transport for LoopbackTransport {
    fn send(&self, request: &Request) -> Result<Response, ApiError> {
        send_request(&self.requests, request)
    }

    fn send_long(&self, request: &Request) -> Result<Response, ApiError> {
        send_request(&self.long, request)
    }

    fn download_to(&self, request: &Request, file: &mut File) -> Result<(), ApiError> {
        let response = send_http(&self.long, request)?;
        let status = response.status();
        if !(200..300).contains(&status) {
            let error = response
                .into_string()
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            return Err(status_error(status, error));
        }
        std::io::copy(&mut response.into_reader(), file).map_err(io_error)?;
        Ok(())
    }

    fn upload_file(&self, request: &Request, file: &mut File) -> Result<Response, ApiError> {
        let call = http_request(&self.long, request);
        read_response(accept_http(call.send(file))?)
    }

    fn stream(&self, request: &Request) -> Result<Stream, ApiError> {
        let response = send_http(&self.streams, request)?;
        let status = response.status();
        let reader = BufReader::new(response.into_reader());
        Ok(Stream {
            status,
            reader: Box::new(reader),
        })
    }
}

fn http_request(agent: &ureq::Agent, request: &Request) -> ureq::Request {
    let mut call = agent.request(request.method.as_str(), &request.url);
    for (name, value) in &request.headers {
        call = call.set(name, value);
    }
    call
}

fn send_http(agent: &ureq::Agent, request: &Request) -> Result<ureq::Response, ApiError> {
    let call = http_request(agent, request);
    let result = match &request.body {
        Some(body) => call.send_string(body),
        None => call.call(),
    };
    accept_http(result)
}

fn accept_http(result: Result<ureq::Response, ureq::Error>) -> Result<ureq::Response, ApiError> {
    match result {
        Ok(response) | Err(ureq::Error::Status(_, response)) => Ok(response),
        Err(ureq::Error::Transport(error)) => Err(ApiError::not_connected(error.to_string())),
    }
}

fn read_response(response: ureq::Response) -> Result<Response, ApiError> {
    let status = response.status();
    let body = response.into_string().map_err(io_error)?;
    Ok(Response { status, body })
}

fn send_request(agent: &ureq::Agent, request: &Request) -> Result<Response, ApiError> {
    read_response(send_http(agent, request)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::fake::{Answer, FakeConsole};
    use serde_json::json;
    use std::sync::Arc;

    const BASE: &str = "http://127.0.0.1:8790";
    const SHELL: &str = "<!doctype html><html><head><meta name=\"voiceless-token\" content=\"tok_1-abc\">\n<meta name=\"voiceless-platform\" content=\"linux\">";

    fn client(fake: FakeConsole, token: &str) -> (ConsoleClient, Arc<FakeConsole>) {
        let fake = Arc::new(fake);
        let client = ConsoleClient::new(
            Endpoint {
                base: BASE.to_owned(),
                token: token.to_owned(),
            },
            fake.clone(),
        );
        (client, fake)
    }

    #[test]
    fn history_download_starts_at_byte_zero_and_preserves_rejections() {
        use std::io::Read;
        let document = "文字\n".repeat(80_000);
        let (client, _) = client(
            FakeConsole::new(
                [
                    (
                        "POST http://127.0.0.1:8790/api/history/export",
                        Answer::Text(document.clone()),
                    ),
                    (
                        "POST http://127.0.0.1:8790/large",
                        Answer::Json(413, json!({"error":"too large"})),
                    ),
                ],
                [],
            ),
            "token",
        );
        let mut file = client
            .post_download("/api/history/export", &json!({"format":"txt"}))
            .unwrap();
        let mut saved = String::new();
        file.read_to_string(&mut saved).unwrap();
        assert_eq!(saved, document);
        let error = client.post_download("/large", &json!({})).unwrap_err();
        assert_eq!(error.status, Some(413));
        assert!(error.to_string().contains("too large"));
    }

    #[test]
    fn typed_response_errors_omit_private_values_and_preserve_status() {
        let fake = FakeConsole::new(
            [(
                "GET http://127.0.0.1:8790/data",
                Answer::Json(201, json!(["private transcript"])),
            )],
            [],
        );
        let (client, _) = client(fake, "token");
        let error = client.get::<Vec<u64>>("/data").unwrap_err();
        assert!(!error.to_string().contains("private transcript"));
        assert_eq!(error.status, Some(201));
        assert_eq!(error.body, Value::Null);
    }
    #[test]
    fn shell_token_is_read_from_the_meta_tag() {
        assert_eq!(parse_token(SHELL).as_deref(), Some("tok_1-abc"));
        assert_eq!(
            parse_token("<meta name=\"voiceless-token\" content=\"\">"),
            None
        );
        assert_eq!(
            parse_token("<meta name=\"voiceless-token\" content=\"a b\">"),
            None
        );
        assert_eq!(parse_token("<title>Voiceless</title>"), None);
    }

    #[test]
    fn discover_skips_addresses_that_are_not_the_console() {
        let fake = FakeConsole::new(
            [
                (
                    "GET http://127.0.0.1:9000/",
                    Answer::Text("<h1>other</h1>".to_owned()),
                ),
                (
                    "GET http://127.0.0.1:9001/",
                    Answer::Json(200, json!({"ok": true})),
                ),
                ("GET http://127.0.0.1:8790/", Answer::Text(SHELL.to_owned())),
            ],
            [],
        );
        let found = discover(
            ["http://127.0.0.1:9000/", "http://127.0.0.1:9001/", BASE],
            &fake,
        )
        .expect("the console answers on the third address");
        assert_eq!(found.base, BASE);
        assert_eq!(found.token, "tok_1-abc");
    }

    #[test]
    fn discover_reports_every_address_that_did_not_answer() {
        let fake = FakeConsole::default();
        let error = discover([BASE], &fake).expect_err("nothing listens");
        assert!(error.to_string().contains("127.0.0.1:8790"), "{error}");
    }

    #[test]
    fn discovery_uses_the_daemon_address_before_the_configured_port() {
        let fake = FakeConsole::new(
            [
                ("GET http://127.0.0.1:9000/", Answer::Text(SHELL.to_owned())),
                ("GET http://127.0.0.1:9001/", Answer::Text(SHELL.to_owned())),
            ],
            [],
        );
        let config = &ConfigSnapshot::parse("[console]\nport = 9001");
        let found = discover_console(Some("http://127.0.0.1:9000/"), config, &fake).unwrap();
        assert_eq!(found.unwrap().base, "http://127.0.0.1:9000");
        let found = discover_console(None, config, &fake).unwrap();
        assert_eq!(found.unwrap().base, "http://127.0.0.1:9001");
        assert!(discover_console(Some(""), config, &fake).unwrap().is_none());
        assert!(
            discover_console(
                None,
                &ConfigSnapshot::parse("[console]\nenabled = false"),
                &fake
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn disabled_console_never_probes_the_default_port_when_the_port_is_invalid() {
        let fake = FakeConsole::default();
        let config =
            "[console]\nenabled = false\nport = -1\n[asr]\nstreaming_backend = 'local-offline'";
        let config = ConfigSnapshot::parse(config);
        let result = discover_console(None, &config, &fake);
        assert!(fake.seen().is_empty());
        assert!(result.unwrap().is_none());
        let fake = FakeConsole::new(
            [("GET http://127.0.0.1:9000/", Answer::Text(SHELL.to_owned()))],
            [],
        );
        let found = discover_console(Some("http://127.0.0.1:9000/"), &config, &fake).unwrap();
        assert_eq!(found.unwrap().base, "http://127.0.0.1:9000");
    }

    #[test]
    fn discovery_rejects_non_loopback_candidates_before_sending_requests() {
        let fake = FakeConsole::default();
        assert!(
            discover(
                ["http://192.0.2.1:8790", "http://127.0.0.1@192.0.2.1:8790"],
                &fake
            )
            .is_err()
        );
        assert!(fake.seen().is_empty());
    }

    #[test]
    fn requests_carry_the_token_and_return_json() {
        let (client, fake) = client(
            FakeConsole::new(
                [(
                    "GET http://127.0.0.1:8790/api/totals",
                    Answer::Json(200, json!({"records": 3})),
                )],
                [],
            ),
            "tok",
        );
        assert_eq!(
            client.get::<Value>("/api/totals").unwrap(),
            json!({"records": 3})
        );
        let seen = fake.seen();
        assert_eq!(seen[0].header("x-voiceless-token"), Some("tok"));
        assert_eq!(seen[0].url_key(), "GET http://127.0.0.1:8790/api/totals");
    }

    #[test]
    fn errors_keep_the_status_and_the_body() {
        let (client, _) = client(
            FakeConsole::new(
                [
                    (
                        "GET http://127.0.0.1:8790/api/status",
                        Answer::Json(503, json!({"error": "the daemon is not running"})),
                    ),
                    (
                        "GET http://127.0.0.1:8790/api/config",
                        Answer::Json(
                            409,
                            json!({"error": "changed", "conflicts": ["inject.prefer"]}),
                        ),
                    ),
                ],
                [],
            ),
            "tok",
        );
        let error = client.get::<Value>("/api/status").expect_err("no daemon");
        assert_eq!(error.status, Some(503));
        assert_eq!(error.message, "the daemon is not running");
        let error = client.get::<Value>("/api/config").expect_err("conflict");
        assert_eq!(error.status, Some(409));
        assert_eq!(error.body["conflicts"], json!(["inject.prefer"]));
    }

    #[test]
    fn a_refused_transport_is_not_connected() {
        let (client, _) = client(FakeConsole::default(), "tok");
        let error = client
            .get::<Value>("/api/status")
            .expect_err("nothing listens");
        assert!(error.is_not_connected(), "{error:?}");
        assert_eq!(error.status, None);
    }

    #[test]
    fn config_revalidation_requires_a_live_editor() {
        let (client, fake) = client(
            FakeConsole::new(
                [
                    (
                        "GET http://127.0.0.1:8790/api/config",
                        Answer::Revalidate(json!({"revision":"v1","audio":{"cues":true}})),
                    ),
                    (
                        "GET http://127.0.0.1:8791/api/config",
                        Answer::Json(304, Value::Null),
                    ),
                ],
                [],
            ),
            "test",
        );
        let first = client.config().unwrap();
        let checked = client
            .config()
            .expect("matching tag must reuse live settings");
        assert_eq!(checked.fields["audio"]["cues"], true);
        assert!(Arc::ptr_eq(&first, &checked));
        drop((first, checked));
        let fresh = client.config().unwrap();
        client.set_endpoint(Some(Arc::new(Endpoint {
            base: "http://127.0.0.1:8791".into(),
            token: "test".into(),
        })));
        assert!(matches!(
            client.config(),
            Err(ApiError {
                status: Some(304),
                ..
            })
        ));
        drop(fresh);
        let requests = fake.seen();
        assert_eq!(requests[0].header("if-none-match"), None);
        assert_eq!(requests[1].header("if-none-match"), Some("\"v1\""));
        assert_eq!(requests[2].header("if-none-match"), None);
        assert_eq!(requests[3].header("if-none-match"), None);
    }

    #[test]
    fn checked_config_update_sends_only_the_edited_fields() {
        let (client, fake) = client(
            FakeConsole::new(
                [(
                    "PUT http://127.0.0.1:8790/api/config",
                    Answer::Json(
                        200,
                        json!({"ok": true, "revision": "r2", "restart_engine": false}),
                    ),
                )],
                [],
            ),
            "tok",
        );
        let saved = client
            .put_config_fields(
                "r1",
                json!({"audio.pause_media": false}).as_object().unwrap(),
            )
            .expect("saved");
        assert_eq!(saved["revision"], "r2");
        let seen = fake.seen();
        assert_eq!(seen[0].url_key(), "PUT http://127.0.0.1:8790/api/config");
        let body =
            serde_json::from_str::<serde_json::Value>(seen[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"revision": "r1", "fields": {"audio.pause_media": false}})
        );
    }

    #[test]
    fn a_new_token_is_read_when_the_daemon_restarts() {
        let (client, _) = client(
            FakeConsole::new(
                [("GET http://127.0.0.1:8790/", Answer::Text(SHELL.to_owned()))],
                [],
            ),
            "stale",
        );
        assert!(client.refresh_token().expect("the shell answers"));
        assert_eq!(client.endpoint().unwrap().token, "tok_1-abc");
    }
}
