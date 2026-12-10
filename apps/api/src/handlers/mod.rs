//! HTTP handlers, grouped by resource.

pub mod admin;
pub mod auth;
/// Phase 26: collections — user-owned ordered statement lists (CRUD +
/// items + the official-collection role gate).
pub mod collections;
/// Phase 31: contests — the scheduled-window model + management
/// (create/schedule/problems/publish/finish/cancel) + the statement-scoped
/// live-contest surface that powers the submit-during-window flow.
pub mod contests;
pub mod curation;
/// Phase 27: discussions — the per-statement comment thread (two-level
/// threading, soft-delete, reports) + the moderator/admin report queue.
pub mod discussions;
/// Phase 26: favourites — the (user, statement) heart + the
/// `?favourited=true` browse filter's data surface.
pub mod favourites;
/// Phase 23: test-generator + stress-test endpoints (generate → review →
/// save flow + the per-case stress report).
pub mod generation;
pub mod health;
/// Phase 29: leaderboards — the per-statement board (top N by best,
/// earliest-achieved tie-break) + the global board (the documented sum of
/// per-statement bests). Public by default; opt-out honored (self/admin
/// exceptions — see the module docs).
pub mod leaderboard;
/// Phase 30: timed practice sessions — the session lifecycle (start/current/
/// detail/end/abandon/history) + the stored summary (the documented
/// aggregation over judge_runs on session-tagged submissions).
pub mod practice;
/// Phase 25: the PUBLIC user profile (no auth — public surface only).
pub mod profile;
pub mod revisions;
pub mod statements;
pub mod submissions;
/// Phase 28: tags — the tag vocabulary endpoints + the membership
/// helpers (normalize/resolve/replace) shared by the authoring +
/// curation-approve paths.
pub mod tags;
pub mod users;
/// Phase 20: statement validation (on-demand runs + status polling) and the
/// quality-lint endpoint. Distinct from the crate-root `validation` module
/// (authoring-time request validation).
pub mod validation;
