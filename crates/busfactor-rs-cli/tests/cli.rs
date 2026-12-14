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
