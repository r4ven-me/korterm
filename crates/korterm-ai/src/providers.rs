//! Chat providers with bounded SSE framing and cancellable asynchronous HTTP transport.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;
use std::{net::IpAddr, str::FromStr};

use crate::Message;
use zeroize::Zeroizing;

/// Asynchronous DNS resolver backed by `hickory-resolver` 0.26 so direct HTTP requests do not
/// block worker threads inside OS `getaddrinfo` when cancelled or timed out.
struct HickoryDnsResolver {
    resolver: hickory_resolver::TokioResolver,
}

impl HickoryDnsResolver {
    fn new() -> Result<Self, String> {
        let mut builder = hickory_resolver::TokioResolver::builder_tokio()
            .map_err(|_| "could not read the DNS configuration".to_string())?;
        builder.options_mut().ip_strategy = hickory_resolver::config::LookupIpStrategy::Ipv4AndIpv6;
        let resolver = builder
            .build()
            .map_err(|_| "could not start the DNS resolver".to_string())?;
        Ok(Self { resolver })
    }
}

impl reqwest::dns::Resolve for HickoryDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = self.resolver.clone();
        Box::pin(async move {
            let lookup = resolver.lookup_ip(name.as_str()).await?;
            let addrs: reqwest::dns::Addrs = Box::new(
                lookup
                    .into_iter()
                    .map(|ip| SocketAddr::new(ip, 0))
                    .collect::<Vec<_>>()
                    .into_iter(),
            );
            Ok(addrs)
        })
    }
}

/// A tool call the model asked for, in the OpenAI wire shape so it can be sent back unchanged.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type", default = "function_kind")]
    pub kind: String,
    pub function: ToolFunction,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolFunction {
    pub name: String,
    /// A JSON object as text, exactly as the model wrote it.
    pub arguments: String,
}

fn function_kind() -> String {
    "function".to_string()
}

impl ToolCall {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: function_kind(),
            function: ToolFunction {
                name: name.into(),
                arguments: arguments.into(),
            },
        }
    }

    /// The arguments as a JSON object; `None` when the model sent something else.
    pub fn args(&self) -> Option<serde_json::Map<String, serde_json::Value>> {
        match serde_json::from_str(&self.function.arguments) {
            Ok(serde_json::Value::Object(map)) => Some(map),
            _ => None,
        }
    }
}

/// An event of a running request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEvent {
    /// The next piece of the assistant's answer.
    Chunk(String),
    /// The model asked for tools. Sent once, just before `Done`, and never after a cancel.
    ToolCalls(Vec<ToolCall>),
    /// The stream ended. Holds the whole answer, also after a cancel: the partial text.
    Done(String),
    /// The request failed; a partial answer may have arrived before this.
    Failed(String),
}

/// The shared stop flag of one request.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// A chat backend: takes a conversation, streams the answer, honours cancellation.
pub trait Provider: Send + Sync {
    /// The provider kind this backend implements (`mock`, `openai`).
    fn kind(&self) -> &'static str;

    /// Streams an answer for `messages`, reporting through `events`. The returned thread ends
    /// after a final `Done` or `Failed`; `cancel` asks it to stop early.
    fn stream(
        &self,
        messages: Vec<Message>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: Cancel,
    ) -> JoinHandle<()>;

    /// The same provider told to answer in text only, for the last round of an agent request.
    /// `None` when the provider has no tools to hold back.
    fn answer_only(&self) -> Option<Box<dyn Provider>> {
        None
    }
}

/// The built-in offline backend: answers deterministically and streams in small pieces, so the
/// panel's streaming, cancelling and error paths can be exercised without the network. A user
/// message containing the word `fail` triggers the error path.
#[derive(Debug, Default, Clone, Copy)]
pub struct Mock;

impl Provider for Mock {
    fn kind(&self) -> &'static str {
        "mock"
    }

    fn stream(
        &self,
        messages: Vec<Message>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: Cancel,
    ) -> JoinHandle<()> {
        std::thread::spawn(move || {
            let last = messages
                .iter()
                .rev()
                .find(|message| message.role == crate::Role::User)
                .map(|message| message.content.clone())
                .unwrap_or_default();
            // Offline agent test: `/search <query>` asks for a search tool once; the
            // answer after the tool result echoes that result.
            let tool_result = messages
                .last()
                .filter(|message| message.role == crate::Role::Tool);
            if let Some(result) = tool_result {
                let answer = format!("Mock tool result: {}", result.content);
                let _ = events.send(ProviderEvent::Chunk(answer.clone()));
                let _ = events.send(ProviderEvent::Done(answer));
                return;
            }
            let requested = last
                .trim()
                .strip_prefix("/search ")
                .map(|query| ("web_search", serde_json::json!({ "query": query })));
            if let Some((name, arguments)) = requested {
                let _ = events.send(ProviderEvent::ToolCalls(vec![ToolCall::new(
                    "mock-call-1",
                    name,
                    arguments.to_string(),
                )]));
                let _ = events.send(ProviderEvent::Done(String::new()));
                return;
            }
            if last.to_lowercase().contains("fail") {
                // Let the UI settle first, as a real request would.
                std::thread::sleep(Duration::from_millis(20));
                let _ = events.send(ProviderEvent::Failed(
                    "mock provider was asked to fail".to_string(),
                ));
                return;
            }
            let answer = format!(
                "Mock answer. I received {} message(s); your last message has {} characters. \
                 This provider never touches the network.",
                messages.len(),
                last.chars().count()
            );
            let mut sent = String::new();
            for piece in answer.split_inclusive(' ') {
                if cancel.is_stopped() {
                    let _ = events.send(ProviderEvent::Done(sent));
                    return;
                }
                sent.push_str(piece);
                if events
                    .send(ProviderEvent::Chunk(piece.to_string()))
                    .is_err()
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = events.send(ProviderEvent::Done(sent));
        })
    }
}

/// An OpenAI-compatible `/chat/completions` backend with server-sent events. Works for OpenAI
/// itself and for the compatible endpoints of Ollama, LM Studio, Kimi and others.
#[derive(Debug, Clone)]
pub struct OpenAi {
    /// API base, without `/chat/completions`, e.g. `https://api.openai.com/v1`.
    pub endpoint: String,
    pub model: String,
    /// The key from Secret Service; `None` for local endpoints that need none.
    pub api_key: Option<Zeroizing<String>>,
    /// Optional SOCKS proxy URL. `socks5h` resolves API host names through the SSH server.
    pub proxy: Option<String>,
    /// Tool definitions (`{"type":"function",...}`) sent with every request; empty means none.
    pub tools: Vec<serde_json::Value>,
    /// Sends `tool_choice: "none"`: the tools stay in the request, so the history with tool
    /// calls stays valid for strict gateways, but the model must answer in text.
    pub tool_choice_none: bool,
    /// Disables TLS certificate and hostname verification (off by default).
    pub ignore_tls_verify: bool,
}

impl Provider for OpenAi {
    fn kind(&self) -> &'static str {
        "openai"
    }

    fn stream(
        &self,
        messages: Vec<Message>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: Cancel,
    ) -> JoinHandle<()> {
        let this = self.clone();
        std::thread::spawn(move || {
            if let Err(err) = this.run(messages, &events, &cancel) {
                let _ = events.send(ProviderEvent::Failed(err));
            }
        })
    }

    fn answer_only(&self) -> Option<Box<dyn Provider>> {
        (!self.tools.is_empty()).then(|| {
            Box::new(OpenAi {
                tool_choice_none: true,
                ..self.clone()
            }) as Box<dyn Provider>
        })
    }
}

impl OpenAi {
    fn url(&self) -> String {
        format!("{}/chat/completions", self.endpoint.trim_end_matches('/'))
    }

    pub(crate) fn validate_endpoint(endpoint: &str) -> Result<(), String> {
        let raw = endpoint.trim();
        let authority = raw
            .split_once("://")
            .map(|(_, authority)| authority)
            .filter(|authority| !authority.is_empty() && !authority.starts_with('/'))
            .ok_or("invalid AI endpoint")?;
        if authority.starts_with('?') || authority.starts_with('#') {
            return Err("invalid AI endpoint".to_string());
        }
        let parsed = reqwest::Url::parse(raw).map_err(|_| "invalid AI endpoint")?;
        let host = parsed
            .host_str()
            .filter(|host| !host.is_empty())
            .ok_or("AI endpoint has no host")?;
        if parsed.username() != ""
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err("AI endpoint must not contain credentials, query or fragment".to_string());
        }
        match parsed.scheme() {
            "https" => Ok(()),
            "http" if host.eq_ignore_ascii_case("localhost") => Ok(()),
            "http" => IpAddr::from_str(host.trim_matches(['[', ']']))
                .map_err(|_| "AI endpoint must use HTTPS unless it is loopback".to_string())
                .and_then(|address| {
                    address.is_loopback().then_some(()).ok_or_else(|| {
                        "AI endpoint must use HTTPS unless it is loopback".to_string()
                    })
                }),
            _ => Err("AI endpoint must use HTTPS unless it is loopback".to_string()),
        }
    }

    fn validate_proxy(proxy: &str) -> Result<(), String> {
        let parsed = reqwest::Url::parse(proxy).map_err(|_| "invalid AI proxy address")?;
        if !matches!(parsed.scheme(), "socks5" | "socks5h")
            || parsed.host_str().is_none()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err("invalid AI proxy address".to_string());
        }
        Ok(())
    }

    pub(crate) fn agent(
        proxy: Option<&str>,
        ignore_tls_verify: bool,
    ) -> Result<reqwest::Client, String> {
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(600))
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0);
        if ignore_tls_verify {
            builder = builder.danger_accept_invalid_certs(true);
        }
        if let Some(proxy) = proxy {
            Self::validate_proxy(proxy)?;
            builder = builder.proxy(
                reqwest::Proxy::all(proxy).map_err(|_| "invalid AI proxy address".to_string())?,
            );
        } else {
            builder = builder.dns_resolver(Arc::new(HickoryDnsResolver::new()?));
        }
        builder.build().map_err(describe_transport)
    }

    fn run(
        &self,
        messages: Vec<Message>,
        events: &mpsc::Sender<ProviderEvent>,
        cancel: &Cancel,
    ) -> Result<(), String> {
        Self::validate_endpoint(&self.endpoint)?;
        let mut full = String::new();
        let result = runtime()?.block_on(async {
            tokio::select! {
                biased;
                _ = cancelled(cancel) => Ok(()),
                result = self.request(messages, events, &mut full, cancel) => result,
            }
        });
        result?;
        let _ = events.send(ProviderEvent::Done(full));
        Ok(())
    }

    fn request_body(&self, messages: Vec<Message>) -> serde_json::Value {
        let mut body = serde_json::json!({
            "model": self.model, "stream": true, "messages": messages,
        });
        if !self.tools.is_empty() {
            body["tools"] = self.tools.clone().into();
            if self.tool_choice_none {
                body["tool_choice"] = "none".into();
            }
        }
        body
    }

    async fn request(
        &self,
        messages: Vec<Message>,
        events: &mpsc::Sender<ProviderEvent>,
        full: &mut String,
        cancel: &Cancel,
    ) -> Result<(), String> {
        let client = Self::agent(self.proxy.as_deref(), self.ignore_tls_verify)?;
        let body = self.request_body(messages);
        let mut request = client.post(self.url()).json(&body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key.as_str());
        }
        let mut response = request.send().await.map_err(describe_transport)?;
        if !response.status().is_success() {
            // Never read or expose provider error bodies; they may reflect keys or prompt data.
            return Err(describe_status(response.status().as_u16()));
        }
        let mut parser = Sse::default();
        let mut wire_bytes = 0usize;
        while let Some(chunk) = response.chunk().await.map_err(describe_transport)? {
            if parser
                .feed(&chunk, &mut wire_bytes, full, events, cancel)
                .await?
            {
                if !cancel.is_stopped() {
                    let calls = parser.take_calls();
                    if !calls.is_empty() {
                        let _ = events.send(ProviderEvent::ToolCalls(calls));
                    }
                }
                return Ok(());
            }
        }
        Err("the provider stream ended before [DONE]".to_string())
    }
}

/// Explicit connectivity check behind the settings' "Check connection" button: `GET
/// {endpoint}/models`. Nothing else in the crate touches the network on its own.
pub fn check_connection(endpoint: &str, api_key: Option<&str>) -> Result<(), String> {
    check_connection_through(endpoint, api_key, None)
}

/// The same explicit check routed through an already established SOCKS proxy.
pub fn check_connection_through(
    endpoint: &str,
    api_key: Option<&str>,
    proxy: Option<&str>,
) -> Result<(), String> {
    check_connection_cancellable(endpoint, api_key, proxy, &Cancel::default())
}

/// Connectivity probe with cancellation, including connection and response headers.
/// Cancellation returns an error; streaming cancellation retains its existing `Done(partial)` API.
pub fn check_connection_cancellable(
    endpoint: &str,
    api_key: Option<&str>,
    proxy: Option<&str>,
    cancel: &Cancel,
) -> Result<(), String> {
    check_connection_cancellable_with_tls(endpoint, api_key, proxy, false, cancel)
}

/// Connectivity probe with cancellation and explicit TLS verification control.
pub fn check_connection_cancellable_with_tls(
    endpoint: &str,
    api_key: Option<&str>,
    proxy: Option<&str>,
    ignore_tls_verify: bool,
    cancel: &Cancel,
) -> Result<(), String> {
    OpenAi::validate_endpoint(endpoint)?;
    runtime()?.block_on(async {
        tokio::select! {
            biased;
            _ = cancelled(cancel) => Err("connection check cancelled".to_string()),
            result = async {
                let client = OpenAi::agent(proxy, ignore_tls_verify)?;
                let mut request = client.get(format!("{}/models", endpoint.trim_end_matches('/')));
                if let Some(key) = api_key {
                    request = request.bearer_auth(key);
                }
                let response = request.send().await.map_err(describe_transport)?;
                if response.status().is_success() {
                    return Ok(());
                }
                // Never read or expose provider error bodies; they may reflect keys or prompt data.
                Err(describe_status(response.status().as_u16()))
            } => result,
        }
    })
}

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "cannot start AI transport runtime".to_string())
}

pub(crate) async fn cancelled(cancel: &Cancel) {
    // Poll independently of network traffic, including comment-only keepalives.
    while !cancel.is_stopped() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const MAX_SSE: usize = 256 * 1024;
// Bounds the full answer and the unconsumed channel, without changing the public sender API.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_EVENTS: usize = 4096;
const MAX_WIRE_BYTES: usize = 16 * 1024 * 1024;
const MAX_EVENT_NAME: usize = 128;
const MAX_FIELDS_PER_EVENT: usize = 4096;
const MAX_TOOL_CALLS: usize = 8;
const MAX_TOOL_ARGUMENT_BYTES: usize = 128 * 1024;

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct Sse {
    line: Vec<u8>,
    data: String,
    event: String,
    after_cr: bool,
    response_bytes: usize,
    delta_events: usize,
    framed_events: usize,
    fields: usize,
    calls: Vec<PartialCall>,
    call_bytes: usize,
}

impl Sse {
    /// The tool calls collected so far, with names and ids; incomplete ones are dropped.
    fn take_calls(&mut self) -> Vec<ToolCall> {
        std::mem::take(&mut self.calls)
            .into_iter()
            .enumerate()
            .filter(|(_, call)| !call.name.is_empty())
            .map(|(index, call)| {
                let id = if call.id.is_empty() {
                    format!("call-{index}")
                } else {
                    call.id
                };
                let arguments = if call.arguments.trim().is_empty() {
                    "{}".to_string()
                } else {
                    call.arguments
                };
                ToolCall::new(id, call.name, arguments)
            })
            .collect()
    }

    fn collect_call_deltas(&mut self, deltas: &serde_json::Value) -> Result<(), String> {
        let deltas = deltas
            .as_array()
            .ok_or("invalid tool_calls in provider stream")?;
        for delta in deltas {
            // Some providers leave `index` out. A new id then starts a new call; a delta
            // without an id continues the last one.
            let has_id = delta
                .get("id")
                .and_then(|v| v.as_str())
                .is_some_and(|id| !id.is_empty());
            let repeats_last = has_id
                && self.calls.last().is_some_and(|call| {
                    delta.get("id").and_then(|v| v.as_str()) == Some(call.id.as_str())
                });
            let index = match delta.get("index").and_then(|v| v.as_u64()) {
                Some(index) => index as usize,
                None if has_id && !repeats_last => self.calls.len(),
                None => self.calls.len().saturating_sub(1),
            };
            if index >= MAX_TOOL_CALLS {
                return Err("provider asked for too many tool calls".into());
            }
            while self.calls.len() <= index {
                self.calls.push(PartialCall::default());
            }
            let call = &mut self.calls[index];
            if let Some(id) = delta
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|id| *id != call.id)
            {
                if call.id.len() + id.len() > 256 {
                    return Err("tool call id is too long".into());
                }
                call.id.push_str(id);
            }
            if let Some(name) = delta.pointer("/function/name").and_then(|v| v.as_str()) {
                if call.name.len() + name.len() > 128 {
                    return Err("tool name is too long".into());
                }
                call.name.push_str(name);
            }
            if let Some(piece) = delta
                .pointer("/function/arguments")
                .and_then(|v| v.as_str())
            {
                if piece.len() > MAX_TOOL_ARGUMENT_BYTES - self.call_bytes {
                    return Err("tool call arguments exceed the limit".into());
                }
                self.call_bytes += piece.len();
                call.arguments.push_str(piece);
            }
        }
        Ok(())
    }

    async fn feed(
        &mut self,
        chunk: &[u8],
        wire_bytes: &mut usize,
        full: &mut String,
        events: &mpsc::Sender<ProviderEvent>,
        cancel: &Cancel,
    ) -> Result<bool, String> {
        for &byte in chunk {
            if (*wire_bytes).is_multiple_of(4096) {
                if cancel.is_stopped() {
                    return Ok(true);
                }
                tokio::task::yield_now().await;
                if cancel.is_stopped() {
                    return Ok(true);
                }
            }
            if *wire_bytes >= MAX_WIRE_BYTES {
                return Err("provider stream byte limit exceeded".into());
            }
            *wire_bytes += 1;
            if self.push(byte, &mut |piece| {
                if cancel.is_stopped() {
                    return false;
                }
                full.push_str(&piece);
                events.send(ProviderEvent::Chunk(piece)).is_ok()
            })? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn push(&mut self, byte: u8, sink: &mut impl FnMut(String) -> bool) -> Result<bool, String> {
        if self.after_cr && byte == b'\n' {
            self.after_cr = false;
            return Ok(false);
        }
        self.after_cr = byte == b'\r';
        if byte != b'\r' && byte != b'\n' {
            if self.line.len() >= MAX_SSE {
                return Err("SSE line exceeds limit".into());
            }
            self.line.push(byte);
            return Ok(false);
        }
        let bytes = std::mem::take(&mut self.line);
        let line = std::str::from_utf8(&bytes).map_err(|_| "invalid UTF-8 in SSE stream")?;
        if line.is_empty() {
            if self.framed_events >= MAX_EVENTS {
                return Err("provider stream event limit exceeded".into());
            }
            self.framed_events += 1;
            let data = std::mem::take(&mut self.data);
            let event = std::mem::take(&mut self.event);
            self.fields = 0;
            if event == "error" {
                return Err("provider sent an SSE error event".into());
            }
            if data.is_empty() {
                return Ok(false);
            }
            let data = data.strip_suffix('\n').unwrap_or(&data);
            if data == "[DONE]" {
                return Ok(true);
            }
            let value: serde_json::Value =
                serde_json::from_str(data).map_err(|_| "malformed JSON in provider stream")?;
            if value.get("error").is_some() {
                return Err("provider reported a streaming error".into());
            }
            let choices = value
                .get("choices")
                .and_then(|v| v.as_array())
                .ok_or("missing choices in provider stream")?;
            for choice in choices {
                if choice.get("index").and_then(|v| v.as_u64()).unwrap_or(0) != 0 {
                    continue;
                }
                let reason = choice.get("finish_reason").filter(|v| !v.is_null());
                if let Some(reason) = reason {
                    match reason.as_str() {
                        Some("stop" | "tool_calls" | "function_call") => {}
                        Some("length") => {}
                        Some("content_filter") => {
                            return Err(
                                "provider output blocked (finish_reason: content_filter)".into()
                            )
                        }
                        _ => return Err("unsupported provider finish_reason".into()),
                    }
                }
                if let Some(deltas) = choice.pointer("/delta/tool_calls").filter(|v| !v.is_null()) {
                    self.collect_call_deltas(deltas)?;
                }
                if let Some(piece) = choice.pointer("/delta/content").filter(|v| !v.is_null()) {
                    let piece = piece.as_str().ok_or("invalid content in provider stream")?;
                    if !piece.is_empty() {
                        if piece.len() > MAX_RESPONSE_BYTES - self.response_bytes {
                            return Err("provider response byte limit exceeded".into());
                        }
                        if self.delta_events >= MAX_EVENTS {
                            return Err("provider delta event limit exceeded".into());
                        }
                        self.response_bytes += piece.len();
                        self.delta_events += 1;
                        if !sink(piece.to_string()) {
                            return Ok(true);
                        }
                    }
                }
                if reason.and_then(|v| v.as_str()) == Some("length") {
                    return Err("provider output truncated (finish_reason: length)".into());
                }
            }
            return Ok(false);
        }
        if line.starts_with(':') {
            return Ok(false);
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        if self.fields >= MAX_FIELDS_PER_EVENT {
            return Err("SSE event field limit exceeded".into());
        }
        self.fields += 1;
        match field {
            "data" => {
                if self.data.len() + value.len() + 1 > MAX_SSE {
                    return Err("SSE event exceeds limit".into());
                }
                self.data.push_str(value);
                self.data.push('\n');
            }
            "event" => {
                if value.len() > MAX_EVENT_NAME {
                    return Err("SSE event name exceeds limit".into());
                }
                self.event = value.to_string();
            }
            _ => {}
        }
        Ok(false)
    }
}

pub(crate) fn describe_transport(err: reqwest::Error) -> String {
    // Do not expose URLs (which may carry credentials), headers, or provider bodies.
    if err.is_timeout() {
        return "the provider did not answer in time; check the address and the network".into();
    }
    // Walk the error chain for a coarse cause. Only fixed words are returned, never the text.
    let mut chain = String::new();
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&err);
    while let Some(error) = source {
        chain.push_str(&error.to_string().to_lowercase());
        chain.push(' ');
        source = error.source();
    }
    transport_hint(&chain, err.is_connect()).into()
}

fn transport_hint(chain: &str, connect: bool) -> &'static str {
    if chain.contains("socks") {
        "the SSH proxy refused or dropped the connection; check the proxy host and its access to the provider"
    } else if chain.contains("certificate") || chain.contains("tls") || chain.contains("handshake")
    {
        "the TLS handshake failed; check the provider certificate and address"
    } else if chain.contains("dns") || chain.contains("resolve") {
        "the provider name could not be resolved; check the address"
    } else if connect {
        "cannot connect to the provider; check the address, port and network"
    } else {
        "cannot reach the provider; check the address, certificates and network"
    }
}

/// Only status categories: provider-controlled bodies can echo credentials.
pub(crate) fn describe_status(status: u16) -> String {
    match status {
        401 | 403 => "the API key was refused".to_string(),
        404 => "the address or the model was not found".to_string(),
        429 => "the provider's rate limit was hit".to_string(),
        code => format!("the provider answered with status {code}"),
    }
}

#[cfg(test)]
const TEST_SRV_DER: &[u8] = &[
    48, 130, 1, 191, 48, 130, 1, 101, 160, 3, 2, 1, 2, 2, 20, 109, 67, 6, 255, 8, 252, 101, 225,
    182, 231, 61, 250, 197, 219, 38, 219, 156, 48, 62, 196, 48, 10, 6, 8, 42, 134, 72, 206, 61, 4,
    3, 2, 48, 26, 49, 24, 48, 22, 6, 3, 85, 4, 3, 12, 15, 75, 111, 114, 84, 101, 114, 109, 32, 84,
    101, 115, 116, 32, 67, 65, 48, 32, 23, 13, 50, 54, 49, 50, 49, 48, 49, 55, 52, 55, 52, 51, 90,
    24, 15, 50, 49, 50, 54, 49, 49, 49, 54, 49, 55, 52, 55, 52, 51, 90, 48, 20, 49, 18, 48, 16, 6,
    3, 85, 4, 3, 12, 9, 108, 111, 99, 97, 108, 104, 111, 115, 116, 48, 89, 48, 19, 6, 7, 42, 134,
    72, 206, 61, 2, 1, 6, 8, 42, 134, 72, 206, 61, 3, 1, 7, 3, 66, 0, 4, 193, 77, 29, 78, 115, 35,
    10, 49, 155, 246, 154, 232, 203, 176, 195, 134, 58, 34, 106, 255, 4, 169, 248, 142, 7, 107,
    200, 184, 56, 18, 107, 105, 12, 226, 41, 156, 184, 16, 101, 72, 247, 40, 49, 101, 33, 185, 112,
    64, 123, 53, 142, 144, 109, 162, 155, 186, 94, 238, 32, 213, 238, 155, 37, 66, 163, 129, 140,
    48, 129, 137, 48, 9, 6, 3, 85, 29, 19, 4, 2, 48, 0, 48, 11, 6, 3, 85, 29, 15, 4, 4, 3, 2, 7,
    128, 48, 19, 6, 3, 85, 29, 37, 4, 12, 48, 10, 6, 8, 43, 6, 1, 5, 5, 7, 3, 1, 48, 26, 6, 3, 85,
    29, 17, 4, 19, 48, 17, 130, 9, 108, 111, 99, 97, 108, 104, 111, 115, 116, 135, 4, 127, 0, 0, 1,
    48, 29, 6, 3, 85, 29, 14, 4, 22, 4, 20, 254, 166, 57, 236, 182, 209, 11, 66, 91, 250, 127, 126,
    33, 72, 122, 95, 77, 94, 193, 207, 48, 31, 6, 3, 85, 29, 35, 4, 24, 48, 22, 128, 20, 132, 176,
    232, 254, 195, 119, 172, 131, 203, 17, 157, 152, 175, 147, 242, 140, 115, 21, 231, 223, 48, 10,
    6, 8, 42, 134, 72, 206, 61, 4, 3, 2, 3, 72, 0, 48, 69, 2, 32, 22, 126, 210, 248, 216, 165, 9,
    224, 181, 50, 140, 39, 133, 161, 9, 169, 150, 123, 209, 4, 3, 184, 11, 2, 2, 202, 255, 170, 39,
    101, 65, 206, 2, 33, 0, 176, 202, 15, 60, 36, 247, 5, 41, 172, 252, 121, 195, 121, 130, 148,
    70, 233, 136, 18, 127, 76, 156, 235, 220, 31, 68, 241, 156, 165, 130, 200, 42,
];

#[cfg(test)]
const TEST_SRV_KEY_DER: &[u8] = &[
    48, 119, 2, 1, 1, 4, 32, 47, 59, 147, 147, 102, 246, 10, 147, 200, 113, 174, 95, 229, 12, 107,
    108, 117, 101, 169, 42, 168, 149, 58, 129, 137, 123, 196, 82, 92, 84, 71, 45, 160, 10, 6, 8,
    42, 134, 72, 206, 61, 3, 1, 7, 161, 68, 3, 66, 0, 4, 193, 77, 29, 78, 115, 35, 10, 49, 155,
    246, 154, 232, 203, 176, 195, 134, 58, 34, 106, 255, 4, 169, 248, 142, 7, 107, 200, 184, 56,
    18, 107, 105, 12, 226, 41, 156, 184, 16, 101, 72, 247, 40, 49, 101, 33, 185, 112, 64, 123, 53,
    142, 144, 109, 162, 155, 186, 94, 238, 32, 213, 238, 155, 37, 66,
];

#[cfg(test)]
pub(crate) fn spawn_test_tls_server(responses: usize) -> (SocketAddr, Cancel, JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let cert = rustls_pki_types::CertificateDer::from(TEST_SRV_DER.to_vec());
    let key = rustls_pki_types::PrivateKeyDer::Sec1(rustls_pki_types::PrivateSec1KeyDer::from(
        TEST_SRV_KEY_DER.to_vec(),
    ));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let stop = Cancel::default();
    let worker_stop = stop.clone();
    let handle = std::thread::spawn(move || {
        runtime().unwrap().block_on(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            for _ in 0..responses {
                let accept = tokio::select! {
                    biased;
                    _ = cancelled(&worker_stop) => break,
                    accepted = listener.accept() => accepted,
                };
                let Ok((stream, _)) = accept else {
                    break;
                };
                let acceptor = acceptor.clone();
                if let Ok(mut tls) = acceptor.accept(stream).await {
                    let mut buf = [0u8; 4096];
                    let mut read = Vec::new();
                    while let Ok(n) = tls.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        read.extend_from_slice(&buf[..n]);
                        if read.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&read);
                    let first_line = req.lines().next().unwrap_or("");
                    let (status, body) = if first_line.starts_with("POST ")
                        && first_line.contains("/responses")
                    {
                        (
                            "200 OK",
                            r#"{"status":"completed","output":[{"type":"web_search_call","status":"completed"},{"type":"message","content":[{"type":"output_text","text":"search ok"}]}]}"#,
                        )
                    } else if first_line.starts_with("POST ") {
                        (
                            "200 OK",
                            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                        )
                    } else {
                        ("200 OK", "{}")
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tls.write_all(reply.as_bytes()).await;
                    let _ = tls.shutdown().await;
                }
            }
        });
    });
    (addr, stop, handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_search_is_a_function_not_a_chat_plugin() {
        let mut settings = crate::profiles::AgentSettings::default();
        settings.web_search.enabled = true;
        settings.web_search.source = crate::profiles::SearchSource::Provider;
        let provider = OpenAi {
            endpoint: "https://example.com/v1".into(),
            model: "fixture".into(),
            api_key: None,
            proxy: None,
            tools: crate::agent::tool_definitions(&settings),
            tool_choice_none: false,
            ignore_tls_verify: false,
        };
        let body = provider.request_body(vec![Message::user("ping")]);
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(
            body["tools"][0]["function"]["name"],
            crate::agent::TOOL_PROVIDER_SEARCH
        );
        assert!(body.get("plugins").is_none());
        assert!(body.get("server_tools").is_none());
    }

    /// Explicitly opt in with KORTERM_TEST_OPENROUTER_KEY and --ignored --exact.
    /// Sends one paid synthetic streaming request; cancellation is tested only on loopback.
    /// The current transport API has no output-token limit option.
    #[test]
    #[ignore = "paid OpenRouter smoke test; requires KORTERM_TEST_OPENROUTER_KEY"]
    fn openrouter_live_stream_completes() {
        let key = std::env::var("KORTERM_TEST_OPENROUTER_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
            .expect("KORTERM_TEST_OPENROUTER_KEY must be set and nonempty");
        let provider = OpenAi {
            endpoint: "https://openrouter.ai/api/v1".into(),
            model: "openai/gpt-4.1-nano".into(),
            api_key: Some(Zeroizing::new(key)),
            proxy: None,
            tools: Vec::new(),
            tool_choice_none: false,
            ignore_tls_verify: false,
        };

        let cancel = Cancel::default();
        let (tx, rx) = mpsc::channel();
        let handle = provider.stream(vec![Message::user("Reply with OK")], tx, cancel.clone());
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut chunks = String::new();
        let mut done = None;
        let mut failed = None;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(remaining) {
                Ok(ProviderEvent::Chunk(piece)) => chunks.push_str(&piece),
                Ok(ProviderEvent::ToolCalls(_)) => {}
                Ok(ProviderEvent::Done(full)) => {
                    done = Some(full);
                    break;
                }
                Ok(ProviderEvent::Failed(error)) => {
                    failed = Some(match error.as_str() {
                        "the provider name could not be resolved; check the address" => {
                            "OpenRouter failed: DNS resolution"
                        }
                        "the TLS handshake failed; check the provider certificate and address" => {
                            "OpenRouter failed: TLS handshake"
                        }
                        "cannot connect to the provider; check the address, port and network" => {
                            "OpenRouter failed: connection"
                        }
                        "the API key was refused" => "OpenRouter failed: authentication",
                        "the provider's rate limit was hit" => "OpenRouter failed: rate limit",
                        _ => "OpenRouter failed: transport or protocol (details suppressed)",
                    });
                    break;
                }
                Err(_) => break,
            }
        }
        // Always cancel and bound worker cleanup before asserting; never format events,
        // provider errors, answers or the provider (which owns the credential).
        cancel.stop();
        let cleanup = std::time::Instant::now() + Duration::from_secs(3);
        while !handle.is_finished() && std::time::Instant::now() < cleanup {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            handle.is_finished(),
            "OpenRouter worker did not stop in time"
        );
        assert!(handle.join().is_ok(), "OpenRouter worker panicked");
        if let Some(reason) = failed {
            panic!("{reason}");
        }
        let full = done.expect("OpenRouter stream did not complete before the deadline");
        assert!(full == chunks, "OpenRouter chunks and completion differ");
        assert!(
            !chunks.is_empty(),
            "OpenRouter returned no streamed content"
        );
        assert!(
            full.trim() == "OK",
            "OpenRouter did not return the synthetic answer"
        );
    }

    #[test]
    fn precancelled_stream_never_connects_to_loopback() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let provider = OpenAi {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            model: "fixture".into(),
            api_key: None,
            proxy: None,
            tools: Vec::new(),
            tool_choice_none: false,
            ignore_tls_verify: false,
        };
        let cancel = Cancel::default();
        cancel.stop();
        let (tx, rx) = mpsc::channel();
        let worker = provider.stream(vec![Message::user("Reply with OK")], tx, cancel);

        // Observe the listener, not just Done: even an immediately closed TCP connection
        // would remain in the accept queue and would disprove cancellation before HTTP.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            match listener.accept() {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Ok(_) => panic!("pre-cancelled stream opened a TCP connection"),
                Err(_) => panic!("cannot observe loopback listener"),
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            worker.is_finished(),
            "pre-cancelled worker did not stop in time"
        );
        assert!(worker.join().is_ok(), "pre-cancelled worker panicked");
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "pre-cancelled stream left a queued TCP connection"
        );
        assert!(matches!(rx.try_recv(), Ok(ProviderEvent::Done(full)) if full.is_empty()));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn endpoint_validation_requires_https_except_for_loopback() {
        for endpoint in [
            "https://api.openai.com/v1",
            "http://localhost:11434/v1",
            "http://127.0.0.1:8080/v1",
            "http://[::1]:8080/v1",
        ] {
            assert!(OpenAi::validate_endpoint(endpoint).is_ok(), "{endpoint}");
        }
        for endpoint in [
            "http://api.openai.com/v1",
            "ftp://localhost/v1",
            "https:///v1",
            "https://user:password@api.openai.com/v1",
            "https://api.openai.com/v1?token=secret",
            "https://api.openai.com/v1#fragment",
        ] {
            assert!(OpenAi::validate_endpoint(endpoint).is_err(), "{endpoint}");
        }
    }

    #[test]
    fn proxy_validation_accepts_only_socks_without_query_or_fragment() {
        for proxy in ["socks5://127.0.0.1:1080", "socks5h://jump.example:1080"] {
            assert!(OpenAi::validate_proxy(proxy).is_ok(), "{proxy}");
        }
        for proxy in [
            "http://127.0.0.1:8080",
            "socks4://127.0.0.1:1080",
            "socks5://127.0.0.1:1080?token=secret",
            "socks5://127.0.0.1:1080#fragment",
        ] {
            assert!(OpenAi::validate_proxy(proxy).is_err(), "{proxy}");
        }
    }

    #[test]
    fn transport_hint_names_the_cause_without_echoing_the_error_text() {
        assert!(
            transport_hint("socks connect error: host unreachable", true).contains("SSH proxy")
        );
        assert!(transport_hint("invalid peer certificate", true).contains("TLS"));
        assert!(transport_hint("dns error: failed to lookup", true).contains("resolved"));
        assert!(transport_hint("tcp connect error", true).contains("cannot connect"));
        assert!(!transport_hint("https://user:secret@host", false).contains("secret"));
    }

    fn read_sse(
        bytes: impl AsRef<[u8]>,
        mut sink: impl FnMut(String) -> bool,
    ) -> Result<(), String> {
        let mut parser = Sse::default();
        for &byte in bytes.as_ref() {
            if parser.push(byte, &mut sink)? {
                return Ok(());
            }
        }
        Err("premature EOF".into())
    }

    fn collect(rx: mpsc::Receiver<ProviderEvent>) -> Vec<ProviderEvent> {
        let mut events = Vec::new();
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
            let end = matches!(event, ProviderEvent::Done(_) | ProviderEvent::Failed(_));
            events.push(event);
            if end {
                break;
            }
        }
        events
    }

    #[test]
    fn mock_streams_and_completes() {
        let (tx, rx) = mpsc::channel();
        let handle = Mock.stream(vec![Message::user("hello")], tx, Cancel::default());
        let events = collect(rx);
        handle.join().unwrap();
        let chunks: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                ProviderEvent::Chunk(piece) => Some(piece.clone()),
                _ => None,
            })
            .collect();
        assert!(chunks.len() > 5);
        let Some(ProviderEvent::Done(full)) = events.last() else {
            panic!("expected Done, got {events:?}");
        };
        assert_eq!(*full, chunks.concat());
        assert!(full.contains("Mock answer"));
    }

    #[test]
    fn mock_reports_failure_when_asked() {
        let (tx, rx) = mpsc::channel();
        let handle = Mock.stream(
            vec![Message::user("please fail now")],
            tx,
            Cancel::default(),
        );
        let events = collect(rx);
        handle.join().unwrap();
        assert!(matches!(events.last(), Some(ProviderEvent::Failed(_))));
    }

    #[test]
    fn cancel_keeps_the_partial_answer() {
        let (tx, rx) = mpsc::channel();
        let cancel = Cancel::default();
        let handle = Mock.stream(vec![Message::user("hello")], tx, cancel.clone());
        // The first chunk takes at most ~20 ms; stop right after it arrived.
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(first, ProviderEvent::Chunk(_)));
        cancel.stop();
        let mut last_done = None;
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
            if let ProviderEvent::Done(partial) = event {
                last_done = Some(partial);
                break;
            }
        }
        handle.join().unwrap();
        let partial = last_done.expect("a cancelled stream still ends with Done");
        assert!(!partial.is_empty());
        assert!(partial.len() < 80, "stopped early: {partial}");
    }

    fn feed_calls(chunks: &[&str]) -> Vec<ToolCall> {
        let mut parser = Sse::default();
        for chunk in chunks {
            let deltas: serde_json::Value = serde_json::from_str(chunk).unwrap();
            parser.collect_call_deltas(&deltas).unwrap();
        }
        parser.take_calls()
    }

    #[test]
    fn tool_calls_without_index_split_on_a_new_id() {
        let calls = feed_calls(&[
            r#"[{"id":"a","function":{"name":"web_search","arguments":"{\"query\":"}}]"#,
            r#"[{"function":{"arguments":"\"x\"}"}}]"#,
            r#"[{"id":"b","function":{"name":"run_command","arguments":"{}"}}]"#,
        ]);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].function.arguments, r#"{"query":"x"}"#);
        assert_eq!(calls[1].function.name, "run_command");
    }

    #[test]
    fn tool_calls_that_repeat_the_id_without_index_stay_one_call() {
        let calls = feed_calls(&[
            r#"[{"id":"a","function":{"name":"web_search","arguments":"{\"query\":"}}]"#,
            r#"[{"id":"a","function":{"arguments":"\"x\"}"}}]"#,
        ]);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "a");
        assert_eq!(calls[0].function.arguments, r#"{"query":"x"}"#);
    }

    #[test]
    fn answer_only_keeps_the_tools_and_forbids_their_use() {
        let provider = OpenAi {
            endpoint: "https://example.invalid/v1".into(),
            model: "m".into(),
            api_key: None,
            proxy: None,
            tools: vec![serde_json::json!({"type":"function"})],
            tool_choice_none: false,
            ignore_tls_verify: false,
        };
        assert!(Mock.answer_only().is_none());
        assert!(OpenAi {
            tools: Vec::new(),
            ..provider.clone()
        }
        .answer_only()
        .is_none());
        assert_eq!(provider.answer_only().unwrap().kind(), "openai");
    }

    #[test]
    fn sse_reader_extracts_content_and_stops_at_done() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\", world\"}}]}\n\n",
            "data: [DONE]\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\n",
        );
        let mut out = Vec::new();
        read_sse(stream, |piece| {
            out.push(piece);
            true
        })
        .unwrap();
        assert_eq!(out, ["Hello", ", world"]);
    }

    #[test]
    fn sse_sink_can_stop_the_stream() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n";
        let mut out = Vec::new();
        read_sse(stream, |piece| {
            out.push(piece);
            false
        })
        .unwrap();
        assert_eq!(out, ["a"]);
    }

    fn read_fixture_request(socket: &mut std::net::TcpStream) {
        use std::io::{BufRead, Read};
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = std::io::BufReader::new(socket);
        let mut headers = Vec::new();
        loop {
            let n = reader.read_until(b'\n', &mut headers).unwrap();
            assert!(n > 0, "EOF before HTTP headers");
            assert!(headers.len() <= 64 * 1024, "fixture header limit");
            if headers.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let headers = String::from_utf8(headers).unwrap();
        let length: usize = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse().unwrap())
            })
            .unwrap_or(0);
        assert!(length < 64 * 1024);
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
    }

    fn fixture(
        reply: Vec<u8>,
        socks: bool,
    ) -> (
        OpenAi,
        mpsc::Receiver<()>,
        mpsc::Receiver<()>,
        JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (closed_tx, closed_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut buffer = [0; 4096];
            if socks {
                assert!(socket.read(&mut buffer).unwrap() > 0);
            } else {
                read_fixture_request(&mut socket);
                socket.write_all(&reply).unwrap();
            }
            ready_tx.send(()).unwrap();
            // The server keeps the connection open: cancellation must close the peer.
            match socket.read(&mut buffer) {
                Ok(0) => {}
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset => {}
                other => panic!("request socket did not close: {other:?}"),
            }
            closed_tx.send(()).unwrap();
        });
        (
            OpenAi {
                endpoint: format!("http://{address}"),
                model: "fixture".into(),
                api_key: None,
                proxy: socks.then(|| format!("socks5h://{address}")),
                tools: Vec::new(),
                tool_choice_none: false,
                ignore_tls_verify: false,
            },
            closed_rx,
            ready_rx,
            handle,
        )
    }

    #[test]
    fn runtime_drives_loopback_tcp_without_workspace_features() {
        runtime().unwrap().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                let (client, server) =
                    tokio::join!(tokio::net::TcpStream::connect(address), listener.accept(),);
                assert!(client.is_ok(), "loopback TCP connect failed");
                assert!(server.is_ok(), "loopback TCP accept failed");
            })
            .await
            .expect("runtime did not drive loopback TCP in time");
        });
    }

    #[test]
    fn cancellation_closes_stalled_transport_and_worker() {
        for (reply, socks) in [
            (Vec::new(), false),
            (
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n".to_vec(),
                false,
            ),
            (b"HTTP/1.1 200 OK\r\n\r\n: keepalive\n\n".to_vec(), false),
            (Vec::new(), true),
        ] {
            let (provider, closed, ready, server) = fixture(reply, socks);
            let (tx, rx) = mpsc::channel();
            let cancel = Cancel::default();
            let worker = provider.stream(vec![], tx, cancel.clone());
            ready.recv_timeout(Duration::from_secs(10)).unwrap();
            let start = std::time::Instant::now();
            cancel.stop();
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(3)).unwrap(),
                ProviderEvent::Done(_)
            ));
            closed.recv_timeout(Duration::from_secs(3)).unwrap();
            while !worker.is_finished() && start.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(worker.is_finished(), "worker did not terminate");
            worker.join().unwrap();
            server.join().unwrap();
        }
    }

    #[test]
    fn fixture_streams_validate_completion_and_failures() {
        use std::io::Write;
        for (body, success) in [
            ("data: {\"choices\":[{\"delta\":{\"content\":\"hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n", true),
            ("data: broken\n\n", false),
            ("data: {\"error\":{\"message\":\"failed\"}}\n\n", false),
            ("event: error\ndata: {}\n\n", false),
            ("data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n\n", false),
            ("data: {\"choices\":[{\"finish_reason\":\"content_filter\"}]}\n\n", false),
            ("data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n", false),
            ("data: [DONE]", false),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                read_fixture_request(&mut socket);
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
                socket.write_all(reply.as_bytes()).unwrap();
            });
            let provider = OpenAi { endpoint: format!("http://{address}"), model: "fixture".into(), api_key: None, proxy: None, tools: Vec::new(), tool_choice_none: false, ignore_tls_verify: false };
            let (tx, rx) = mpsc::channel();
            let worker = provider.stream(vec![], tx, Cancel::default());
            let events = collect(rx);
            worker.join().unwrap(); server.join().unwrap();
            assert_eq!(matches!(events.last(), Some(ProviderEvent::Done(_))), success, "{body}: {events:?}");
            if !success { assert!(matches!(events.last(), Some(ProviderEvent::Failed(_)))); }
        }
    }

    #[test]
    fn sse_framing_is_bounded_and_supports_multiline_crlf() {
        let mut text = String::new();
        read_sse(": comment\r\ndata: {\r\ndata: \"choices\":[{\"delta\":{\"content\":\"é\"}}]}\r\n\r\ndata: [DONE]\r\n\r\n", |p| { text.push_str(&p); true }).unwrap();
        assert_eq!(text, "é");
        assert!(read_sse(vec![b'x'; MAX_SSE + 1], |_| true).is_err());
        let event = format!("data: {}\n", "x".repeat(MAX_SSE / 2));
        assert!(read_sse(event.repeat(3), |_| true).is_err());
        assert!(read_sse(b"data: \xff\n\n", |_| true).is_err());
        assert!(read_sse(
            format!("event: {}\n\n", "x".repeat(MAX_EVENT_NAME + 1)),
            |_| true
        )
        .is_err());
        let fields = (0..=MAX_FIELDS_PER_EVENT)
            .map(|_| "x: ignored\n")
            .collect::<String>();
        assert!(read_sse(format!("{fields}\n"), |_| true).is_err());
    }

    #[test]
    fn cancellation_interrupts_a_large_parsing_batch() {
        let cancel = Cancel::default();
        let bytes = b": keepalive\n\n".repeat(500_000);
        let (tx, rx) = mpsc::channel();
        let mut parser = Sse::default();
        let mut full = String::new();
        let mut consumed = 0;
        runtime().unwrap().block_on(async {
            let (result, ()) = tokio::join!(
                parser.feed(&bytes, &mut consumed, &mut full, &tx, &cancel),
                async {
                    tokio::task::yield_now().await;
                    cancel.stop();
                }
            );
            assert!(result.unwrap());
        });
        assert!(consumed < bytes.len());
        assert!(rx.try_recv().is_err());
        assert!(full.is_empty());
    }

    #[test]
    fn response_limits_apply_before_the_sink() {
        let mut parser = Sse::default();
        let piece = "é".repeat(32 * 1024);
        let frame = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":{}}}}}]}}\n\n",
            serde_json::to_string(&piece).unwrap()
        );
        let mut bytes = 0;
        let mut sink = |p: String| {
            bytes += p.len();
            true
        };
        for _ in 0..16 {
            for byte in frame.bytes() {
                parser.push(byte, &mut sink).unwrap();
            }
        }
        let error = frame
            .bytes()
            .find_map(|byte| parser.push(byte, &mut sink).err())
            .unwrap();
        assert!(error.contains("response byte limit"));
        assert_eq!(bytes, MAX_RESPONSE_BYTES);

        let mut parser = Sse::default();
        let frame = b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n";
        let mut count = 0;
        let mut sink = |_: String| {
            count += 1;
            true
        };
        for _ in 0..MAX_EVENTS {
            for &byte in frame {
                parser.push(byte, &mut sink).unwrap();
            }
        }
        assert!(frame
            .iter()
            .find_map(|&byte| parser.push(byte, &mut sink).err())
            .is_some());
        assert_eq!(count, MAX_EVENTS);
    }

    #[test]
    fn length_keeps_final_delta_but_filter_suppresses_it() {
        for (reason, expected) in [("length", "last"), ("content_filter", "")] {
            let frame = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"last\"}},\"finish_reason\":\"{reason}\"}}]}}\n\n");
            let mut text = String::new();
            let err = read_sse(frame, |p| {
                text.push_str(&p);
                true
            })
            .unwrap_err();
            assert!(err.contains(reason));
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn http_and_sse_errors_do_not_echo_credentials() {
        let secret = "fixture-secret-not-a-real-key";
        for body in [
            secret.to_string(),
            format!("{{\"error\":{{\"message\":\"{secret}\"}}}}"),
        ] {
            let reply = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let (mut provider, closed, ready, server) = fixture(reply.into_bytes(), false);
            provider.api_key = Some(Zeroizing::new(secret.to_owned()));
            let (tx, rx) = mpsc::channel();
            let worker = provider.stream(vec![], tx, Cancel::default());
            ready.recv_timeout(Duration::from_secs(10)).unwrap();
            let events = collect(rx);
            worker.join().unwrap();
            closed.recv_timeout(Duration::from_secs(3)).unwrap();
            server.join().unwrap();
            assert_eq!(
                events,
                [ProviderEvent::Failed("the API key was refused".into())]
            );
        }
        let json_body = format!("{{\"error\":{{\"message\":\"{secret}\"}}}}");
        let reply = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n{json_body}",
            json_body.len()
        );
        let (provider, closed, ready, server) = fixture(reply.into_bytes(), false);
        let err = check_connection_cancellable(
            &provider.endpoint,
            Some(secret),
            None,
            &Cancel::default(),
        )
        .unwrap_err();
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        closed.recv_timeout(Duration::from_secs(3)).unwrap();
        server.join().unwrap();
        assert_eq!(err, "the API key was refused");
        assert!(!err.contains(secret));
        for frame in [
            format!("data: {{\"error\":{{\"message\":\"{secret}\"}}}}\n\n"),
            format!("event: error\ndata: {secret}\n\n"),
        ] {
            let err = read_sse(frame, |_| true).unwrap_err();
            assert!(!err.contains(secret));
        }
    }

    #[test]
    fn undrained_delta_queue_has_a_finite_budget() {
        use std::io::Write;
        let body =
            "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n".repeat(MAX_EVENTS + 1);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            read_fixture_request(&mut socket);
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).unwrap();
        });
        let provider = OpenAi {
            endpoint: format!("http://{address}"),
            model: "fixture".into(),
            api_key: None,
            proxy: None,
            tools: Vec::new(),
            tool_choice_none: false,
            ignore_tls_verify: false,
        };
        let (tx, rx) = mpsc::channel();
        let worker = provider.stream(vec![], tx, Cancel::default());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !worker.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(worker.is_finished());
        worker.join().unwrap();
        server.join().unwrap();
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), MAX_EVENTS + 1);
        assert!(matches!(events.last(), Some(ProviderEvent::Failed(_))));
    }

    #[test]
    fn status_descriptions_are_generic() {
        assert_eq!(describe_status(401), "the API key was refused");
        assert_eq!(
            describe_status(404),
            "the address or the model was not found"
        );
    }

    // Test-only self-signed CA ("KorTerm Test CA") and localhost/127.0.0.1 leaf certificate.
    const TEST_CA_DER: &[u8] = &[
        48, 130, 1, 122, 48, 130, 1, 32, 160, 3, 2, 1, 2, 2, 20, 53, 3, 182, 190, 122, 50, 11, 134,
        223, 81, 53, 75, 106, 179, 155, 44, 227, 162, 83, 13, 48, 10, 6, 8, 42, 134, 72, 206, 61,
        4, 3, 2, 48, 26, 49, 24, 48, 22, 6, 3, 85, 4, 3, 12, 15, 75, 111, 114, 84, 101, 114, 109,
        32, 84, 101, 115, 116, 32, 67, 65, 48, 32, 23, 13, 50, 54, 49, 50, 49, 48, 49, 55, 52, 55,
        52, 51, 90, 24, 15, 50, 49, 50, 54, 49, 49, 49, 54, 49, 55, 52, 55, 52, 51, 90, 48, 26, 49,
        24, 48, 22, 6, 3, 85, 4, 3, 12, 15, 75, 111, 114, 84, 101, 114, 109, 32, 84, 101, 115, 116,
        32, 67, 65, 48, 89, 48, 19, 6, 7, 42, 134, 72, 206, 61, 2, 1, 6, 8, 42, 134, 72, 206, 61,
        3, 1, 7, 3, 66, 0, 4, 106, 172, 108, 142, 156, 155, 18, 37, 115, 112, 73, 123, 102, 3, 174,
        15, 75, 39, 92, 93, 234, 111, 0, 114, 98, 109, 41, 163, 8, 113, 20, 65, 69, 159, 181, 2,
        64, 160, 60, 10, 125, 75, 125, 67, 93, 173, 228, 222, 113, 196, 81, 151, 208, 245, 153,
        175, 174, 86, 66, 68, 23, 68, 223, 111, 163, 66, 48, 64, 48, 15, 6, 3, 85, 29, 19, 1, 1,
        255, 4, 5, 48, 3, 1, 1, 255, 48, 14, 6, 3, 85, 29, 15, 1, 1, 255, 4, 4, 3, 2, 1, 6, 48, 29,
        6, 3, 85, 29, 14, 4, 22, 4, 20, 132, 176, 232, 254, 195, 119, 172, 131, 203, 17, 157, 152,
        175, 147, 242, 140, 115, 21, 231, 223, 48, 10, 6, 8, 42, 134, 72, 206, 61, 4, 3, 2, 3, 72,
        0, 48, 69, 2, 33, 0, 243, 199, 16, 130, 163, 226, 245, 47, 91, 244, 63, 151, 245, 197, 47,
        127, 169, 225, 101, 220, 9, 226, 127, 148, 162, 68, 9, 243, 134, 160, 204, 13, 2, 32, 78,
        238, 158, 208, 12, 47, 200, 75, 183, 222, 56, 13, 114, 53, 137, 6, 166, 126, 119, 96, 121,
        47, 110, 38, 38, 141, 220, 23, 177, 27, 166, 56,
    ];
    fn der_to_pem(der: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut encoded = String::new();
        for chunk in der.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
            let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
            let n = (b0 << 16) | (b1 << 8) | b2;
            encoded.push(TABLE[((n >> 18) & 63) as usize] as char);
            encoded.push(TABLE[((n >> 12) & 63) as usize] as char);
            encoded.push(if chunk.len() > 1 {
                TABLE[((n >> 6) & 63) as usize] as char
            } else {
                '='
            });
            encoded.push(if chunk.len() > 2 {
                TABLE[(n & 63) as usize] as char
            } else {
                '='
            });
        }
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for line in encoded.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).unwrap());
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
        pem
    }

    #[test]
    fn tls_verification_blocks_untrusted_cert_unless_ignored() {
        let (addr, stop, server) = spawn_test_tls_server(4);
        let endpoint = format!("https://{addr}/v1");
        let err =
            check_connection_cancellable_with_tls(&endpoint, None, None, false, &Cancel::default())
                .unwrap_err();
        assert_eq!(
            err,
            "the TLS handshake failed; check the provider certificate and address"
        );
        check_connection_cancellable_with_tls(&endpoint, None, None, true, &Cancel::default())
            .unwrap();

        let strict_provider = OpenAi {
            endpoint: endpoint.clone(),
            model: "fixture".into(),
            api_key: None,
            proxy: None,
            tools: Vec::new(),
            tool_choice_none: false,
            ignore_tls_verify: false,
        };
        let (tx, rx) = mpsc::channel();
        let worker = strict_provider.stream(vec![Message::user("hi")], tx, Cancel::default());
        let events = collect(rx);
        worker.join().unwrap();
        assert_eq!(
            events.last(),
            Some(&ProviderEvent::Failed(
                "the TLS handshake failed; check the provider certificate and address".into()
            ))
        );

        let insecure_provider = OpenAi {
            ignore_tls_verify: true,
            ..strict_provider
        };
        let (tx, rx) = mpsc::channel();
        let worker = insecure_provider.stream(vec![Message::user("hi")], tx, Cancel::default());
        let events = collect(rx);
        worker.join().unwrap();
        assert_eq!(events.last(), Some(&ProviderEvent::Done("ok".into())));
        stop.stop();
        server.join().unwrap();
    }

    #[test]
    fn host_native_ca_trusts_custom_root_certificate() {
        const CHILD_ENDPOINT: &str = "KORTERM_TEST_NATIVE_CA_ENDPOINT";
        if let Ok(endpoint) = std::env::var(CHILD_ENDPOINT) {
            check_connection_cancellable_with_tls(&endpoint, None, None, false, &Cancel::default())
                .unwrap();
            let provider = OpenAi {
                endpoint,
                model: "fixture".into(),
                api_key: None,
                proxy: None,
                tools: Vec::new(),
                tool_choice_none: false,
                ignore_tls_verify: false,
            };
            let (tx, rx) = mpsc::channel();
            let worker = provider.stream(vec![Message::user("hi")], tx, Cancel::default());
            let events = collect(rx);
            worker.join().unwrap();
            assert_eq!(events.last(), Some(&ProviderEvent::Done("ok".into())));
            return;
        }

        use std::io::Write;
        let mut ca_file = tempfile::NamedTempFile::new().unwrap();
        ca_file
            .write_all(der_to_pem(TEST_CA_DER).as_bytes())
            .unwrap();
        ca_file.flush().unwrap();

        let (addr, stop, server) = spawn_test_tls_server(2);
        let endpoint = format!("https://{addr}/v1");
        let exe = std::env::current_exe().unwrap();
        let output = std::process::Command::new(exe)
            .args([
                "providers::tests::host_native_ca_trusts_custom_root_certificate",
                "--exact",
                "--nocapture",
            ])
            .env("SSL_CERT_FILE", ca_file.path())
            .env(CHILD_ENDPOINT, &endpoint)
            .output()
            .unwrap();
        stop.stop();
        assert!(
            output.status.success(),
            "native CA child failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        server.join().unwrap();
    }
}
