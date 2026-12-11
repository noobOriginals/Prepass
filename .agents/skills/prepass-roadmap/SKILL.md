---
name: prepass-roadmap
description: Use when planning a work wave, creating/approving a plan file, starting a roadmap phase, or batching fix-queue items — plan template, lifecycle, phase ceremony, review cadence, commit/tracker protocol.
---

# Prepass — planning & phase ceremony

The workflow: capture → triage → plan → (user approves) → implement loop →
review → ship. AGENTS.md §3–§4 carries the always-on version; this skill is
the full ceremony.

## Plan files (`docs/plans/YYYY-MM-<slug>.md`)

Template:

````markdown
# Plan: <title>

Status: draft            # draft | approved | in-progress | done | abandoned
Source: <review findings / PLAN.md §X / capture items / user request>
Goal: <2–3 sentences>
Scope: <in scope / explicitly out>
Decisions needed: <DECISIONS.md entries to draft before approval>
Review cadence: <wave-end | after phases X, Y | per-phase>

## Phase 1 — <title>
- [ ] Goal / deliverables
- [ ] Acceptance criteria — each a command, test, or observable behavior a
      fresh agent can verify without asking anyone
- [ ] Gates: <make targets>

## Phase 2 — ...

## Risks & notes
````

Rules:

- **Phases are sized for one session each** (~one commit). Order is strict:
  phase N+1 starts only after phase N is committed and ticked.
- Acceptance criteria must be machine-checkable — the implementer is often a
  different agent than the planner.
- Design decisions happen at plan time (draft the DECISIONS.md entries), never
  discovered mid-implementation.
- **The user approves before any phase starts** (`Status: approved`). Optional
  adversarial pass: a fresh session red-teams the draft (missing ACs, ordering
  dependencies, scope creep) before asking for approval.

## Track A — phase ceremony (per phase, per session)

1. ORIENT (AGENTS.md §3 step 1) + read the plan file.
2. Restate the phase's acceptance criteria (in the session notes or out loud).
3. Implement via the delegation loop (AGENTS.md §3 step 3): implementer →
   reviewer (reports, never edits) → max 3 rounds → escalate to the user with
   architectural proposals if still not solid.
4. VERIFY: the plan's gates + every acceptance criterion demonstrated.
5. RECORD (same commit): tick the phase checkbox; update `docs/PROGRESS.md`
   (Current state, Recent sessions + commit hash, gotchas worth keeping);
   `CHANGELOG.md` if user-visible. Commit: `phase N: <title>`. Repo
   convention: the phase commit is followed by a small `docs:` commit
   recording its hash in the tracker.
6. HANDOFF: the next session must cold-start from PROGRESS + plan.
7. Review cadence per the plan (e.g., after security-sensitive phases): run
   the review ritual (`prepass-security` skill); findings → fix queue.

**Wave end**: all phases ticked → plan `Status: done` → move the file to
`docs/history/plans/` → update PROGRESS "Current state" → CHANGELOG/tag per
release policy.

## Track B — fix queue batches

- Pick ≤3 related single-area items from the PROGRESS "Fix queue" (stable
  IDs; review findings keep their C/H/M/L IDs).
- Same loop (steps 2–6); commit: `fix: <theme> — <ids>`.
- Tick queue items in the same commit; "won't fix" → DECISIONS.md entry +
  queue status update (never silence).
- A batch growing beyond the sizing rule → promote it to a plan file (Track A).

## Capture & triage

- **Capture**: one line in PROGRESS "Capture (untriaged)" (date + source).
  Zero structure required — ideas, findings, bugs, chores.
- **Triage** (periodic or on demand, with the user): promote to a queue item
  or fold into a plan phase. Triage keeps PROGRESS slim and every item
  traceable to a source.

## Health checks

- **Cold-start test**: hand a fresh agent only AGENTS.md + PROGRESS.md + the
  active plan and ask "what's next, and why?" If it can't answer, the docs
  drifted — fix the docs before continuing work.
- **Tracker consistency**: PROGRESS Current state ↔ plan checkboxes ↔ queue ↔
  git log. Any drift: fix the tracker first (AGENTS.md §6).

## Related

- `prepass-orchestrator` — the automated variant: one "Go" (optional
  checkpoint-after-N, default 20) drives this ceremony phase-by-phase (D-013).
  Track A only. It delegates `prepass-workflow-agent` — the skill that
  executes a single phase of this ceremony end-to-end (structured return,
  push + core-CI green per phase, stop conditions).