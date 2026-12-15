use assert_cmd::Command;

#[test]
fn prints_version() {
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(concat!("busfactor-rs ", env!("CARGO_PKG_VERSION"), "\n"));
}

#[test]
fn rejects_shares_outside_0_to_1() {
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .args([
            "compute",
            "--legacy-json",
            "x.json",
            "-o",
            "out",
            "-y",
            "1.5",
        ])
        .assert()
        .failure()
        .stderr(predicates::str::contains("must be between 0 and 1"));
}

/// A directory with a `.env` that supplies all of `compute`'s arguments,
/// with an invalid Y.
fn env_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/busfactor/repo_data.json");
    std::fs::write(
        dir.join(".env"),
        format!(
            "BUSFACTOR_LEGACY_JSON={}\nBUSFACTOR_OUTPUT=out\nBUSFACTOR_Y=2\n",
            fixture.display()
        ),
    )
    .unwrap();
    dir
}

fn compute_in(dir: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("busfactor-rs").unwrap();
    cmd.current_dir(dir)
        .env_remove("BUSFACTOR_Y")
        .env_remove("BUSFACTOR_ENV_FILE")
        .args(["--quiet", "compute"]);
    cmd
}

#[test]
fn settings_come_from_command_line_then_environment_then_dotenv() {
    let dir = env_dir("dotenv-precedence");
    // .env alone: its invalid Y is used.
    compute_in(&dir)
        .assert()
        .failure()
        .stderr(predicates::str::contains("must be between 0 and 1"));
    // The environment beats .env.
    compute_in(&dir)
        .env("BUSFACTOR_Y", "0.5")
        .assert()
        .success();
    assert!(dir.join("out/files.json").is_file());
    // The command line beats the environment.
    compute_in(&dir)
        .env("BUSFACTOR_Y", "3")
        .args(["-y", "0.5"])
        .assert()
        .success();
}

#[test]
fn env_file_option_reads_another_file() {
    let dir = env_dir("dotenv-other-file");
    std::fs::rename(dir.join(".env"), dir.join("settings.env")).unwrap();
    // Without .env the required arguments are missing.
    compute_in(&dir).assert().failure();
    compute_in(&dir)
        .args(["--env-file", "settings.env", "-y", "0.5"])
        .assert()
        .success();
}

/// The data a report embeds: the JSON output files by name, and the
/// settings.
fn report_data(html: &str) -> serde_json::Value {
    let start = r#"<script type="application/json" id="busfactor-data">"#;
    let from = html.find(start).expect("data element") + start.len();
    let len = html[from..].find("</script>").expect("end of data");
    serde_json::from_str(&html[from..from + len]).unwrap()
}

fn fixture_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/busfactor")
}

#[test]
fn report_holds_exactly_the_json_output() {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("report-compute");
    let _ = std::fs::remove_dir_all(&out);
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .env_remove("BUSFACTOR_ENV_FILE")
        .args(["--quiet", "compute", "--legacy-json"])
        .arg(fixture_dir().join("repo_data.json"))
        .arg("-o")
        .arg(&out)
        .args(["-x", "0.25"])
        .assert()
        .success();
    let html = std::fs::read_to_string(out.join("report.html")).unwrap();
    assert!(html.contains("<title>Bus factor of target_repo</title>"));
    let data = report_data(&html);
    let outputs = data["outputs"].as_object().unwrap();
    assert_eq!(outputs.len(), busfactor_rs_core::legacy::OUTPUT_FILES.len());
    for (name, embedded) in outputs {
        let text = std::fs::read_to_string(out.join(name)).unwrap();
        let written: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(embedded, &written, "{name}");
    }
    assert_eq!(
        data["settings"],
        serde_json::json!({"mode": "legacy", "metric": "last_change", "x": 0.25, "y": 0.5})
    );
}

/// The users in a `user_relevance.json`.
fn user_names(dir: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("user_relevance.json")).unwrap();
    let users: serde_json::Value = serde_json::from_str(&text).unwrap();
    users["user_relevance"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn fixed_mode_corrects_the_legacy_quirks() {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("mode");
    let _ = std::fs::remove_dir_all(&out);
    let compute = |mode: &str| {
        Command::cargo_bin("busfactor-rs")
            .unwrap()
            .env_remove("BUSFACTOR_ENV_FILE")
            .env("BUSFACTOR_MODE", mode)
            .args(["--quiet", "compute", "--legacy-json"])
            .arg(fixture_dir().join("repo_data.json"))
            .arg("-o")
            .arg(out.join(mode))
            .assert()
            .success();
    };
    compute("legacy");
    compute("fixed");
    // Legacy lists the committer "GitHub"; fixed mode only authors.
    let legacy = user_names(&out.join("legacy"));
    let fixed = user_names(&out.join("fixed"));
    assert!(legacy.contains(&"GitHub".to_owned()));
    assert!(!fixed.contains(&"GitHub".to_owned()));
    let html = std::fs::read_to_string(out.join("fixed/report.html")).unwrap();
    assert_eq!(report_data(&html)["settings"]["mode"], "fixed");
}

#[test]
fn report_command_reads_old_output_without_references() {
    let html = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("report-old.html");
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .env_remove("BUSFACTOR_ENV_FILE")
        .args(["--quiet", "report"])
        .arg(fixture_dir())
        .arg("-o")
        .arg(&html)
        .assert()
        .success();
    let data = report_data(&std::fs::read_to_string(&html).unwrap());
    let outputs = data["outputs"].as_object().unwrap();
    assert!(!outputs.contains_key(".references.json"));
    let files: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture_dir().join("files.json")).unwrap())
            .unwrap();
    assert_eq!(outputs["files.json"], files);
    assert!(data["settings"].is_null());
}

/// Runs git in `dir` as `who` on day `day` of January 2020.
fn git(dir: &std::path::Path, args: &[&str], who: &str, day: u32) {
    let date = format!("2020-01-{day:02}T12:00:00Z");
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", who)
        .env("GIT_AUTHOR_EMAIL", format!("{who}@example.org"))
        .env("GIT_COMMITTER_NAME", who)
        .env("GIT_COMMITTER_EMAIL", format!("{who}@example.org"))
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

#[test]
fn compute_from_a_history_file_equals_analyze_in_both_modes() {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("history-file");
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
    git(&repo, &["init", "-q", "-b", "main"], "ann", 1);
    write("a.py", "1\n");
    write("README", "r\n");
    git(&repo, &["add", "."], "ann", 1);
    git(&repo, &["commit", "-q", "-m", "c1"], "ann", 1);
    git(&repo, &["checkout", "-q", "-b", "feature"], "bob", 2);
    write("a.py", "1\n2\n");
    git(&repo, &["commit", "-q", "-am", "c2"], "bob", 2);
    git(&repo, &["checkout", "-q", "main"], "cy", 3);
    write("README", "r\ns\n");
    git(&repo, &["commit", "-q", "-am", "c3"], "cy", 3);
    git(&repo, &["tag", "v1"], "cy", 3);

    let run = |args: &[&str], extra: &[&std::path::Path]| {
        Command::cargo_bin("busfactor-rs")
            .unwrap()
            .current_dir(&root)
            .env_remove("BUSFACTOR_ENV_FILE")
            .arg("--quiet")
            .args(args)
            .args(extra)
            .assert()
            .success();
    };
    let history = root.join("history.json.gz");
    run(&["export", "--history"], &[&history, &repo]);
    // gzip
    assert_eq!(std::fs::read(&history).unwrap()[..2], [0x1f, 0x8b]);
    for mode in ["legacy", "fixed"] {
        let analyzed = root.join(format!("analyze-{mode}"));
        let computed = root.join(format!("compute-{mode}"));
        run(&["--mode", mode, "analyze", "-o"], &[&analyzed, &repo]);
        run(
            &["--mode", mode, "compute", "--history"],
            &[&history, "-o".as_ref(), &computed],
        );
        for name in busfactor_rs_core::legacy::OUTPUT_FILES {
            assert_eq!(
                std::fs::read_to_string(analyzed.join(name)).unwrap(),
                std::fs::read_to_string(computed.join(name)).unwrap(),
                "{mode} {name}"
            );
        }
    }
    // Legacy counts bob's feature-branch change, fixed mode does not.
    assert!(user_names(&root.join("compute-legacy")).contains(&"bob".to_owned()));
    assert!(!user_names(&root.join("compute-fixed")).contains(&"bob".to_owned()));
}

/// Sends one HTTP/1.1 request and returns the status line, headers and body.
fn http(port: u16, request: &str) -> (String, Vec<u8>) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(response[..split].to_vec()).unwrap();
    (head, response[split + 4..].to_vec())
}

#[test]
fn serve_answers_only_to_its_own_host_and_origin() {
    use std::io::BufRead;
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("serve");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let history = root.join("history.json.gz");
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .env_remove("BUSFACTOR_ENV_FILE")
        .args(["--quiet", "export", "--history"])
        .args([&history, &workspace])
        .assert()
        .success();

    /// Stops the server also when an assertion fails.
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut server = Server(
        std::process::Command::new(assert_cmd::cargo::cargo_bin("busfactor-rs"))
            .env_remove("BUSFACTOR_ENV_FILE")
            .args(["--quiet", "serve", "--no-open", "--port", "0", "--history"])
            .arg(&history)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    std::io::BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port: u16 = line
        .trim_end()
        .strip_prefix("Serving at http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix('/'))
        .unwrap_or_else(|| panic!("unexpected first line: {line}"))
        .parse()
        .unwrap();

    let get = |path: &str, host: &str| {
        http(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
        )
    };
    let own = format!("localhost:{port}");
    let (head, body) = get("/", &own);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(
        head.contains("content-security-policy: default-src 'none'"),
        "{head}"
    );
    assert!(String::from_utf8(body).unwrap().contains("js/serve.js"));
    // DNS rebinding: another name that resolves to 127.0.0.1.
    let (head, _) = get("/", &format!("rebind.example:{port}"));
    assert!(head.starts_with("HTTP/1.1 403"), "{head}");

    let post = |path: &str, origin: &str, body: &str| {
        http(
            port,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: {own}\r\nOrigin: {origin}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    // The page asks the server to compute, and gets what compute writes.
    let request =
        r#"{"history": 0, "mode": "legacy", "metric": "last_change", "x": null, "y": 0.5}"#;
    let (head, body) = post("/compute", &format!("http://{own}"), request);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let output = root.join("computed");
    Command::cargo_bin("busfactor-rs")
        .unwrap()
        .env_remove("BUSFACTOR_ENV_FILE")
        .args(["--quiet", "compute", "--history"])
        .args([&history, std::path::Path::new("-o"), &output])
        .assert()
        .success();
    for name in ["files.json", "user_relevance.json"] {
        assert_eq!(
            answer["files"][name].as_str().unwrap(),
            std::fs::read_to_string(output.join(name)).unwrap(),
            "{name}"
        );
    }
    // Another site posting to the server.
    for path in ["/analysis", "/compute"] {
        let (head, _) = post(path, "http://evil.example", request);
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
    }
    // podman stop and docker stop send SIGTERM: the server stops cleanly.
    #[cfg(unix)]
    {
        let pid = server.0.id().to_string();
        let kill = std::process::Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap();
        assert!(kill.success());
        let exit = server.0.wait().unwrap();
        assert!(exit.success(), "SIGTERM: {exit}");
    }
}
