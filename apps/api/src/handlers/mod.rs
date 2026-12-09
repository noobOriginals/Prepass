//! HTTP handlers, grouped by resource.

pub mod admin;
pub mod auth;
pub mod curation;
pub mod health;
pub mod revisions;
pub mod statements;
pub mod submissions;
pub mod users;
/// Phase 20: statement validation (on-demand runs + status polling) and the
/// quality-lint endpoint. Distinct from the crate-root `validation` module
/// (authoring-time request validation).
pub mod validation;
