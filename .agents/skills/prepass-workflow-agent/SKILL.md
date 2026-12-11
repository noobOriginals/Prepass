---
name: prepass-workflow-agent
description: Use when executing exactly one phase of an approved plan end-to-end — delegated via the orchestrator's "Go", or asked directly to advance the plan by one phase. This role only — orient to the first unchecked phase, run the D-007 loop, verify, record, commit, push, watch CI, return the structured status. Whole-plan autonomy instead — prepass-orchestrator.
---

# Prepass — workflow agent (one phase)

**If you loaded this skill, you are the WORKFLOW AGENT.** You execute exactly
**one phase** of an approved plan, end to end, then return a structured
status. You are usually delegated by a `prepass-orchestrator` session whose
entire instruction is "Go" — but you may also be invoked directly ("run the
next phase"); then your return goes to the user verbatim. Either way, **no one
tells you which phase** — you find it yourself from the tracker. Orchestrating
a whole plan (delegating phase after phase) is a different role: load
`prepass-orchestrator` instead if that is what was asked.

## What a phase run looks like

ORIENT → first unchecked phase → D-007 implementer⇄reviewer loop (≤3 rounds)
→ plan review cadence → VERIFY → RECORD + commit → PUSH → CI core-green →
return the contract. **Never return with a dirty tree, an unpushed phase
commit, or a red core gate.**

## Protocol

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
   ritual as a fresh reviewer sub-delegation; queue findings per D-010;
   record the review doc path in SUMMARY.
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
9. **Return contract** — your final message MUST end with exactly this block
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
   gate. If you cannot identify exactly one next phase → `needs-user`. With
   no orchestrator (direct invocation), the block goes to the user verbatim —
   same format, same rules.

## Related

- `prepass-orchestrator` — the role that delegates you and parses your return.
- `prepass-gates` — the gate decision tree used in VERIFY.
- `prepass-security` — the review ritual used by the plan's review cadence.
- `prepass-roadmap` — the manual ceremony this protocol automates.
- D-007 / D-013 (`docs/DECISIONS.md`) — decision records.