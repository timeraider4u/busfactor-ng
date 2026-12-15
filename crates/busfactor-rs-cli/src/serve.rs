//! `serve` (v2): a web server on 127.0.0.1 whose page recomputes the bus
//! factor in WebAssembly from a history file, and asks the server to read
//! other repositories.
//!
//! There is no token: the URL is plain. Two checks keep other web pages out.
//! A request whose Host is not 127.0.0.1 or localhost at this port is refused,
//! which stops DNS rebinding. A request that could change something (any
//! method but GET and HEAD) must also carry the page's own Origin, which stops
//! other sites from posting to it.
//!
//! Other users of the same machine can still reach the port, and they can
//! send any Origin. They can therefore make the server clone a URL, with this
//! user's git credentials and SSH keys, or read any repository this user can
//! read, and fetch its history. This risk is accepted: the container image
//! (M10) is the place to isolate it.
//!
//! Histories are kept in memory while the server runs. A URL is cloned again
//! only when the page asks to; a local repository is read again when its
//! branches, tags, `HEAD` or shallow boundary changed.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use busfactor_rs_git::CloneProgress;
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::{Progress, SourceArgs, report};

/// The page's entry module; it loads the WebAssembly package itself.
const SERVE_MODULE: (&str, &str) = ("serve.js", include_str!("../ui/js/serve.js"));

/// The package of `scripts/build-wasm.sh`, when it was there at build time.
#[cfg(wasm_ui)]
const WASM_PKG: Option<[(&str, &str, &[u8]); 2]> = Some([
    (
        "busfactor_rs_wasm.js",
        "text/javascript",
        include_bytes!(concat!(env!("BUSFACTOR_WASM_PKG"), "/busfactor_rs_wasm.js")),
    ),
    (
        "busfactor_rs_wasm_bg.wasm",
        "application/wasm",
        include_bytes!(concat!(
            env!("BUSFACTOR_WASM_PKG"),
            "/busfactor_rs_wasm_bg.wasm"
        )),
    ),
]);
#[cfg(not(wasm_ui))]
const WASM_PKG: Option<[(&str, &str, &[u8]); 2]> = None;

/// Whether this binary can run the page's computations.
pub const HAS_WASM: bool = WASM_PKG.is_some();

const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
                   connect-src 'self'; style-src 'unsafe-inline'; img-src 'self' data:; \
                   frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// The largest request body: an analysis request is a few hundred bytes.
const BODY_LIMIT: usize = 64 * 1024;

/// A history file the server holds, gzip-compressed.
pub struct Loaded {
    pub bytes: Vec<u8>,
    /// What the page sends to read the same again, for the cache; `None`
    /// for a history file from disk.
    pub source: Option<SourceArgs>,
}

/// The page's path of history number `index`.
pub fn history_path(index: usize) -> String {
    format!("histories/{index}")
}

struct Served {
    page: String,
    port: u16,
    state: Mutex<Histories>,
}

/// The histories read so far and the one analysis that may run.
#[derive(Default)]
struct Histories {
    files: Vec<Bytes>,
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
    Reading { done: usize, total: usize },
    Done { history: usize, cached: bool },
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
            JobState::Done { history, cached } => json!({
                "state": "done", "history": history_path(*history), "cached": cached,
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
    fn new(page: String, port: u16, initial: Option<Loaded>) -> Result<Self> {
        let mut histories = Histories::default();
        if let Some(loaded) = initial {
            histories.files.push(loaded.bytes.into());
            if let Some(source) = &loaded.source {
                histories.cache.insert(cache_key(source)?, 0);
            }
        }
        Ok(Served {
            page,
            port,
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

/// Serves on 127.0.0.1 until Ctrl+C; port 0 picks a free one. `initial` is
/// the history the page shows first.
pub fn run(page: String, initial: Option<Loaded>, port: u16, open_browser: bool) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the server")?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
            .await
            .with_context(|| format!("listening on 127.0.0.1:{port}"))?;
        let port = listener.local_addr()?.port();
        let url = format!("http://127.0.0.1:{port}/");
        let app = Router::new()
            .fallback(handle)
            .with_state(Arc::new(Served::new(page, port, initial)?));
        // On stdout, so that scripts and tests can read the URL.
        println!("Serving at {url}");
        info!("Press Ctrl+C to stop.");
        if open_browser {
            if let Err(e) = open::that_detached(&url) {
                warn!("Could not open a browser ({e}); open {url} yourself.");
            }
        }
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .context("serving")
    })
}

async fn handle(State(served): State<Arc<Served>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let mut response = match axum::body::to_bytes(body, BODY_LIMIT).await {
        Ok(body) => respond(
            &served,
            &parts.method,
            parts.uri.path(),
            &parts.headers,
            &body,
        ),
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

fn respond(
    served: &Arc<Served>,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    if !host_allowed(headers, served.port) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Host not allowed: open the page via 127.0.0.1 or localhost.",
        );
    }
    if method != Method::GET && method != Method::HEAD {
        if !origin_allowed(headers, served.port) {
            return refuse(StatusCode::FORBIDDEN, "Origin not allowed.");
        }
        if method == Method::POST && path == "/analysis" {
            return start_analysis(served, headers, body);
        }
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.");
    }
    match path {
        "/" => file("text/html; charset=utf-8", served.page.clone()),
        "/analysis" => {
            let status = served.state().job.as_ref().map(Job::status);
            json_response(StatusCode::OK, &status.unwrap_or(json!({"state": "idle"})))
        }
        _ => {
            if let Some(name) = path.strip_prefix("/js/") {
                let module = report::MODULES
                    .iter()
                    .chain([&SERVE_MODULE])
                    .find(|(n, _)| *n == name);
                if let Some((_, source)) = module {
                    return file("text/javascript; charset=utf-8", *source);
                }
            }
            if let (Some(name), Some(pkg)) = (path.strip_prefix("/pkg/"), WASM_PKG) {
                if let Some((_, kind, bytes)) = pkg.iter().find(|(n, _, _)| *n == name) {
                    return file(kind, *bytes);
                }
            }
            let history = path
                .strip_prefix("/histories/")
                .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| served.state().files.get(n).cloned());
            if let Some(bytes) = history {
                return file("application/gzip", bytes);
            }
            refuse(StatusCode::NOT_FOUND, "Not found.")
        }
    }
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

fn start_analysis(served: &Arc<Served>, headers: &HeaderMap, body: &[u8]) -> Response {
    let json_body = headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|t| t.split(';').next() == Some("application/json"));
    if !json_body {
        return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Send JSON.");
    }
    let request = match parse_request(body) {
        Ok(request) => request,
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({"state": "failed", "error": format!("{e:#}")}),
            );
        }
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
            Ok((history, cached)) => JobState::Done { history, cached },
            Err(e) => {
                warn!("{}: {e:#}", request.source.source);
                JobState::Failed(format!("{e:#}"))
            }
        };
        served.set_job(id, state);
    });
    json_response(StatusCode::ACCEPTED, &status)
}

/// The cached history of the request, or a new one; and whether it was
/// cached.
fn analyze(served: &Served, id: u64, request: &AnalysisRequest) -> Result<(usize, bool)> {
    let key = cache_key(&request.source)?;
    if !request.again {
        if let Some(&index) = served.state().cache.get(&key) {
            return Ok((index, true));
        }
    }
    let raw = crate::read_all_refs(&request.source, &JobProgress { served, id })?;
    let bytes = crate::gzip_history(&raw)?;
    let mut state = served.state();
    state.files.push(bytes.into());
    let index = state.files.len() - 1;
    state.cache.insert(key, index);
    Ok((index, false))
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

/// Host is 127.0.0.1 or localhost, at this port or without one.
fn host_allowed(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let (name, host_port) = match host.rsplit_once(':') {
        Some((name, p)) => (name, Some(p)),
        None => (host, None),
    };
    HOSTS.iter().any(|h| name.eq_ignore_ascii_case(h))
        && host_port.is_none_or(|p| p.parse() == Ok(port))
}

/// Origin is this server's own.
fn origin_allowed(headers: &HeaderMap, port: u16) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    HOSTS
        .iter()
        .any(|h| origin.eq_ignore_ascii_case(&format!("http://{h}:{port}")))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    type Headers<'a> = &'a [(header::HeaderName, &'static str)];

    fn headers(pairs: Headers<'_>) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), HeaderValue::from_static(v)))
            .collect()
    }

    fn served() -> Arc<Served> {
        let initial = Loaded {
            bytes: vec![0x1f, 0x8b],
            source: None,
        };
        Arc::new(Served::new("page".into(), 4000, Some(initial)).expect("no source to key"))
    }

    fn request(served: &Arc<Served>, method: Method, path: &str, h: Headers<'_>) -> Response {
        respond(served, &method, path, &headers(h), b"")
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

    /// Posts `body` to /analysis as the page does.
    fn post(served: &Arc<Served>, body: &Value) -> (StatusCode, Value) {
        let response = respond(
            served,
            &Method::POST,
            "/analysis",
            &headers(&PAGE),
            body.to_string().as_bytes(),
        );
        (response.status(), body_json(response))
    }

    fn body_json(response: Response) -> Value {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let bytes = runtime
            .block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
            .expect("a body");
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
        for host in ["127.0.0.1:4000", "localhost:4000", "LOCALHOST", "127.0.0.1"] {
            assert_eq!(
                status(Method::GET, "/", &[(header::HOST, host)]),
                StatusCode::OK,
                "{host}"
            );
        }
        for host in [
            "evil.example:4000",
            "127.0.0.1:4001",
            "localhost.evil.example:4000",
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
            "http://127.0.0.1:4001",
            "null",
            "https://127.0.0.1:4000",
        ] {
            assert_eq!(
                status(Method::POST, "/analysis", &[HOST, (header::ORIGIN, origin)]),
                StatusCode::FORBIDDEN,
                "{origin}"
            );
        }
        for origin in ["http://127.0.0.1:4000", "http://localhost:4000"] {
            assert_eq!(
                status(Method::POST, "/", &[HOST, (header::ORIGIN, origin)]),
                StatusCode::METHOD_NOT_ALLOWED
            );
        }
    }

    #[test]
    fn serves_page_histories_and_modules() {
        let host = [(header::HOST, "localhost:4000")];
        for path in [
            "/",
            "/analysis",
            "/histories/0",
            "/js/report.js",
            "/js/serve.js",
        ] {
            assert_eq!(status(Method::GET, path, &host), StatusCode::OK, "{path}");
        }
        for path in [
            "/js/",
            "/js/../serve.rs",
            "/history",
            "/histories/1",
            "/histories/+0",
            "/histories/0/",
            "/report.html",
        ] {
            assert_eq!(
                status(Method::GET, path, &host),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
        let pkg = if HAS_WASM {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        };
        assert_eq!(
            status(Method::GET, "/pkg/busfactor_rs_wasm_bg.wasm", &host),
            pkg
        );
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
        let repo = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let (status, answer) = post(&served, &json!({"source": repo}));
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(answer["state"], "running");
        let done = wait(&served);
        assert_eq!(done["state"], "done", "{done}");
        assert_eq!(done["cached"], false);
        let path = done["history"].as_str().expect("a path").to_owned();
        assert_eq!(path, "histories/1");
        let response = request(&served, Method::GET, &format!("/{path}"), &[HOST]);
        assert_eq!(response.status(), StatusCode::OK);

        // The refs did not change, so the same history comes back.
        post(&served, &json!({"source": repo, "ref": null}));
        let again = wait(&served);
        assert_eq!(
            (&again["history"], &again["cached"]),
            (&json!(path), &json!(true))
        );
        // Unless the page asks to read it again.
        post(&served, &json!({"source": repo, "again": true}));
        let fresh = wait(&served);
        assert_eq!(
            (&fresh["history"], &fresh["cached"]),
            (&json!("histories/2"), &json!(false))
        );

        post(&served, &json!({"source": repo, "ref": "no-such-branch"}));
        let failed = wait(&served);
        assert_eq!(failed["state"], "failed");
        let error = failed["error"].as_str().expect("an error");
        assert!(error.contains("no-such-branch"), "{error}");
    }
}
