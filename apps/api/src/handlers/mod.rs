//! HTTP handlers, grouped by resource.

pub mod admin;
pub mod auth;
pub mod curation;
/// Phase 23: test-generator + stress-test endpoints (generate → review →
/// save flow + the per-case stress report).
pub mod generation;
pub mod health;
/// Phase 25: the PUBLIC user profile (no auth — public surface only).
pub mod profile;
pub mod revisions;
pub mod statements;
pub mod submissions;
pub mod users;
/// Phase 20: statement validation (on-demand runs + status polling) and the
/// quality-lint endpoint. Distinct from the crate-root `validation` module
/// (authoring-time request validation).
pub mod validation;
