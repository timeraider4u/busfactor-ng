//! `serve` (v2): a web server on 127.0.0.1 whose page recomputes the bus
//! factor in WebAssembly from a history file.
//!
//! There is no token: the URL is plain. Two checks keep other web pages out.
//! A request whose Host is not 127.0.0.1 or localhost at this port is refused,
//! which stops DNS rebinding. A request that could change something (any
//! method but GET and HEAD) must also carry the page's own Origin, which stops
//! other sites from posting to it. Other users of the same machine can still
//! reach the port.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tracing::{info, warn};

use crate::report;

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

/// What the server hands out.
pub struct Site {
    /// The rendered page.
    pub page: String,
    /// The history file, gzip-compressed.
    pub history: Vec<u8>,
}

struct Served {
    site: Site,
    port: u16,
}

/// Serves `site` on 127.0.0.1 until Ctrl+C; port 0 picks a free one.
pub fn run(site: Site, port: u16, open_browser: bool) -> Result<()> {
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
            .with_state(Arc::new(Served { site, port }));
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
    let mut response = respond(
        &served,
        request.method(),
        request.uri().path(),
        request.headers(),
    );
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

fn respond(served: &Served, method: &Method, path: &str, headers: &HeaderMap) -> Response {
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
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.");
    }
    let site = &served.site;
    match path {
        "/" => file("text/html; charset=utf-8", site.page.clone()),
        "/history" => file("application/gzip", site.history.clone()),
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
            refuse(StatusCode::NOT_FOUND, "Not found.")
        }
    }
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
    use super::*;

    fn headers(pairs: &[(header::HeaderName, &'static str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), HeaderValue::from_static(v)))
            .collect()
    }

    fn served() -> Served {
        Served {
            site: Site {
                page: "page".into(),
                history: vec![0x1f, 0x8b],
            },
            port: 4000,
        }
    }

    fn status(method: Method, path: &str, h: &[(header::HeaderName, &'static str)]) -> StatusCode {
        respond(&served(), &method, path, &headers(h)).status()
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
        let host = (header::HOST, "127.0.0.1:4000");
        assert_eq!(
            status(Method::POST, "/", std::slice::from_ref(&host)),
            StatusCode::FORBIDDEN
        );
        for origin in [
            "http://evil.example",
            "http://127.0.0.1:4001",
            "null",
            "https://127.0.0.1:4000",
        ] {
            assert_eq!(
                status(Method::POST, "/", &[host.clone(), (header::ORIGIN, origin)]),
                StatusCode::FORBIDDEN,
                "{origin}"
            );
        }
        // Nothing can be changed yet (M8 adds that).
        for origin in ["http://127.0.0.1:4000", "http://localhost:4000"] {
            assert_eq!(
                status(Method::POST, "/", &[host.clone(), (header::ORIGIN, origin)]),
                StatusCode::METHOD_NOT_ALLOWED
            );
        }
    }

    #[test]
    fn serves_page_history_and_modules() {
        let host = [(header::HOST, "localhost:4000")];
        for path in ["/", "/history", "/js/report.js", "/js/serve.js"] {
            assert_eq!(status(Method::GET, path, &host), StatusCode::OK, "{path}");
        }
        for path in ["/js/", "/js/../serve.rs", "/history/", "/report.html"] {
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
}
