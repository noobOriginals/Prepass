---
name: prepass-orchestrator
description: Use when the user says "Go" (optionally with a checkpoint length) or asks to run an approved plan end-to-end autonomously. Orchestrator protocol — one fresh workflow agent per phase, structured returns, push + core-CI green per phase, stop on user input or plan completion.
---

# Prepass — workflow orchestrator ("Go")

One command drives a whole plan: the user says **Go**; an orchestrator agent
delegates one fresh workflow agent per phase; each agent completes one phase
end-to-end (implementer/reviewer loop → verify → record → commit → push → CI)
and returns a structured status. The loop continues until the plan is done or
user input is needed. Harness-neutral: uses whatever sub-agent delegation the
harness offers (DSH: `subagent` — fresh context, **never** `subagent_fork`);
see the fallback below.

## Roles

| Role | Who | Writes code? | Context |
|---|---|---|---|
| User | human | no | — |
| Orchestrator | the session that received "Go" + this skill | **never** | persists across the wave (parses returns) |
| Workflow agent | one fresh sub-agent per phase | via its own implementer/reviewer sub-agents | fresh per phase |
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
   sequentiality is a hard rule), parse the return contract:
   - `continue` → print a one-line progress note (phase · verdict · CI ·
     commit) and delegate the next fresh agent. **Never wait for the user.**
   - `plan-complete` → run the closure checks, report, done.
   - `needs-user` / `blocked` → stop delegating; present the QUESTION/BLOCKER
     verbatim with PHASE + SUMMARY context; wait for the user.
   - malformed return (unknown STATUS, missing PHASE, claimed dirty tree,
     crash/timeout) → re-delegate **once** with: "your previous return did not
     match the contract — re-read this skill and return it exactly"; still
     malformed → present to the user as `needs-user`.
   - two consecutive hard failures on the same phase → `blocked`.
3. **CHECKPOINT** — after every N-th delegation (N per the Go grammar), pause
   and ask continue.
4. **Hard rules** — the orchestrator never edits code, docs, or the plan;
   never runs phases in parallel; never proceeds on a non-`continue` result;
   plan text is law (scope improvisation is the workflow agent's `needs-user`
   exit, never the orchestrator's).

### Delegation template (orchestrator → workflow agent)

> You are a Prepass workflow agent for one phase of an approved plan.
> Load the `prepass-orchestrator` skill and follow its **Workflow agent
> protocol** exactly. The active plan is named in `docs/PROGRESS.md`
> Current state. Go.

Nothing else. The agent self-orients; stale orchestrator context must not
contaminate a phase. The workflow agent inherits the orchestrator's tools, so
it can delegate implementer/reviewer itself (DSH sub-agents do; name them
`phase-N-implementer` / `phase-N-reviewer` for readable logs).

## Workflow agent protocol (the "Go" recipient)

1. **ORIENT** per AGENTS.md §3 step 1: PROGRESS → active plan → the first
   **unchecked** phase (strict order). Then `git status`:
   - dirty tree on arrival = a previous agent crashed mid-phase → reconcile:
     read the diff + the tracker, either finish the unit or revert and restart
     the phase cleanly; ambiguous → return `needs-user`.
2. **Execute the phase** — the full D-007 loop (AGENTS.md §3 step 3):
   implementer sub-agent → fresh-context reviewer sub-agent (reports, never
   edits) → re-delegate with the reviewer's findings → **max 3 rounds** →
   still not solid → return `needs-user`, proposing architectural changes or
   simplifications that would make the phase tractable.
3. **Plan review cadence** — if the plan schedules a full re-review for this
   phase (e.g. "after phase 2", "wave end"), run the `prepass-security` review
   ritual as a fresh reviewer sub-delegation; queue findings per D-010; record
   the review doc path in SUMMARY.
4. **VERIFY** — the plan's gates + every acceptance criterion demonstrated
   (`prepass-gates` decision tree). Red gates = never done.
5. **RECORD** — same commit: tick the phase checkbox(es) in the plan file,
   tick queue rows in PROGRESS, update PROGRESS (Current state / Recent
   sessions / gotchas; paste recorded manual verifications into the phase's
   PROGRESS entry), DECISIONS entries if any, CHANGELOG if user-visible.
   Commit form per the plan's Conventions (the 2026-12 remediation wave:
   `R-phase N: <title> — <ids>`). Then the small `docs:` hash-record commit.
6. **PUSH** — `git push origin main` once, after both commits (the pre-push
   hook runs local CI). Rejected → `git pull --rebase` + retry once; rebase
   conflict → `needs-user`. **Never force-push.**
7. **CI** — find the run for the pushed commit (`gh run list --commit <sha>`)
   and poll `gh run view --json jobs` until the **core jobs** conclude:
   - **Core** (blocking): `rust`, `test`, `web`, `judging`, `audit`, `compose`
     — all green, else `continue` is forbidden: red caused by this phase's
     change → fix-forward via another implementer round (counts toward the
     3-round cap); red that is not yours (verify against the previous commit's
     run) → `blocked` with the failing job + log pointer.
   - **Slow** (non-blocking per phase): `judging-runsc`, `smoke`, `e2e` —
     record their status at core-green time (running/pending/red) in SUMMARY;
     a slow job already red must be reported (the orchestrator flags it to the
     user). Their final verdict is checked at wave end.
   - CI unreachable / no run starts within a reasonable wait → `needs-user`
     (never claim green without a run).
8. **Wave end** — if this was the last unchecked phase: run the plan's
   **Wave end** section (Status → done, archive to `docs/history/plans/`,
   PROGRESS/CHANGELOG updates), then wait for the **final** commit's full CI
   run — including `judging-runsc`, `smoke`, `e2e` — and require all green.
   Red slow job at wave end → `blocked` (fix or the user decides); never close
   a wave on red. This wait is the wave's long pole — by design. Return
   `plan-complete`.
9. **Return contract** — the final message MUST end with exactly this block
   (the orchestrator parses it strictly; anything else is malformed):

````
STATUS: continue | plan-complete | needs-user | blocked
PHASE:  <R-phase N — title>
COMMITS: <phase hash> (+ <hash-record>)
PUSH:   pushed <sha> | failed: <reason>
CI:     core-green <run-id> (slow: <status>) | red <job> <run-id> | not-run: <reason>
SUMMARY: <2–5 lines: what changed, gates run, reviewer verdict, review doc>
NEXT:    <one line — what the next agent picks up>     [continue only]
QUESTION: <verbatim for the user>                      [needs-user only]
BLOCKER: <verbatim>                                    [blocked only]
````

   Never return with a dirty tree, an unpushed phase commit, or a red core
   gate. If you cannot identify exactly one next phase → `needs-user`.

## Closure (orchestrator, on `plan-complete`)

- Read-only verification of the claims: final commit pushed, plan
  `Status: done`, PROGRESS Current state updated.
- Report to the user: phases done, follow-ups queued by reviews (IDs),
  wave-closure artifacts, final CI state.

## Fallback — harnesses without sub-agents

Run the protocol as sequential single-session passes: take the orchestrator
role, then per phase execute the workflow agent protocol yourself, with the
review as an explicit fresh-eyes pass (reviewer mindset: findings only, no
edits — AGENTS.md §3). Context isolation degrades; note it in the phase
SUMMARY.

## Related

- `prepass-roadmap` — the manual per-phase ceremony this skill automates.
- `prepass-gates` — the gate decision tree used in VERIFY.
- `prepass-security` — the review ritual used by the plan's review cadence.
- D-013 (`docs/DECISIONS.md`) — this protocol's decision record.