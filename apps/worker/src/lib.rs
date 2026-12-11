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
/// Phase 23: the test-generator pipeline (generator per seed in the sandbox
/// + expected outputs via the reference solutions + the stress re-judge).
pub mod generation;
pub mod languages;
pub mod models;
pub mod queue;
pub mod runner;
pub mod runtime;
pub(crate) mod safepath;
pub mod scoring;
pub mod seccomp;
pub mod staging;
