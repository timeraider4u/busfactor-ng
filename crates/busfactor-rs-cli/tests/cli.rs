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
