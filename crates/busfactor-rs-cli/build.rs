//! Embeds the WebAssembly package of `scripts/build-wasm.sh` for `serve`.
//!
//! The package is looked up in `BUSFACTOR_WASM_PKG`, else in
//! `$CARGO_TARGET_DIR/wasm/pkg` (default: the workspace's `target/`). When it
//! is missing the binary still builds, and `serve` says how to add it.

use std::path::PathBuf;

const FILES: [&str; 2] = ["busfactor_rs_wasm.js", "busfactor_rs_wasm_bg.wasm"];

fn main() {
    println!("cargo::rustc-check-cfg=cfg(wasm_ui)");
    println!("cargo::rerun-if-env-changed=BUSFACTOR_WASM_PKG");
    println!("cargo::rerun-if-env-changed=CARGO_TARGET_DIR");
    let pkg = match std::env::var_os("BUSFACTOR_WASM_PKG") {
        Some(dir) => PathBuf::from(dir),
        None => {
            let target = std::env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
            target.join("wasm/pkg")
        }
    };
    // A missing path makes cargo rerun this script on every build, so the
    // package is picked up as soon as it is built.
    for file in FILES {
        println!("cargo::rerun-if-changed={}", pkg.join(file).display());
    }
    if FILES.iter().all(|f| pkg.join(f).is_file()) {
        let pkg = pkg.canonicalize().expect("the package directory exists");
        println!("cargo::rustc-cfg=wasm_ui");
        println!("cargo::rustc-env=BUSFACTOR_WASM_PKG={}", pkg.display());
    }
}
