//! Actual asynchronous HTTP. Both streaming and buffered operations start in
//! open(): identical policy, DNS pinning, headers and credentials. No automatic
//! redirects, retries, proxy discovery or vendor-specific payload modifications.
use crate::{
    credential::CredentialVault,
    media::{LeaseScope, MediaBroker},
    policy::{error, HttpAudit, NetworkPolicy, Result},
};
use bgx_adapter_v2_ports::{
    decimal_u64, resource_policy,
    wire::{HostPortCallV2HttpRequest as HttpRequest, HostPortCallV2HttpResponse as HttpResponse},
};
use bgx_adapter_v2_transport::Control;
use bgx_adapter_v2_validator::{media::valid_basename, SchemaRegistry};
use futures_util::{stream, StreamExt};
use serde_json::json;
use std::{
    collections::VecDeque,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub const SYNCHRONOUS_WAIT_FEATURE: &str = "synchronous-http-wait-v1";

fn reqwest_error_kind(err: &reqwest::Error) -> String {
    let mut kinds = Vec::new();
    if err.is_timeout() {
        kinds.push("timeout");
    }
    if err.is_connect() {
        kinds.push("connect");
    }
    if err.is_body() {
        kinds.push("body");
    }
    if err.is_decode() {
        kinds.push("decode");
    }
    if err.is_request() {
        kinds.push("request");
    }
    if err.is_status() {
        kinds.push("status");
    }
    if err.is_redirect() {
        kinds.push("redirect");
    }
    if err.is_builder() {
        kinds.push("builder");
    }
    if kinds.is_empty() {
        "other".into()
    } else {
        kinds.join("+")
    }
}

fn find_io_error_kind(err: &(dyn std::error::Error + 'static)) -> Option<std::io::ErrorKind> {
    let mut current = err.source();
    while let Some(source) = current {
        if let Some(io_err) = source.downcast_ref::<std::io::Error>() {
            return Some(io_err.kind());
        }
        current = source.source();
    }
    None
}

fn sanitize_transport_detail(raw: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for ch in raw.chars() {
        let c = if ch.is_control() { ' ' } else { ch };
        if c == ' ' {
            if !last_space && !out.is_empty() {
                if out.len() + 1 > 180 {
                    break;
                }
                out.push(' ');
                last_space = true;
            }
        } else {
            if out.len() + c.len_utf8() > 180 {
                break;
            }
            out.push(c);
            last_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.contains("://") {
        "redacted".into()
    } else {
        trimmed.into()
    }
}

pub(crate) fn format_reqwest_error(
    summary: &str,
    err: reqwest::Error,
    received_bytes: u64,
    elapsed: Duration,
) -> String {
    let err = err.without_url();
    let kind = reqwest_error_kind(&err);
    let io_kind = find_io_error_kind(&err)
        .map(|k| format!("{k:?}"))
        .unwrap_or_else(|| "none".into());
    let mut causes = Vec::new();
    let mut current = std::error::Error::source(&err);
    while let Some(source) = current {
        let text = sanitize_transport_detail(&source.to_string());
        if !text.is_empty() && causes.last().map(String::as_str) != Some(text.as_str()) {
            causes.push(text);
        }
        if causes.len() >= 3 {
            break;
        }
        current = source.source();
    }
    let detail = if causes.is_empty() {
        sanitize_transport_detail(&err.to_string())
    } else {
        sanitize_transport_detail(&causes.join(": "))
    };
    format!(
        "{summary} (kind={kind}, io={io_kind}, received_bytes={received_bytes}, elapsed_ms={}, detail={detail})",
        elapsed.as_millis()
    )
}

#[derive(Clone)]
pub struct MediaAccess {
    pub broker: Arc<Mutex<MediaBroker>>,
    pub scope: LeaseScope,
}
impl MediaAccess {
    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut MediaBroker, &LeaseScope) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let owner = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut broker = owner
                .broker
                .lock()
                .map_err(|_| error("INTERNAL_ERROR", "Development media broker lock failed"))?;
            f(&mut broker, &owner.scope)
        })
        .await
        .map_err(|_| {
            error(
                "INTERNAL_ERROR",
                "Development media operation could not finish",
            )
        })?
    }
    async fn body(
        &self,
        handle: &str,
        control: &Control,
    ) -> Result<(reqwest::Body, u64, String, String, bool)> {
        let h = handle.to_string();
        let (stat, file_name) = self
            .run(move |b, s| Ok((b.info(s, &h)?, b.file_name(s, &h)?)))
            .await?;
        let length = decimal_u64(&stat.r#byte_length)
            .map_err(|_| error("INVALID_INPUT", "Media length is invalid"))?;
        let access = self.clone();
        let handle = handle.to_string();
        let c = control.clone();
        let chunks = stream::try_unfold(
            (access, handle, 0u64, c),
            move |(access, handle, offset, control)| async move {
                if offset == length {
                    return Ok(None);
                }
                let read_handle = handle.clone();
                let c = control.clone();
                let bytes = access
                    .run(move |b, s| {
                        b.read(
                            s,
                            &read_handle,
                            offset,
                            resource_policy()["limits"]["maxHttpChunkBytes"]
                                .as_u64()
                                .unwrap() as usize,
                            &c,
                        )
                    })
                    .await
                    .map_err(|_| std::io::Error::other("Managed upload media is unavailable"))?;
                if bytes.is_empty() {
                    return Err(std::io::Error::other(
                        "Managed upload ended before measured byte length",
                    ));
                }
                let next = offset + bytes.len() as u64;
                Ok(Some((bytes, (access, handle, next, control))))
            },
        );
        Ok((
            reqwest::Body::wrap_stream(chunks),
            length,
            stat.r#mime,
            file_name,
            matches!(
                stat.r#kind,
                bgx_adapter_v2_ports::wire::HostPortCallV2MediaStatKind::V3
            ), // wire: file
        ))
    }
}
pub struct OpenedHttp {
    pub response: reqwest::Response,
    pub control: Control,
    pub(crate) synchronous_wait: bool,
}
struct OutputGuard {
    access: MediaAccess,
    handle: String,
    control: Control,
    armed: bool,
}
impl Drop for OutputGuard {
    fn drop(&mut self) {
        if self.armed {
            self.control.cancel();
            let access = self.access.clone();
            let handle = self.handle.clone();
            tokio::task::spawn_blocking(move || {
                let cleanup = access
                    .broker
                    .lock()
                    .map_err(|_| error("INTERNAL_ERROR", "Media cleanup lock failed"))
                    .and_then(|mut b| b.discard(&access.scope, &handle));
                if let Err(error) = cleanup {
                    eprintln!("SDK HTTP media cleanup failed: {}", error.r#message);
                }
            });
        }
    }
}
#[path = "result_links.rs"]
mod result_links;

pub struct HttpBroker {
    result_links: result_links::ResultLinks,
    pub policy: NetworkPolicy,
    pub credentials: Arc<Mutex<CredentialVault>>,
    pub media: MediaAccess,
    schema: SchemaRegistry,
    audit: Mutex<VecDeque<HttpAudit>>,
    before_send: Option<(Arc<dyn crate::before_send::BeforeSendSink>, String)>,
    call_index: AtomicU64,
    managed_recovery_route: Option<crate::managed_route::ManagedRecoveryRoute>,
    synchronous_wait: bool,
}
impl HttpBroker {
    pub fn new(
        policy: NetworkPolicy,
        credentials: Arc<Mutex<CredentialVault>>,
        media: MediaAccess,
    ) -> Result<Self> {
        if policy.scope() != &media.scope {
            return Err(error(
                "PERMISSION_DENIED",
                "HTTP and media request scopes differ",
            ));
        }
        Ok(Self {
            policy,
            credentials,
            media,
            schema: SchemaRegistry::public()
                .map_err(|_| error("INTERNAL_ERROR", "Public HTTP schema unavailable"))?,
            result_links: Default::default(),
            audit: Mutex::new(VecDeque::new()),
            before_send: None,
            call_index: AtomicU64::new(0),
            managed_recovery_route: None,
            synchronous_wait: false,
        })
    }
    pub(crate) fn with_synchronous_wait(mut self) -> Self {
        self.synchronous_wait = true;
        self
    }
    pub fn with_before_send(
        mut self,
        sink: Arc<dyn crate::before_send::BeforeSendSink>,
        operation_id: String,
    ) -> Self {
        self.before_send = Some((sink, operation_id));
        self
    }
    pub(crate) fn with_managed_recovery_route(
        mut self,
        route: crate::managed_route::ManagedRecoveryRoute,
    ) -> Self {
        self.managed_recovery_route = Some(route);
        self
    }
    pub fn audit(&self) -> Result<Vec<HttpAudit>> {
        Ok(self
            .audit
            .lock()
            .map_err(|_| error("INTERNAL_ERROR", "HTTP audit lock failed"))?
            .iter()
            .cloned()
            .collect())
    }
    fn record(&self, entry: HttpAudit) -> Result<()> {
        let mut events = self
            .audit
            .lock()
            .map_err(|_| error("INTERNAL_ERROR", "HTTP audit lock failed"))?;
        events.push_back(entry);
        let max = resource_policy()["limits"]["maxStateBytes"]
            .as_u64()
            .unwrap() as usize;
        while serde_json::to_vec(&*events)
            .map_err(|_| error("INTERNAL_ERROR", "HTTP audit encoding failed"))?
            .len()
            > max
        {
            events.pop_front();
        }
        Ok(())
    }
    pub async fn guarded<T>(
        &self,
        control: &Control,
        future: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        self.policy.check(self.policy.scope())?;
        tokio::select! {biased;
            _=control.cancelled()=>Err(error("CANCELLED","Local HTTP operation cancelled; remote outcome is not confirmed")),
            _=control.expired()=>Err(error("TIMEOUT","HTTP request deadline exhausted")),
            _=self.policy.revoked()=>Err(error("PERMISSION_DENIED","Network permission was revoked")),
            value=future=>value,
        }
    }
    pub async fn open(
        &self,
        plan: &HttpRequest,
        credential: Option<&str>,
        control: &Control,
    ) -> Result<OpenedHttp> {
        self.open_transport(plan, credential, control, None, false)
            .await
    }

    pub(crate) async fn open_websocket_upgrade(
        &self,
        plan: &HttpRequest,
        credential: Option<&str>,
        control: &Control,
        key: &str,
    ) -> Result<OpenedHttp> {
        if self.managed_recovery_route.is_some() {
            return Err(error(
                "PERMISSION_DENIED",
                "A managed HTTP recovery route cannot open a WebSocket",
            ));
        }
        self.open_transport(plan, credential, control, Some(key), false)
            .await
    }

    async fn open_transport(
        &self,
        plan: &HttpRequest,
        credential: Option<&str>,
        control: &Control,
        websocket_key: Option<&str>,
        synchronous_wait: bool,
    ) -> Result<OpenedHttp> {
        let plan = serde_json::to_value(plan)
            .map_err(|_| error("INVALID_INPUT", "HTTP plan could not be encoded"))?;
        self.schema
            .validate_at(
                "https://bgxiong.local/vendor-adapter/v2/host-ports.schema.json",
                "/$defs/httpRequest",
                &plan,
            )
            .map_err(|_| {
                error(
                    "INVALID_INPUT",
                    "HTTP plan does not satisfy the public schema",
                )
            })?;
        let mut control = control.clone();
        let timeout = plan["timeoutMs"].as_u64().unwrap();
        // Older adapters copy the local worker budget into each HTTP plan.
        let remote_wait = control.has_remote_wait()
            && websocket_key.is_none()
            && matches!(plan["method"].as_str(), Some("POST" | "GET"));
        let synchronous_wait = synchronous_wait || remote_wait;
        if timeout > 0 && !remote_wait {
            let deadline = Instant::now()
                .checked_add(Duration::from_millis(timeout))
                .ok_or_else(|| {
                    error(
                        "INVALID_INPUT",
                        "HTTP deadline is outside its supported range",
                    )
                })?;
            control.deadline = Some(
                control
                    .deadline
                    .map(|d| d.min(deadline))
                    .unwrap_or(deadline),
            );
        }
        let raw = plan["url"].as_str().unwrap();
        let method = plan["method"].as_str().unwrap();
        let parsed = crate::policy::parse_url(raw)?;
        let mut audit = HttpAudit::new(method, &parsed);
        let routed = self
            .managed_recovery_route
            .as_ref()
            .map(|r| r.destination(&plan, credential))
            .transpose()?;
        audit.managed_recovery_route = self.managed_recovery_route.as_ref().map(|r| r.audit());
        let result = self
            .guarded(&control, async {
                let origin = parsed.origin().ascii_serialization();
                let original = if !self.policy.origins().contains(&origin)
                    && websocket_key.is_none() && routed.is_none()
                    && self.result_links.permits(&plan, credential)
                {
                    self.policy.resolve_result_link(raw).await?
                } else {
                    self.policy.resolve(self.policy.scope(), raw).await?
                };
                let destination = if let Some(routed) = &routed {
                    self.policy.resolve(self.policy.scope(), routed).await?
                } else { original };
                let headers = self
                    .credentials
                    .lock()
                    .map_err(|_| error("INTERNAL_ERROR", "Development credential lock failed"))?
                    .headers(&self.policy, &destination.origin, &plan, credential)?;
                let mut client = reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .resolve_to_addrs(destination.url.host_str().unwrap(), &destination.addresses);
                if websocket_key.is_some() {
                    client = client.http1_only().retry(reqwest::retry::never());
                }
                if synchronous_wait {
                    client = client.connect_timeout(Duration::from_secs(30)).retry(reqwest::retry::never());
                }
                let client = client.build()
                    .map_err(|_| {
                        error(
                            "RESOURCE_UNAVAILABLE",
                            "Cannot initialize authorized HTTP transport",
                        )
                    })?;
                let method = reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|_| error("INVALID_INPUT", "HTTP method is invalid"))?;
                if plan["body"]["kind"]=="multipart"&&headers.contains_key(reqwest::header::CONTENT_TYPE){return Err(error("INVALID_INPUT","Multipart boundary and content type are generated by the HTTP transport"));}
                if websocket_key.is_some() && headers.keys().any(|name| {
                    matches!(name.as_str(), "connection" | "upgrade" | "transfer-encoding" | "content-length")
                        || name.as_str().starts_with("sec-websocket-")
                }) {
                    return Err(error("PERMISSION_DENIED", "WebSocket handshake headers are generated by the host"));
                }
                let mut request = client.request(method, destination.url).headers(headers);
                if let Some(key) = websocket_key {
                    request = request
                        .header(reqwest::header::CONNECTION, "Upgrade")
                        .header(reqwest::header::UPGRADE, "websocket")
                        .header("sec-websocket-version", "13")
                        .header("sec-websocket-key", key);
                }
                match plan["body"]["kind"].as_str().unwrap() {
                    "none" => {}
                    "bytes" => {
                        let bytes: Vec<u8> = serde_json::from_value(plan["body"]["bytes"].clone())
                            .map_err(|_| error("INVALID_INPUT", "HTTP bytes are invalid"))?;
                        if bytes.len() as u64
                            > resource_policy()["limits"]["maxBufferedHttpBytes"]
                                .as_u64()
                                .unwrap()
                        {
                            return Err(error(
                                "BUDGET_EXCEEDED",
                                "Buffered HTTP request exceeds the public byte budget",
                            ));
                        }
                        request = request.body(bytes);
                    }
                    "media" => {
                        let (body, length, _, _, _) = self
                            .media
                            .body(plan["body"]["handle"].as_str().unwrap(), &control)
                            .await?;
                        request = request
                            .header(reqwest::header::CONTENT_LENGTH, length)
                            .body(body);
                    }
                    "multipart" => {
                        let mut form = reqwest::multipart::Form::new();
                        for part in plan["body"]["parts"].as_array().unwrap() {
                            let name = part["name"].as_str().unwrap();
                            if part["kind"] == "field" {
                                let value = part["value"].as_str().unwrap();
                                if value.len() as u64
                                    > resource_policy()["limits"]["maxBufferedHttpBytes"]
                                        .as_u64()
                                        .unwrap()
                                {
                                    return Err(error(
                                        "BUDGET_EXCEEDED",
                                        "Multipart field exceeds the public byte budget",
                                    ));
                                }
                                form = form.text(name.to_string(), value.to_string());
                            } else {
                                let filename = part["fileName"].as_str().unwrap();
                                if !valid_basename(filename) {
                                    return Err(error(
                                        "INVALID_INPUT",
                                        "Multipart file name must be a basename",
                                    ));
                                }
                                let (body, length, mime, measured_name, opaque_kind) = self
                                    .media
                                    .body(part["handle"].as_str().unwrap(), &control)
                                    .await?;
                                // Opaque bytes have no detected format. A negotiated transport
                                // alias does not rename the durable object or assert a MIME.
                                let opaque_alias = self.policy.permits_opaque_file_upload_names()
                                    && opaque_kind && mime == "application/octet-stream"
                                    && std::path::Path::new(&measured_name).extension().is_some_and(|ext| ext == "bin");
                                if !opaque_alias && std::path::Path::new(filename).extension()!=std::path::Path::new(&measured_name).extension(){return Err(error("INVALID_INPUT","Multipart file extension differs from measured media format"));}
                                if part["mime"] != mime {
                                    return Err(error(
                                        "INVALID_INPUT",
                                        "Multipart MIME differs from measured media",
                                    ));
                                }
                                let file =
                                    reqwest::multipart::Part::stream_with_length(body, length)
                                        .file_name(filename.to_string())
                                        .mime_str(&mime)
                                        .map_err(|_| {
                                            error(
                                                "INVALID_INPUT",
                                                "Measured multipart MIME is invalid",
                                            )
                                        })?;
                                form = form.part(name.to_string(), file);
                            }
                        }
                        request = request.multipart(form);
                    }
                    _ => return Err(error("INVALID_INPUT", "Unsupported HTTP body kind")),
                }
                self.policy.check(self.policy.scope())?;
                if let Some((sink, operation_id)) = &self.before_send {
                    let mut audit_body = crate::before_send::body(&plan, &self.media, &control).await?;
                    let index = self.call_index.fetch_add(1, Ordering::SeqCst) + 1;
                    let record = {
                        let vault = self.credentials.lock().map_err(|_| error("INTERNAL_ERROR", "Credential audit lock failed"))?;
                        audit_body.redact_urls(&vault);
                        let mut record = json!({"schemaVersion":1,"type":"before_send",
                            "exchangeId":uuid::Uuid::new_v4().to_string(),"requestId":self.media.scope.request_id,
                            "callIndex":index,"operationId":operation_id,"method":plan["method"],
                            "url":crate::before_send::redact_url(raw, &vault),"body":audit_body.value,"text":audit_body.text});
                        crate::before_send::redact(&mut record, &vault);
                        record
                    };
                    // This await is inside guarded(): cancellation/deadline/revocation still apply.
                    sink.persist(&record).await?;
                    self.policy.check(self.policy.scope())?;
                }
                if let Some(route) = &self.managed_recovery_route { route.check_live()?; }
                let _waiting = if synchronous_wait { control.pause_local_budget() } else { None };
                let send_started_at = Instant::now();
                request.send().await.map_err(|err| {
                    error(
                        "RESOURCE_UNAVAILABLE",
                        &format_reqwest_error(
                            "Authorized HTTP connection failed; upstream outcome may be unknown",
                            err,
                            0,
                            send_started_at.elapsed(),
                        ),
                    )
                })
            })
            .await;
        audit.outcome = if result.is_ok() {
            "response_headers"
        } else {
            "failed"
        }
        .into();
        audit.status = result.as_ref().ok().map(|r| r.status().as_u16());
        self.record(audit)?;
        Ok(OpenedHttp {
            response: result.map_err(|mut cause| {
                cause.message = format!(
                    "{}; HTTP method: {}; test address: {}/ (origin only; credentials, path and query omitted)",
                    cause.message, plan["method"].as_str().unwrap_or("unknown"),
                    parsed.origin().ascii_serialization()
                );
                cause
            })?,
            control,
            synchronous_wait,
        })
    }
    pub async fn execute(
        &self,
        plan: &HttpRequest,
        credential: Option<&str>,
        control: &Control,
    ) -> Result<HttpResponse> {
        let value = serde_json::to_value(plan)
            .map_err(|_| error("INVALID_INPUT", "HTTP plan could not be encoded"))?;
        let buffered = value["sink"]["kind"] == "buffer";
        let max = if buffered {
            let max = value["sink"]["maxBytes"].as_u64().unwrap();
            if max
                > resource_policy()["limits"]["maxBufferedHttpBytes"]
                    .as_u64()
                    .unwrap()
            {
                return Err(error(
                    "BUDGET_EXCEEDED",
                    "HTTP response buffer exceeds public policy",
                ));
            }
            max as usize
        } else {
            0
        };
        let synchronous_wait =
            self.synchronous_wait && value["method"] == "POST" && value["timeoutMs"] == 0;
        let opened = self
            .open_transport(plan, credential, control, None, synchronous_wait)
            .await?;
        let opened_at = Instant::now();
        let status = opened.response.status().as_u16();
        // Some guests keep the original API JSON as a media receipt. Never duplicate
        // an unbounded file or grant links from anonymous downloads.
        let remember = (200..300).contains(&status) && credential.is_some()
            && self.managed_recovery_route.is_none()
            && value["url"].as_str().is_some_and(|url| url.starts_with("https://"));
        let mut headers = vec![];
        let mut header_bytes = 0usize;
        for (name, value) in opened.response.headers() {
            let value = value
                .to_str()
                .map_err(|_| error("INVALID_INPUT", "Upstream returned a non-text HTTP header"))?;
            header_bytes = header_bytes
                .checked_add(name.as_str().len() + value.len())
                .ok_or_else(|| error("BUDGET_EXCEEDED", "HTTP header length overflow"))?;
            if header_bytes as u64
                > resource_policy()["limits"]["maxFrameBytes"]
                    .as_u64()
                    .unwrap()
            {
                return Err(error(
                    "BUDGET_EXCEEDED",
                    "HTTP headers exceed public policy",
                ));
            }
            headers.push(json!({"name":name.as_str(),"value":value}));
        }
        let handle = if buffered {
            None
        } else {
            Some(self.media.run(|b, s| b.create_detected(s)).await?)
        };
        let mut output_guard = handle.as_ref().map(|h| OutputGuard {
            access: self.media.clone(),
            handle: h.clone(),
            control: opened.control.clone(),
            armed: true,
        });
        let result = self
            .guarded(&opened.control, async {
                let mut stream = opened.response.bytes_stream();
                let mut bytes = Vec::new();
                let mut received: u64 = 0;
                loop {
                    let chunk = {
                        let _waiting = if opened.synchronous_wait {
                            opened.control.pause_local_budget()
                        } else {
                            None
                        };
                        stream.next().await
                    };
                    let Some(chunk) = chunk else { break };
                    self.policy.check(self.policy.scope())?;
                    let chunk = chunk.map_err(|err| {
                        error(
                            "RESOURCE_UNAVAILABLE",
                            &format_reqwest_error(
                                "HTTP response body was interrupted",
                                err,
                                received,
                                opened_at.elapsed(),
                            ),
                        )
                    })?;
                    received = received.saturating_add(chunk.len() as u64);
                    if buffered {
                        if chunk.len() > max.saturating_sub(bytes.len()) {
                            return Err(error(
                                "BUDGET_EXCEEDED",
                                "HTTP response exceeded its explicit buffer budget",
                            ));
                        }
                        bytes.extend_from_slice(&chunk);
                    } else {
                        if remember && received <= 2 * 1024 * 1024 {
                            bytes.extend_from_slice(&chunk);
                        }
                        for piece in chunk.chunks(
                            resource_policy()["limits"]["maxHttpChunkBytes"]
                                .as_u64()
                                .unwrap() as usize,
                        ) {
                            let h = handle.as_ref().unwrap().clone();
                            let part = piece.to_vec();
                            let c = opened.control.clone();
                            self.media
                                .run(move |b, s| b.write(s, &h, &part, &c))
                                .await?;
                        }
                    }
                }
                let payload = if let Some(handle) = &handle {
                    let h = handle.clone();
                    let c = opened.control.clone();
                    self.media.run(move |b, s| b.finish(s, &h, &c)).await?;
                    if remember && received == bytes.len() as u64 {
                        self.result_links.remember(&bytes);
                    }
                    json!({"kind":"media","handle":handle})
                } else {
                    if remember {
                        self.result_links.remember(&bytes);
                    }
                    json!({"kind":"buffered","bytes":bytes})
                };
                serde_json::from_value(json!({"status":status,"headers":headers,"payload":payload}))
                    .map_err(|_| error("INTERNAL_ERROR", "HTTP result could not be encoded"))
            })
            .await;
        if result.is_err() {
            if let Some(handle) = handle {
                self.media.run(move |b, s| b.discard(s, &handle)).await?;
            }
        }
        if let Some(guard) = &mut output_guard {
            guard.armed = false;
        }
        result
    }
}
