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
