# DECISIONS.md — decision log

Design decisions that implementation must respect. ADR-lite: **Context →
Decision → Consequences**. Rules (AGENTS.md §3/§6): decisions are made at PLAN
time — never improvised mid-implementation; implementation reads decisions, it
does not make them. Superseded entries are marked, never deleted.

| ID | Title | Status |
|---|---|---|
| D-001 | Reference-solution endpoint is public by design | accepted |
| D-002 | Access token in localStorage — accepted XSS trade-off | accepted |
| D-003 | Browse search `q`: truncate at 200 chars, never 400 | accepted |
| D-004 | Browse state lives in the URL; SvelteKit shallow routing rejected | accepted |
| D-005 | Three-layer doc architecture (AGENTS.md / skills / docs) | accepted |
| D-006 | Two work tracks: roadmap phases + fix queue | accepted |
| D-007 | Implementer/reviewer delegation loop, max 3 rounds, reviewer never edits | accepted |
| D-008 | Plan-review gate: no phase starts without user approval | accepted |
| D-009 | Skills live in `.agents/skills/`; AGENTS.md is self-sufficient without them | accepted |
| D-010 | Review ritual: ID'd findings flow to the queue; won't-fix = a decision | accepted |
| D-011 | Worker Docker-socket exposure: scoped socket proxy | accepted |
| D-012 | Current-password throttling: failure-only, per-user, bounded window | accepted |
| D-013 | Autonomous wave orchestration ("Go") | accepted |

---

## D-001 — Reference-solution endpoint is public by design

**Date**: phase 5 design (pre-0.1.0); seeded into this log 2026-12-11 · **Status**: accepted

**Context**: The reference solution is viewable via an explicit spoiler prompt
(UX gate). The API endpoint itself (`GET /api/statements/{slug}/reference-solution`)
requires no auth and has no rate limit. The 2026-12 code review flagged this
(L19) as UI-only gating.

**Decision**: Keep the endpoint public for published statements. The existence
+ published-only rule are pinned by the authz matrix (`phase34_authz`). If
gating is ever wanted, it requires auth + rate limiting — a `confirm()` dialog
is not an access boundary.

**Consequences**: Anyone can script-fetch reference solutions of published
statements — accepted (they are author-published spoilers). Recorded
operator-side in `docs/SECURITY.md` residual risk 9 so it is not re-litigated
as a bug.

## D-002 — Access token in localStorage (accepted XSS trade-off)

**Date**: recorded 2026-12-10 (`cbb1933`); seeded 2026-12-11 · **Status**: accepted

**Context**: Review finding L20: a future XSS would yield the JWT until expiry
or revocation.

**Decision**: Keep the token in localStorage. Mitigations pinned: header-only
transport — never in URLs, no cookies. Moving to httpOnly cookies is a product
decision (CSRF surface + SPA refactor), not a drive-by fix.

**Consequences**: Recorded in `docs/SECURITY.md` residual risk 10. Any XSS
remains the critical path — sanitizer tests (`make web-test`) guard it.

## D-003 — Browse search `q`: truncate at 200 chars, never 400

**Date**: phase 22, 2026-12-09 · **Status**: accepted

**Context**: A shared browse URL with a huge `q` must not break the page.

**Decision**: `q` is capped at 200 chars, TRUNCATED (not rejected) — a shared
URL must never 400, and the cap bounds the ILIKE cost.

**Consequences**: Over-long searches silently narrow; accepted trade-off.

## D-004 — Browse state lives in the URL; shallow routing rejected

**Date**: phase 22, 2026-12-09 · **Status**: accepted

**Context**: Filters/tabs/pagination must be shareable and back/forward-stable.

**Decision**: The URL is the single source of truth (`?tab=&q=&language=&sort=
&page=`). SvelteKit's `shallow: true` was evaluated and rejected — it does not
update `page.url` (caught by the first e2e run). Search REPLACES the history
entry; other filters PUSH.

**Consequences**: Parse/build logic in `#lib/browse-state.ts`; invalid values
coerce to canonical form via a replace navigation.

## D-005 — Three-layer doc architecture

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: AGENTS.md had grown to 309 lines (mostly finished-phase history)
and PROGRESS.md to 4,476 lines — too big to read at session start; facts were
duplicated across AGENTS/PLAN/README.

**Decision**: Three layers, one fact one home: **always-on** (AGENTS.md —
loop, invariants, gates, pointers), **on-demand** (`.agents/skills/` —
task-specific procedure, loaded by description routing), **reference**
(`docs/` — PLAN, DECISIONS, history, reviews). History never lives in
always-on files.

**Consequences**: AGENTS.md stays slim regardless of roadmap growth; plans and
archives live in their own files; every doc must be referenced from AGENTS.md
or a skill (no orphan docs).

## D-006 — Two work tracks: roadmap phases + fix queue

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: The numbered-phase ceremony (34 phases) worked for features but
is too heavy for small fixes (e.g. a pagination overflow); the post-review
backlog is mostly small, ID'd items.

**Decision**: **Track A** — roadmap phases in approved plan files
(`docs/plans/`), full ceremony, one phase per session. **Track B** —
fix-queue items in PROGRESS.md with stable IDs, themed batch commits
(`fix: <theme> — <ids>`). Sizing rule: ≤3 related single-area items → queue;
otherwise → plan file. Both tracks run the same AGENTS.md §3 loop.

**Consequences**: The old "phases in AGENTS.md §4" record is archived in
`docs/history/roadmap.md`; new waves are plan files.

## D-007 — Implementer/reviewer delegation loop (max 3 rounds)

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: Single-pass implementation left quality gaps that an independent
pass catches (the 2026-12 review found a CRITICAL the phase-34 sign-off
missed).

**Decision**: Each unit is hardened by delegation: an **implementer** agent
(changes, design reasoning, tests) returns; a fresh-context **reviewer** agent
reviews the diff against acceptance criteria, hunts bugs, may add tests — and
**never edits code** (fixes are the implementer's job). Good → continue;
changes needed → re-delegate the implementer with the findings. **Max 3 rounds
per unit**; still not solid → stop and ask the user, proposing architectural
changes that would make the implementation tractable. Harnesses without
sub-agents run the roles as sequential passes (review pass: findings only,
no edits).

**Consequences**: Bounded loops prevent endless churn; escalation keeps humans
in the loop on stuck units; reviewer discipline prevents review/fix
cross-contamination.

## D-008 — Plan-review gate

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: "Easy review" should happen on small artifacts before code
exists, not on large diffs after.

**Decision**: Plan files carry `Status: draft → approved → in-progress →
done`. No phase of an unapproved plan may start. Approval is the user's; an
optional adversarial pass (fresh session red-teams the draft) may precede it.
Review cadence (per-phase vs wave-end) is declared in the plan.

**Consequences**: Humans review ~60-line plans instead of thousands of lines
of diff; the implementer loop never invents scope.

## D-009 — Skills in `.agents/skills/`; AGENTS.md self-sufficient

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: The repo must work with any agent/harness — DSH discovers
`.agents/skills/` natively (rank 200, `project-agents`), the SKILL.md format
is the open Agent Skills format, and many tools read root AGENTS.md.

**Decision**: Skills live in `.agents/skills/` (committed; DSH hot-reloads).
AGENTS.md + docs/ carry the complete workflow on their own — skill support is
an optimization, never a dependency. No harness-specific config in the repo.

**Consequences**: Tool-private skill dirs (e.g. `.claude/skills/`) can symlink
here if ever needed; skill bodies must never duplicate docs (pointers only).

## D-010 — Review ritual: findings are citizens

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: The 2026-12 review's value came from its ID'd findings, but the
report sat at the repo root, untracked — the tracker said "releasable" while
the report said "fix C1 before public deployment".

**Decision**: Reviews are recorded in `docs/reviews/YYYY-MM-<topic>.md` with
stable finding IDs (C/H/M/L), proofs, and a verdict — by a fresh-context
reviewer that never edits code. Findings enter the PROGRESS fix queue (or
Capture); "won't fix" becomes a DECISIONS.md entry; the tracker and the report
agree at all times.

**Consequences**: The pipeline is self-feeding (review → capture → triage →
plan → implement → review); drift between report and tracker is a P0 doc bug.

## D-011 — Worker Docker-socket exposure: scoped socket proxy

**Date**: 2026-12-11 (approved with the review-remediation plan) ·
**Status**: accepted

**Context**: The worker container mounts `/var/run/docker.sock` → full Docker
API (2026-12 review H1: host-root-equivalent, the amplifier that turns C1's
arbitrary-write primitive into host compromise). The worker needs only a
slice: container create/start/kill/rm/inspect/wait, image pull/inspect, volume
inspect (seccomp host-path resolution). SECURITY.md §7.1 had documented the
socket as irreducible. Options weighed: (A) scoped socket proxy, (B) dedicated
docker host/VM for judges, (C) harden-only with the raw socket kept.

**Decision**: Option A — front the socket with `tecnativa/docker-socket-proxy`
scoped to exactly the endpoints the worker needs; the worker talks to the
proxy; **no socket mount on the worker**; the worker runs non-root and carries
the full hardening set (`cap_drop: [ALL]`, `no-new-privileges`, resource
limits, log rotation). Implemented in the review-remediation plan, phase 2.
(B — a dedicated judge host — stays a future option if the topology outgrows
the single VM.)

**Consequences**: The full-API exposure is removed even if another worker RCE
appears; one more production component (and failure mode) enters the stack;
SECURITY.md §7.1 + DEPLOY.md are updated to the final topology and the
residual-risk entry is revised accordingly.

## D-012 — Current-password throttling: failure-only, per-user, bounded window

**Date**: 2026-12-11 (approved with the review-remediation plan) ·
**Status**: accepted

**Context**: `PATCH /api/me` proves possession of the current password for
sensitive changes with no throttle → a stolen access token enables online
brute-force (queue item F1; decision points: failure-only counting,
rate-limit key, lockout-DoS). Existing infrastructure: in-memory sliding-window
throttles (`apps/api/src/auth/throttle.rs`) and the per-user limiter keyed
`(user_id, action)` with `rate_limit_configs` budgets
(`apps/api/src/rate_limit.rs`) — a fixed 1-hour window recording every attempt.

**Decision**: Failure-only counting — only wrong-`current_password`
verifications consume budget; a success resets the user's failure counter.
Per-user key via the existing `(user_id, action)` shape, new action key
(`password_change_proof`), seeded budget **5 failures / 15 min**,
admin-tunable via `rate_limit_configs`. No IP key: the codebase deliberately
does not trust `X-Forwarded-For`, and an IP key would let an attacker burn a
victim's budget from the victim's network. No hard lockout — **429 +
`Retry-After`** until the window slides (a permanent lockout is a worse DoS).
The frontend must not treat 429 as session expiry (Phase 22's 400-vs-401
lesson, extended). The required limiter extension (per-check window +
clear-on-success path) is part of the remediation plan's phase 10.

**Consequences**: Brute-force through a stolen token is capped at ≤5
argon2id-verified attempts per 15 min per user; legitimate users are affected
only after 5 wrong passwords (typo-tolerant); operators tune the budget
without a deploy.

## D-013 — Autonomous wave orchestration ("Go")

**Date**: 2026-12-11 (approved by the maintainer) · **Status**: accepted

**Context**: The per-phase ceremony (D-006…D-008, D-010) works but needs a
human to start and supervise each phase; the R-phase 1 run showed the pattern
is fully mechanical up to the decision points.

**Decision**: Two role-pure skills — `prepass-orchestrator` (receives
**Go**, optional checkpoint length, default 20 delegations; drives the active
approved plan, Track A only: sequential single-writer delegation, progress
lines without waiting, soft checkpoint guard, stops on user input or plan
completion; never writes code) and `prepass-workflow-agent` (executes exactly
one phase per fresh context: self-orienting, D-007 implementer/reviewer loop,
record, commit, push, CI watch, strict structured return contract) — so each
agent loads exactly one role and cannot confuse the two. CI policy: core jobs
(`rust`, `test`, `web`, `judging`, `audit`, `compose`) green per phase; slow
jobs (`judging-runsc`, `smoke`, `e2e`) reported per phase and blocking at wave
end. Harness-neutral (DSH: fresh-context `subagent`, never fork;
sequential-pass fallback).

**Consequences**: A multi-phase wave (e.g. the 12-phase remediation plan) can
run unattended; human touchpoints reduce to the plan-review gate (D-008),
needs-user exits, and the checkpoint. The orchestrator never writes code —
the tracker remains the single source of truth.