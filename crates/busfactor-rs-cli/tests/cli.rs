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
