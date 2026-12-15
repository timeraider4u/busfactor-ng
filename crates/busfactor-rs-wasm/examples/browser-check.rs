//! Checks that the core in a browser gives the same numbers as natively
//! (M6): serves the wasm package from `scripts/build-wasm.sh`, a test page
//! and history files on 127.0.0.1, opens the page in headless Firefox and
//! compares every output file the page computes with the native result,
//! byte for byte.
//!
//! ```text
//! cargo run -p busfactor-rs-wasm --example browser-check -- PKG_DIR HISTORY.json.gz...
//! ```
//!
//! `BUSFACTOR_FIREFOX` names the browser binary [default: firefox].

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use busfactor_rs_core::compat::Mode;
use busfactor_rs_core::history::RawHistory;
use busfactor_rs_core::metric::{Params, Strategy, Thresholds};

const TIMEOUT: Duration = Duration::from_secs(300);
/// X and Y pairs computed per mode and metric.
const THRESHOLDS: [(Option<f64>, f64); 2] = [(None, 0.5), (Some(0.3), 0.7)];

const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>busfactor-rs browser check</title>
<script type="module">
import init, { Analysis } from "./pkg/busfactor_rs_wasm.js";
const post = (path, body) => fetch(path, { method: "POST", body: JSON.stringify(body) });
try {
  await init();
  const { histories, cases } = await (await fetch("cases.json")).json();
  for (let h = 0; h < histories; h++) {
    const response = await fetch(`history/${h}`);
    const text = await new Response(
      response.body.pipeThrough(new DecompressionStream("gzip"))).text();
    let started = performance.now();
    const analysis = new Analysis(text);
    const load_ms = performance.now() - started;
    started = performance.now();
    const results = cases.map(([mode, metric, x, y]) =>
      JSON.parse(analysis.compute(mode, metric, x ?? undefined, y)));
    const compute_ms = performance.now() - started;
    analysis.free();
    await post(`result/${h}`, { results, load_ms, compute_ms });
  }
  await post("done", {});
} catch (e) {
  await post("error", { error: String(e && e.stack || e) });
}
</script>
"#;

type Case = (Mode, Strategy, Option<f64>, f64);

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for mode in Mode::ALL {
        for strategy in Strategy::ALL {
            for (x, y) in THRESHOLDS {
                cases.push((mode, strategy, x, y));
            }
        }
    }
    cases
}

/// What the page posts back.
enum Message {
    Result(usize, serde_json::Value),
    Done,
    Error(String),
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("browser-check: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<bool, String> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let pkg = args
        .next()
        .ok_or("usage: browser-check PKG_DIR HISTORY...")?;
    let histories: Vec<PathBuf> = args.collect();
    if histories.is_empty() {
        return Err("no history files given".into());
    }
    let gz: Vec<Vec<u8>> = histories
        .iter()
        .map(|p| std::fs::read(p).map_err(|e| format!("reading {}: {e}", p.display())))
        .collect::<Result<_, _>>()?;
    let cases = cases();

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let url = format!(
        "http://{}/check.html",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    let (send, messages) = mpsc::channel();
    let cases_json = serde_json::json!({
        "histories": gz.len(),
        "cases": cases.iter().map(|&(m, s, x, y)| serde_json::json!([m.name(), s.name(), x, y]))
            .collect::<Vec<_>>(),
    })
    .to_string();
    {
        let gz = gz.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Err(e) = serve(stream, &pkg, &gz, &cases_json, &send) {
                    eprintln!("browser-check: serving: {e}");
                }
            }
        });
    }

    let profile = tempdir()?;
    let firefox = std::env::var_os("BUSFACTOR_FIREFOX").unwrap_or_else(|| "firefox".into());
    let mut browser = Browser(
        Command::new(&firefox)
            .args(["--headless", "--no-remote", "--profile"])
            .arg(&profile)
            .arg(&url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("starting {}: {e}", firefox.to_string_lossy()))?,
        profile,
    );

    let started = Instant::now();
    let mut ok = true;
    let mut checked = vec![false; gz.len()];
    loop {
        let left = TIMEOUT.saturating_sub(started.elapsed());
        match messages.recv_timeout(left) {
            Ok(Message::Result(h, body)) => {
                let path = &histories[h];
                let native =
                    native(&gz[h], &cases).map_err(|e| format!("{}: {e}", path.display()))?;
                ok &= compare(path, &cases, &native, &body);
                checked[h] = true;
            }
            Ok(Message::Done) => break,
            Ok(Message::Error(e)) => return Err(format!("the page failed: {e}")),
            Err(_) => return Err(format!("no answer from the page within {TIMEOUT:?}")),
        }
    }
    browser.0.kill().ok();
    Ok(ok && checked.iter().all(|&c| c))
}

/// Native results per case, timed.
fn native(gz: &[u8], cases: &[Case]) -> Result<Vec<String>, String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let raw = RawHistory::from_file_json(&text).map_err(|e| e.to_string())?;
    let load = started.elapsed();
    let started = Instant::now();
    let resolved = Mode::ALL.map(|m| m.resolve(&raw));
    let outputs = cases
        .iter()
        .map(|&(mode, strategy, x, y)| {
            let (history, stop) = &resolved[Mode::ALL.iter().position(|&m| m == mode).unwrap()];
            let params = Params {
                strategy,
                thresholds: Thresholds {
                    primary: x,
                    secondary: y,
                },
                compat: mode.compat(),
            };
            busfactor_rs_wasm::outputs(history, &params, stop.as_ref())
        })
        .collect();
    println!(
        "  native:  load {:.0} ms, {} computations {:.0} ms",
        load.as_secs_f64() * 1e3,
        cases.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    Ok(outputs)
}

/// Compares the page's results with the native ones; prints the outcome.
fn compare(path: &Path, cases: &[Case], native: &[String], body: &serde_json::Value) -> bool {
    let results = body["results"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    println!(
        "  browser: load {:.0} ms, {} computations {:.0} ms",
        body["load_ms"].as_f64().unwrap_or(f64::NAN),
        results.len(),
        body["compute_ms"].as_f64().unwrap_or(f64::NAN)
    );
    let mut ok = results.len() == cases.len();
    for ((&(mode, strategy, x, y), native), browser) in cases.iter().zip(native).zip(results) {
        let native: serde_json::Value = serde_json::from_str(native).expect("own JSON");
        if &native == browser {
            continue;
        }
        ok = false;
        let differs = native["files"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, text)| browser["files"][name.as_str()] != **text)
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>();
        println!(
            "  DIFFERS: {} {} x={x:?} y={y}: {}",
            mode.name(),
            strategy.name(),
            if differs.is_empty() {
                "stop".to_owned()
            } else {
                differs.join(", ")
            }
        );
    }
    println!(
        "{} {}: {} cases",
        if ok { "same" } else { "DIFFERENT" },
        path.display(),
        cases.len()
    );
    ok
}

/// Answers one request: the page, the package, the history files, and the
/// page's results.
fn serve(
    stream: TcpStream,
    pkg: &Path,
    gz: &[Vec<u8>],
    cases_json: &str,
    send: &mpsc::Sender<Message>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(&stream);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        if header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let mut parts = request.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = path.trim_start_matches('/');

    let found = |kind: &'static str, data: Vec<u8>| Some((kind, data));
    let answer = match (method, path) {
        ("GET", "check.html") => found("text/html", PAGE.into()),
        ("GET", "cases.json") => found("application/json", cases_json.into()),
        ("GET", p) if p.starts_with("pkg/") && !p.contains("..") => {
            let kind = match Path::new(p).extension().and_then(|e| e.to_str()) {
                Some("js") => "text/javascript",
                Some("wasm") => "application/wasm",
                _ => "application/octet-stream",
            };
            std::fs::read(pkg.join(&p[4..])).ok().map(|d| (kind, d))
        }
        ("GET", p) => p
            .strip_prefix("history/")
            .and_then(|h| gz.get(h.parse::<usize>().ok()?))
            .map(|d| ("application/gzip", d.clone())),
        ("POST", p) => {
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let message = match p {
                "done" => Some(Message::Done),
                "error" => Some(Message::Error(json["error"].to_string())),
                _ => p
                    .strip_prefix("result/")
                    .and_then(|h| h.parse().ok())
                    .map(|h| Message::Result(h, json)),
            };
            message
                .and_then(|m| send.send(m).ok())
                .map(|()| ("text/plain", Vec::new()))
        }
        _ => None,
    };
    let (status, kind, data) = match answer {
        Some((kind, data)) => ("200 OK", kind, data),
        None => ("404 Not Found", "text/plain", Vec::new()),
    };
    let mut stream = &stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        data.len()
    )?;
    stream.write_all(&data)
}

/// A browser that is killed, and whose profile is removed, on drop.
struct Browser(Child, PathBuf);

impl Drop for Browser {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
        std::fs::remove_dir_all(&self.1).ok();
    }
}

fn tempdir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("busfactor-rs-firefox-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    Ok(dir)
}
