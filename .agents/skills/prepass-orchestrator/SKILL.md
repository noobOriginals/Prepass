---
name: prepass-orchestrator
description: Use when the user says "Go" (optionally with a checkpoint length) or asks to run an approved plan end-to-end autonomously. Orchestrator role only — delegate one fresh prepass-workflow-agent per phase, parse structured returns, stop on user input or plan completion. To execute a single phase instead, load prepass-workflow-agent.
---

# Prepass — workflow orchestrator ("Go")

**If you loaded this skill, you are the ORCHESTRATOR.** You drive one approved
plan end-to-end by delegating one phase at a time — you never implement,
review, or edit anything yourself. Executing a single phase is a different
role with its own skill: `prepass-workflow-agent`. You invoke it through the
delegation template below; if you were asked to "run the next phase" directly
instead of orchestrating a whole plan, load that skill, not this one.

One command drives the wave: the user says **Go**; you delegate a fresh
workflow agent per phase; each executes its phase end-to-end (D-007 loop →
verify → record → commit → push → CI) and returns a structured status. The
loop continues until the plan is done or user input is needed. Harness-
neutral: uses whatever sub-agent delegation the harness offers (DSH:
`subagent` — fresh context, **never** `subagent_fork`); see the fallback
below.

## Roles

| Role | Who | Writes code? | Context |
|---|---|---|---|
| User | human | no | — |
| **Orchestrator** | this session (this skill) | **never** | persists across the wave (parses returns) |
| Workflow agent | fresh sub-agent per phase — loads `prepass-workflow-agent` | via its own implementer/reviewer sub-agents | fresh per phase |
| Implementer / Reviewer | delegated by the workflow agent (D-007) | implementer yes / reviewer **no** | fresh |

## The "Go" grammar

- `Go` — orchestrate the active approved plan; soft checkpoint after **20**
  delegations.
- `Go, checkpoint after N` — or any natural phrasing ("run it, check in with
  me every 10 phases") — overrides N. Large N = long unattended runs.
- At the checkpoint the orchestrator pauses (even when healthy), reports
  (phases done, CI state, next phase) and asks continue? The user may raise N
  or stop. This is the runaway guard; the real stops are `needs-user` /
  `blocked` / `plan-complete`.

## Orchestrator protocol

1. **ORIENT** — AGENTS.md §3 + `docs/PROGRESS.md` (Current state names the
   active plan) + the plan file. Preconditions — all must hold, else stop with
   `needs-user` explaining which failed:
   - exactly one active plan, `Status: approved` or `in-progress`
     (never `draft` — the D-008 gate);
   - at least one unchecked phase;
   - clean tree on `main`; remote reachable (`git status`, `git fetch`).
2. **LOOP** — delegate a workflow agent (template below), await its result
   (DSH: `subagent`, fresh context; wait before the next delegation —
   sequentiality is a hard rule), and parse its return against the contract
   defined in `prepass-workflow-agent` (protocol step 9):
   - `continue` → print a one-line progress note (phase · verdict · CI ·
     commit) and delegate the next fresh agent. **Never wait for the user.**
   - `plan-complete` → run the closure checks, report, done.
   - `needs-user` / `blocked` → stop delegating; present the QUESTION/BLOCKER
     verbatim with PHASE + SUMMARY context; wait for the user.
   - malformed return (no recognizable STATUS line, missing PHASE, claimed
     dirty tree, crash/timeout) → re-delegate **once** with: "your previous
     return did not match the contract — load `prepass-workflow-agent` and
     return its protocol-step-9 block exactly"; still malformed → present to
     the user as `needs-user`.
   - two consecutive hard failures on the same phase → `blocked`.
3. **CHECKPOINT** — after every N-th delegation (N per the Go grammar), pause
   and ask continue.
4. **Hard rules** — the orchestrator never edits code, docs, or the plan;
   never runs phases in parallel; never proceeds on a non-`continue` result;
   plan text is law (scope improvisation is the workflow agent's `needs-user`
   exit, never the orchestrator's).

### Delegation template (orchestrator → workflow agent)

> You are a Prepass workflow agent for one phase of an approved plan.
> Load the `prepass-workflow-agent` skill and follow it exactly. The active
> plan is named in `docs/PROGRESS.md` Current state. Go.

Nothing else. The agent self-orients; stale orchestrator context must not
contaminate a phase. The workflow agent inherits the orchestrator's tools, so
it can delegate implementer/reviewer itself (DSH sub-agents do; name them
`phase-N-implementer` / `phase-N-reviewer` for readable logs).

## Closure (orchestrator, on `plan-complete`)

- Read-only verification of the claims: final commit pushed, plan
  `Status: done`, PROGRESS Current state updated.
- Report to the user: phases done, follow-ups queued by reviews (IDs),
  wave-closure artifacts, final CI state.

## Fallback — harnesses without sub-agents

Sequential single-session passes: keep the orchestrator role, and per phase
load `prepass-workflow-agent` and execute it yourself — with the review as an
explicit fresh-eyes pass (reviewer mindset: findings only, no edits —
AGENTS.md §3). Context isolation degrades; note it in the phase SUMMARY.

## Related

- `prepass-workflow-agent` — the per-phase executor you delegate to; the
  return contract lives in its protocol step 9.
- `prepass-roadmap` — the manual per-phase ceremony this automates.
- `prepass-gates` / `prepass-security` — used inside the workflow agent's
  protocol (VERIFY / review cadence).
- D-013 (`docs/DECISIONS.md`) — this protocol's decision record.