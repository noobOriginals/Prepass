//! Prepass judge worker — library root.
//!
//! Exposes the engine so both the `prepass-worker` binary and the
//! integration tests can drive it. Untrusted code NEVER runs on the host —
//! only inside the Docker sandbox.

pub mod check;
pub mod compile;
pub mod config;
pub mod db;
pub mod docker;
pub mod languages;
pub mod models;
pub mod queue;
pub mod runner;
pub mod runtime;
pub mod scoring;
pub mod seccomp;
pub mod staging;
