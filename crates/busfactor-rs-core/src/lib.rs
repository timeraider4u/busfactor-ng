//! Bus factor metric core.
//!
//! Pure Rust without I/O, so it builds natively and for WebAssembly.
//! Layout follows decision D17 of `docs/migration-plan.md`.

pub mod analysis;
pub mod compat;
pub mod history;
pub mod legacy;
pub mod metric;
