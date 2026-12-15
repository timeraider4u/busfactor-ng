//! `serve` (v2): a web server, on 127.0.0.1 by default, whose page shows
//! the bus factor of a history. The server computes it, natively, whenever
//! the page's mode, metric, X or Y change, reads other repositories when the
//! page asks, and takes history files the page uploads.
//!
//! There is no token: the URL is plain. Two checks keep other web pages out.
//! A request whose Host does not name 127.0.0.1 or localhost is refused,
//! which stops DNS rebinding. A request that could change something (any
//! method but GET and HEAD) must also carry an Origin equal to `http://` and
//! its own Host, which stops other sites, and pages on other localhost
//! ports, from posting to it. Neither check looks at the server's own port,
//! so the page works under any port that a container maps to it.
//!
//! Other users of the same machine can still reach the port, and they can
//! send any Origin. They can therefore make the server clone a URL, with this
//! user's git credentials and SSH keys, or read any repository this user can
//! read, and fetch its history. This risk is accepted; the container image
//! isolates it, since there the server sees only the mounted folders and has
//! no credentials.
//!
//! Histories are kept in memory while the server runs, each mode's history
//! resolved once (see [`Analysis`]). A URL is cloned again
//! only when the page asks to; a local repository is read again when its
//! branches, tags, `HEAD` or shallow boundary changed. With `--clones`, a
//! URL's clone also stays on disk, in a sub-folder of that directory, and a
//! later server reads it from there instead of cloning; whoever can use the
//! server can then also fill that disk.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use busfactor_rs_core::analysis::Analysis;
use busfactor_rs_core::compat::Mode;
use busfactor_rs_core::metric::{Strategy, Thresholds};
use busfactor_rs_git::CloneProgress;
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::{Progress, SourceArgs, report};

/// The page's entry module.
const SERVE_MODULE: (&str, &str) = ("serve.js", include_str!("../ui/js/serve.js"));

const CSP: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; \
                   style-src 'unsafe-inline'; img-src 'self' data:; \
                   frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// The largest request body but an upload: an analysis or compute request is
/// a few hundred bytes.
const BODY_LIMIT: usize = 64 * 1024;
/// The largest history file the page can upload.
const UPLOAD_LIMIT: usize = 512 << 20;

/// A history the server holds.
pub struct Loaded {
    pub analysis: Analysis,
    /// What the page sends to read the same again, for the cache; `None`
    /// for a history file from disk.
    pub source: Option<SourceArgs>,
}

struct Served {
    page: String,
    /// `--clones`: where URLs' clones are kept.
    clones: Option<PathBuf>,
    state: Mutex<Histories>,
}

/// The histories read so far and the one analysis that may run.
#[derive(Default)]
struct Histories {
    files: Vec<Arc<Analysis>>,
    /// Index into `files` per [`cache_key`].
    cache: HashMap<String, usize>,
    job: Option<Job>,
    jobs_started: u64,
}

struct Job {
    id: u64,
    source: String,
    started: Instant,
    state: JobState,
}

enum JobState {
    Starting,
    Cloning(Option<CloneProgress>),
    Reading {
        done: usize,
        total: usize,
    },
    /// `cached`: from memory; `kept`: read from a kept clone.
    Done {
        history: usize,
        cached: bool,
        kept: bool,
    },
    Failed(String),
}

impl Job {
    fn status(&self) -> Value {
        let mut status = json!({
            "id": self.id,
            "source": self.source,
            "seconds": self.started.elapsed().as_secs_f64(),
        });
        let fields = match &self.state {
            JobState::Starting => json!({"state": "running", "stage": "starting"}),
            JobState::Cloning(step) => json!({
                "state": "running",
                "stage": "cloning",
                "task": step.as_ref().map(|s| &s.task),
                "amount": step.as_ref().map(|s| &s.amount),
                "done": step.as_ref().map(|s| s.done),
                "total": step.as_ref().and_then(|s| s.total),
            }),
            JobState::Reading { done, total } => json!({
                "state": "running", "stage": "reading", "done": done, "total": total,
            }),
            JobState::Done {
                history,
                cached,
                kept,
            } => json!({
                "state": "done", "history": history, "cached": cached, "kept": kept,
            }),
            JobState::Failed(error) => json!({"state": "failed", "error": error}),
        };
        let map = status.as_object_mut().expect("an object");
        map.extend(fields.as_object().expect("an object").clone());
        status
    }

    fn running(&self) -> bool {
        !matches!(self.state, JobState::Done { .. } | JobState::Failed(_))
    }
}

impl Served {
    fn new(page: String, initial: Option<Loaded>, clones: Option<PathBuf>) -> Result<Self> {
        let mut histories = Histories::default();
        if let Some(loaded) = initial {
            histories.files.push(Arc::new(loaded.analysis));
            if let Some(source) = &loaded.source {
                histories.cache.insert(cache_key(source)?, 0);
            }
        }
        Ok(Served {
            page,
            clones,
            state: Mutex::new(histories),
        })
    }

    fn state(&self) -> MutexGuard<'_, Histories> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sets the state of job `id`, unless another one replaced it.
    fn set_job(&self, id: u64, state: JobState) {
        if let Some(job) = self.state().job.as_mut().filter(|j| j.id == id) {
            job.state = state;
        }
    }
}

/// Serves on `listen` until Ctrl+C or SIGTERM; port 0 picks a free one.
/// `initial` is the history the page shows first; `clones` is where URLs'
/// clones are kept, if anywhere.
pub fn run(
    page: String,
    initial: Option<Loaded>,
    clones: Option<PathBuf>,
    listen: IpAddr,
    port: u16,
    open_browser: bool,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the server")?;
    runtime.block_on(async {
        let address = SocketAddr::from((listen, port));
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .with_context(|| format!("listening on {address}"))?;
        let port = listener.local_addr()?.port();
        // The Host check takes only these names, and localhost also reaches
        // an IPv6 loopback address.
        let name = match listen {
            IpAddr::V6(ip) if !ip.is_unspecified() => "localhost",
            _ => "127.0.0.1",
        };
        let url = format!("http://{name}:{port}/");
        let app = Router::new()
            .fallback(handle)
            .with_state(Arc::new(Served::new(page, initial, clones)?));
        // On stdout, so that scripts and tests can read the URL.
        println!("Serving at {url}");
        if !listen.is_loopback() {
            warn!(
                "Listening on {listen}, not only on loopback: whoever reaches port {port} can \
                 make this server clone URLs and read the repositories it can read."
            );
            info!(
                "In a container, open the host port that port {port} is published on \
                 instead, if it is another one: the container cannot see it."
            );
        }
        info!("Press Ctrl+C to stop.");
        if open_browser {
            if let Err(e) = open::that_detached(&url) {
                warn!("Could not open a browser ({e}); open {url} yourself.");
            }
        }
        axum::serve(listener, app)
            .with_graceful_shutdown(stop_signal())
            .await
            .context("serving")
    })
}

/// Ctrl+C, or SIGTERM as `podman stop` and `docker stop` send it.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
                return;
            }
            Err(e) => warn!("Cannot wait for SIGTERM ({e}); only Ctrl+C stops the server."),
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn handle(State(served): State<Arc<Served>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let limit = if parts.method == Method::POST && parts.uri.path() == "/histories" {
        UPLOAD_LIMIT
    } else {
        BODY_LIMIT
    };
    let mut response = match axum::body::to_bytes(body, limit).await {
        Ok(body) => {
            respond(
                &served,
                &parts.method,
                parts.uri.path(),
                &parts.headers,
                body,
            )
            .await
        }
        Err(_) => refuse(StatusCode::PAYLOAD_TOO_LARGE, "Request too large."),
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    response
}

async fn respond(
    served: &Arc<Served>,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
    body: Bytes,
) -> Response {
    if !host_allowed(headers) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Host not allowed: open the page via 127.0.0.1 or localhost.",
        );
    }
    if method != Method::GET && method != Method::HEAD {
        if !origin_allowed(headers) {
            return refuse(StatusCode::FORBIDDEN, "Origin not allowed.");
        }
        if method != Method::POST {
            return refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.");
        }
        return match path {
            "/histories" => upload(served, body).await,
            "/analysis" | "/compute" if !json_body(headers) => {
                refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Send JSON.")
            }
            "/analysis" => start_analysis(served, &body),
            "/compute" => compute(served, &body).await,
            _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."),
        };
    }
    match path {
        "/" => file("text/html; charset=utf-8", served.page.clone()),
        "/analysis" => {
            let status = served.state().job.as_ref().map(Job::status);
            json_response(StatusCode::OK, &status.unwrap_or(json!({"state": "idle"})))
        }
        _ => {
            let module = path.strip_prefix("/js/").and_then(|name| {
                report::MODULES
                    .iter()
                    .chain([&SERVE_MODULE])
                    .find(|(n, _)| *n == name)
            });
            match module {
                Some((_, source)) => file("text/javascript; charset=utf-8", *source),
                None => refuse(StatusCode::NOT_FOUND, "Not found."),
            }
        }
    }
}

fn json_body(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|t| t.split(';').next() == Some("application/json"))
}

/// A failed request, as JSON the page shows.
fn failure(status: StatusCode, error: impl std::fmt::Display) -> Response {
    json_response(
        status,
        &json!({"state": "failed", "error": format!("{error:#}")}),
    )
}

/// Runs `work` on a thread of its own, off the async thread.
async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
}

/// Takes a history file from the page, gzip-compressed or not; answers
/// `{"history": <number>}`.
async fn upload(served: &Arc<Served>, body: Bytes) -> Response {
    match off_thread(move || crate::parse_history_file(&body)).await {
        Ok(raw) => {
            let mut state = served.state();
            state.files.push(Arc::new(Analysis::new(raw)));
            let history = state.files.len() - 1;
            json_response(StatusCode::OK, &json!({"history": history}))
        }
        Err(e) => failure(
            StatusCode::BAD_REQUEST,
            format_args!("Not a history file of busfactor-rs: {e:#}"),
        ),
    }
}

/// What the page asks to compute.
struct ComputeRequest {
    history: usize,
    mode: Mode,
    strategy: Strategy,
    thresholds: Thresholds,
}

fn parse_compute(body: &[u8]) -> Result<ComputeRequest> {
    let value: Value = serde_json::from_slice(body).context("not JSON")?;
    let history = value["history"]
        .as_u64()
        .and_then(|h| usize::try_from(h).ok())
        .context("history must be a history's number")?;
    let mode = value["mode"]
        .as_str()
        .and_then(Mode::from_name)
        .context("unknown mode")?;
    let strategy = value["metric"]
        .as_str()
        .and_then(Strategy::from_name)
        .context("unknown metric")?;
    let share = |key: &str| -> Result<Option<f64>> {
        match &value[key] {
            Value::Null => Ok(None),
            v => match v.as_f64() {
                Some(share) if (0.0..=1.0).contains(&share) => Ok(Some(share)),
                _ => bail!("X and Y must be between 0 and 1"),
            },
        }
    };
    Ok(ComputeRequest {
        history,
        mode,
        strategy,
        thresholds: Thresholds {
            primary: share("x")?,
            secondary: share("y")?.context("Y is needed")?,
        },
    })
}

/// The bus factor of a history, as `compute` writes it: `{"project",
/// "reference", "files": {"files.json": "<text>", …}, "stop"}`. `stop` is
/// `{"file", "commit"}` where Gitana's export would have stopped (legacy
/// mode only), else null.
async fn compute(served: &Arc<Served>, body: &[u8]) -> Response {
    let request = match parse_compute(body) {
        Ok(request) => request,
        Err(e) => return failure(StatusCode::BAD_REQUEST, e),
    };
    let Some(analysis) = served.state().files.get(request.history).cloned() else {
        return failure(StatusCode::NOT_FOUND, "No such history.");
    };
    let answer = off_thread(move || {
        let files = analysis.compute(request.mode, request.strategy, request.thresholds);
        let files: serde_json::Map<String, Value> = files
            .into_iter()
            .map(|(name, text)| (name.to_owned(), text.into()))
            .collect();
        let stop = analysis.history(request.mode).1;
        json!({
            "project": analysis.project(),
            "reference": analysis.reference(),
            "files": files,
            "stop": stop.map(|s| json!({"file": s.file, "commit": s.commit})),
        })
    })
    .await;
    json_response(StatusCode::OK, &answer)
}

/// What the page sends to analyze a repository.
struct AnalysisRequest {
    source: SourceArgs,
    /// Read again even when the cache holds this repository.
    again: bool,
}

fn parse_request(body: &[u8]) -> Result<AnalysisRequest> {
    let value: Value = serde_json::from_slice(body).context("not JSON")?;
    let text = |key: &str| -> Result<Option<String>> {
        match &value[key] {
            Value::Null => Ok(None),
            Value::String(s) if s.trim().is_empty() => Ok(None),
            Value::String(s) => Ok(Some(s.trim().to_owned())),
            _ => bail!("{key} must be text"),
        }
    };
    let Some(source) = text("source")? else {
        bail!("give a repository URL or path");
    };
    let depth = match &value["depth"] {
        Value::Null => None,
        v => Some(
            v.as_u64()
                .and_then(|d| u32::try_from(d).ok())
                .and_then(NonZeroU32::new)
                .context("depth must be a whole number above 0")?,
        ),
    };
    Ok(AnalysisRequest {
        source: SourceArgs {
            source,
            reference: text("ref")?,
            depth,
            clone_dir: None,
        },
        again: value["again"].as_bool().unwrap_or(false),
    })
}

fn start_analysis(served: &Arc<Served>, body: &[u8]) -> Response {
    let request = match parse_request(body) {
        Ok(request) => request,
        Err(e) => return failure(StatusCode::BAD_REQUEST, e),
    };
    let mut state = served.state();
    if let Some(job) = state.job.as_ref().filter(|j| j.running()) {
        return json_response(StatusCode::CONFLICT, &job.status());
    }
    state.jobs_started += 1;
    let job = Job {
        id: state.jobs_started,
        source: request.source.source.clone(),
        started: Instant::now(),
        state: JobState::Starting,
    };
    let (id, status) = (job.id, job.status());
    state.job = Some(job);
    drop(state);
    let served = Arc::clone(served);
    std::thread::spawn(move || {
        let outcome = analyze(&served, id, &request);
        let state = match outcome {
            Ok((history, cached, kept)) => JobState::Done {
                history,
                cached,
                kept,
            },
            Err(e) => {
                warn!("{}: {e:#}", request.source.source);
                JobState::Failed(format!("{e:#}"))
            }
        };
        served.set_job(id, state);
    });
    json_response(StatusCode::ACCEPTED, &status)
}

/// The cached history of the request, or a new one; whether it was cached,
/// and whether it was read from a kept clone.
fn analyze(served: &Served, id: u64, request: &AnalysisRequest) -> Result<(usize, bool, bool)> {
    let key = cache_key(&request.source)?;
    if !request.again {
        if let Some(&index) = served.state().cache.get(&key) {
            return Ok((index, true, false));
        }
    }
    let (raw, kept) = crate::read_all_refs_kept(
        &request.source,
        served.clones.as_deref(),
        request.again,
        &JobProgress { served, id },
    )?;
    let mut state = served.state();
    state.files.push(Arc::new(Analysis::new(raw)));
    let index = state.files.len() - 1;
    state.cache.insert(key, index);
    Ok((index, false, kept))
}

/// Tells the page how far the analysis is.
struct JobProgress<'a> {
    served: &'a Served,
    id: u64,
}

impl Progress for JobProgress<'_> {
    fn cloning(&self, _url: &str) {
        self.served.set_job(self.id, JobState::Cloning(None));
    }

    fn clone_step(&self, step: &CloneProgress) {
        self.served
            .set_job(self.id, JobState::Cloning(Some(step.clone())));
    }

    fn reading(&self, done: usize, total: usize) {
        self.served
            .set_job(self.id, JobState::Reading { done, total });
    }

    fn finish(&self) {}
}

/// Requests with equal keys read the same history: a URL with the same ref
/// and depth, or a local repository whose refs did not change.
fn cache_key(source: &SourceArgs) -> Result<String> {
    let reference = source.reference.as_deref().unwrap_or("");
    let local = Path::new(&source.source);
    if local.exists() {
        let path = local
            .canonicalize()
            .with_context(|| format!("reading {}", local.display()))?;
        let refs = busfactor_rs_git::refs_fingerprint(&path)?;
        return Ok(format!("path {} {reference} {refs:x}", path.display()));
    }
    let depth = source.depth.map(|d| d.to_string()).unwrap_or_default();
    Ok(format!("url {} {reference} {depth}", source.source))
}

fn json_response(status: StatusCode, value: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}

fn file(kind: &'static str, body: impl Into<Body>) -> Response {
    ([(header::CONTENT_TYPE, kind)], body.into()).into_response()
}

fn refuse(status: StatusCode, message: &'static str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        message,
    )
        .into_response()
}

/// The names this server answers to.
const HOSTS: [&str; 2] = ["127.0.0.1", "localhost"];

fn host(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST).and_then(|h| h.to_str().ok())
}

/// Host is 127.0.0.1 or localhost, at any port or without one: the port the
/// browser uses may be a container's published host port.
fn host_allowed(headers: &HeaderMap) -> bool {
    let Some(host) = host(headers) else {
        return false;
    };
    let (name, port) = match host.rsplit_once(':') {
        Some((name, p)) => (name, Some(p)),
        None => (host, None),
    };
    HOSTS.iter().any(|h| name.eq_ignore_ascii_case(h))
        && port.is_none_or(|p| p.parse::<u16>().is_ok())
}

/// Origin is `http://` and the request's own Host: the page that sent it
/// was loaded from this server under the same name and port.
fn origin_allowed(headers: &HeaderMap) -> bool {
    let (Some(origin), Some(host)) = (
        headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()),
        host(headers),
    ) else {
        return false;
    };
    origin
        .strip_prefix("http://")
        .is_some_and(|o| o.eq_ignore_ascii_case(host))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use busfactor_rs_core::history::RawHistory;

    use super::*;

    type Headers<'a> = &'a [(header::HeaderName, &'static str)];

    fn headers(pairs: Headers<'_>) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), HeaderValue::from_static(v)))
            .collect()
    }

    /// This repository.
    const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

    /// This repository's history, read once.
    fn own_history() -> &'static RawHistory {
        static RAW: std::sync::OnceLock<RawHistory> = std::sync::OnceLock::new();
        RAW.get_or_init(|| {
            busfactor_rs_git::extract(Path::new(REPO), None).expect("this repository reads")
        })
    }

    /// A server whose history 0 is a tiny one.
    fn served() -> Arc<Served> {
        let raw = RawHistory {
            project: "tiny".into(),
            reference: 0,
            refs: vec!["origin/main".into()],
            commits: Vec::new(),
            mailmap: None,
            tip_files: Vec::new(),
        };
        let initial = Loaded {
            analysis: Analysis::new(raw),
            source: None,
        };
        Arc::new(Served::new("page".into(), Some(initial), None).expect("no source to key"))
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(future)
    }

    fn send(
        served: &Arc<Served>,
        method: Method,
        path: &str,
        h: Headers<'_>,
        body: impl Into<Bytes>,
    ) -> Response {
        block_on(respond(served, &method, path, &headers(h), body.into()))
    }

    fn request(served: &Arc<Served>, method: Method, path: &str, h: Headers<'_>) -> Response {
        send(served, method, path, h, Bytes::new())
    }

    fn status(method: Method, path: &str, h: Headers<'_>) -> StatusCode {
        request(&served(), method, path, h).status()
    }

    const HOST: (header::HeaderName, &str) = (header::HOST, "127.0.0.1:4000");
    const PAGE: [(header::HeaderName, &str); 3] = [
        HOST,
        (header::ORIGIN, "http://127.0.0.1:4000"),
        (header::CONTENT_TYPE, "application/json"),
    ];

    /// Posts `body` to `path` as the page does.
    fn post_to(served: &Arc<Served>, path: &str, body: &Value) -> (StatusCode, Value) {
        let response = send(served, Method::POST, path, &PAGE, body.to_string());
        (response.status(), body_json(response))
    }

    /// Posts `body` to /analysis as the page does.
    fn post(served: &Arc<Served>, body: &Value) -> (StatusCode, Value) {
        post_to(served, "/analysis", body)
    }

    fn body_json(response: Response) -> Value {
        let bytes =
            block_on(axum::body::to_bytes(response.into_body(), usize::MAX)).expect("a body");
        serde_json::from_slice(&bytes).expect("JSON")
    }

    /// Polls /analysis until the job is over.
    fn wait(served: &Arc<Served>) -> Value {
        for _ in 0..600 {
            let status = body_json(request(served, Method::GET, "/analysis", &[HOST]));
            if status["state"] != "running" {
                return status;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the analysis did not end within a minute");
    }

    #[test]
    fn hosts_other_than_loopback_names_are_refused() {
        for host in [
            "127.0.0.1:4000",
            "localhost:4000",
            "LOCALHOST",
            "127.0.0.1",
            // A container's port 8080 published on another host port.
            "127.0.0.1:18080",
        ] {
            assert_eq!(
                status(Method::GET, "/", &[(header::HOST, host)]),
                StatusCode::OK,
                "{host}"
            );
        }
        for host in [
            "evil.example:4000",
            "localhost.evil.example:4000",
            "127.0.0.1.evil.example",
            "127.0.0.1:x",
            "[::1]:4000",
            "0.0.0.0:4000",
        ] {
            assert_eq!(
                status(Method::GET, "/", &[(header::HOST, host)]),
                StatusCode::FORBIDDEN,
                "{host}"
            );
        }
        assert_eq!(status(Method::GET, "/", &[]), StatusCode::FORBIDDEN);
    }

    #[test]
    fn changes_need_the_pages_origin() {
        for path in ["/", "/analysis"] {
            assert_eq!(
                status(Method::POST, path, &[HOST]),
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        for origin in [
            "http://evil.example",
            // A page on another localhost port.
            "http://127.0.0.1:4001",
            "http://localhost:4001",
            // The same server under its other name: not the Host sent.
            "http://localhost:4000",
            "http://127.0.0.1",
            "null",
            "https://127.0.0.1:4000",
        ] {
            assert_eq!(
                status(Method::POST, "/analysis", &[HOST, (header::ORIGIN, origin)]),
                StatusCode::FORBIDDEN,
                "{origin}"
            );
        }
        for (host, origin) in [
            ("127.0.0.1:4000", "http://127.0.0.1:4000"),
            ("localhost:4000", "http://localhost:4000"),
            ("LocalHost:4000", "http://localhost:4000"),
            // A mapped host port: the page's origin carries it, as Host does.
            ("127.0.0.1:18080", "http://127.0.0.1:18080"),
        ] {
            assert_eq!(
                status(
                    Method::POST,
                    "/",
                    &[(header::HOST, host), (header::ORIGIN, origin)]
                ),
                StatusCode::METHOD_NOT_ALLOWED,
                "{host} {origin}"
            );
        }
    }

    #[test]
    fn serves_page_and_modules() {
        let host = [(header::HOST, "localhost:4000")];
        for path in ["/", "/analysis", "/js/report.js", "/js/serve.js"] {
            assert_eq!(status(Method::GET, path, &host), StatusCode::OK, "{path}");
        }
        for path in [
            "/js/",
            "/js/../serve.rs",
            "/histories/0",
            "/report.html",
            "/pkg/busfactor_rs_wasm.js",
        ] {
            assert_eq!(
                status(Method::GET, path, &host),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }

    #[test]
    fn computes_as_the_cli_does() {
        let served = served();
        let gz = crate::gzip_history(own_history()).expect("gzip");
        let upload = send(&served, Method::POST, "/histories", &PAGE, gz);
        assert_eq!(upload.status(), StatusCode::OK);
        assert_eq!(body_json(upload), json!({"history": 1}));

        let own = Analysis::new(own_history().clone());
        for mode in Mode::ALL {
            for strategy in Strategy::ALL {
                let request = json!({
                    "history": 1, "mode": mode.name(), "metric": strategy.name(),
                    "x": null, "y": 0.5,
                });
                let (status, answer) = post_to(&served, "/compute", &request);
                assert_eq!(status, StatusCode::OK, "{request}");
                let thresholds = Thresholds {
                    primary: None,
                    secondary: 0.5,
                };
                for (name, text) in own.compute(mode, strategy, thresholds) {
                    assert_eq!(answer["files"][name], json!(text), "{request} {name}");
                }
                assert_eq!(answer["project"], own.project());
                assert_eq!(answer["reference"], own.reference());
                assert_eq!(answer["stop"], Value::Null);
            }
        }
        let (status, answer) = post_to(
            &served,
            "/compute",
            &json!({"history": 0, "mode": "fixed", "metric": "last_change", "x": 0.25, "y": 1}),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["project"], "tiny");
    }

    #[test]
    fn compute_and_upload_requests_are_checked() {
        let served = served();
        let ok =
            json!({"history": 0, "mode": "legacy", "metric": "last_change", "x": null, "y": 0.5});
        let with = |key: &str, value: Value| {
            let mut body = ok.clone();
            body[key] = value;
            body
        };
        for body in [
            with("mode", json!("modern")),
            with("metric", json!("lines")),
            with("x", json!(1.5)),
            with("y", json!(-0.1)),
            with("y", Value::Null),
            with("x", json!("0.5")),
            with("history", json!("0")),
        ] {
            let (status, answer) = post_to(&served, "/compute", &body);
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(answer["state"], "failed", "{body}");
        }
        let (status, _) = post_to(&served, "/compute", &with("history", json!(1)));
        assert_eq!(status, StatusCode::NOT_FOUND);
        let form = [HOST, (header::ORIGIN, "http://127.0.0.1:4000")];
        let plain = send(&served, Method::POST, "/compute", &form, ok.to_string());
        assert_eq!(plain.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let elsewhere = [HOST, (header::ORIGIN, "http://127.0.0.1:4001")];
        let foreign = send(&served, Method::POST, "/histories", &elsewhere, "{}");
        assert_eq!(foreign.status(), StatusCode::FORBIDDEN);

        for body in [&b"{}"[..], b"\x1f\x8b broken", b"not json"] {
            let response = send(&served, Method::POST, "/histories", &PAGE, body);
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(served.state().files.len(), 1);
    }

    #[test]
    fn analysis_requests_are_checked() {
        let served = served();
        let form = [HOST, (header::ORIGIN, "http://127.0.0.1:4000")];
        assert_eq!(
            request(&served, Method::POST, "/analysis", &form).status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        for body in [
            json!({}),
            json!({"source": "  "}),
            json!({"source": 1}),
            json!({"source": "https://example.com/x.git", "depth": 0}),
            json!({"source": "https://example.com/x.git", "depth": "500"}),
        ] {
            let (status, answer) = post(&served, &body);
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(answer["state"], "failed", "{body}");
        }
        let idle = body_json(request(&served, Method::GET, "/analysis", &[HOST]));
        assert_eq!(idle, json!({"state": "idle"}));

        // Only one analysis runs at a time.
        served.state().job = Some(Job {
            id: 7,
            source: "elsewhere".into(),
            started: Instant::now(),
            state: JobState::Reading { done: 1, total: 2 },
        });
        let (status, answer) = post(&served, &json!({"source": "https://example.com/x.git"}));
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            (&answer["id"], &answer["stage"]),
            (&json!(7), &json!("reading"))
        );
    }

    #[test]
    fn analyzes_a_local_repository_once_and_reports_failures() {
        let served = served();
        let repo = REPO;
        let (status, answer) = post(&served, &json!({"source": repo}));
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(answer["state"], "running");
        let done = wait(&served);
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(done["cached"], false);
        assert_eq!(done["history"], 1);
        assert_eq!(
            served.state().files[1].project(),
            own_history().project,
            "{done}"
        );

        // The refs did not change, so the same history comes back.
        post(&served, &json!({"source": repo, "ref": null}));
        let again = wait(&served);
        assert_eq!(
            (&again["history"], &again["cached"]),
            (&json!(1), &json!(true))
        );
        // Unless the page asks to read it again.
        post(&served, &json!({"source": repo, "again": true}));
        let fresh = wait(&served);
        assert_eq!(
            (&fresh["history"], &fresh["cached"]),
            (&json!(2), &json!(false))
        );

        post(&served, &json!({"source": repo, "ref": "no-such-branch"}));
        let failed = wait(&served);
        assert_eq!(failed["state"], "failed");
        let error = failed["error"].as_str().expect("an error");
        assert!(error.contains("no-such-branch"), "{error}");
    }

    #[test]
    fn keeps_clones_for_later_servers() {
        let clones = tempfile::tempdir().expect("a temporary directory");
        let path = Path::new(REPO).canonicalize().expect("this repository");
        let url = format!("file://{}", path.display());
        let request = json!({"source": url, "depth": 3});
        let folder = crate::clone_folder(&url, None, NonZeroU32::new(3));
        let name = path.file_name().expect("a name").to_owned();
        let kept_repo = clones.path().join(&folder).join(&name);
        let server = || {
            Arc::new(
                Served::new("page".into(), None, Some(clones.path().to_owned()))
                    .expect("no source to key"),
            )
        };

        let first = server();
        post(&first, &request);
        let cloned = wait(&first);
        assert_eq!(
            (&cloned["state"], &cloned["kept"]),
            (&json!("done"), &json!(false)),
            "{cloned}"
        );
        assert!(kept_repo.is_dir(), "no clone in {}", kept_repo.display());
        let project = first.state().files[0].project().to_owned();
        assert_eq!(project, name.to_string_lossy());

        // A later server reads the kept clone instead of cloning again.
        let second = server();
        post(&second, &request);
        let reused = wait(&second);
        assert_eq!(
            (&reused["kept"], &reused["cached"]),
            (&json!(true), &json!(false)),
            "{reused}"
        );
        assert_eq!(second.state().files[0].project(), project);

        // Read again clones anew, in place of the kept one.
        post(&second, &json!({"source": url, "depth": 3, "again": true}));
        let fresh = wait(&second);
        assert_eq!(fresh["kept"], false, "{fresh}");
        let mut folders: Vec<_> = std::fs::read_dir(clones.path())
            .expect("the clones folder")
            .map(|e| e.expect("an entry").file_name())
            .collect();
        folders.sort();
        assert_eq!(folders, [std::ffi::OsString::from(&folder)]);
    }
}
