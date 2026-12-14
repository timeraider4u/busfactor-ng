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
