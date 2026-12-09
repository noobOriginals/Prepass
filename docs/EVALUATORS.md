# Custom evaluators — contract, templates & failure modes

The custom evaluator is the statement's **output contract for comparisons the
built-ins cannot express** (fuzzy matching, structural checks, partial credit).
This document is the evaluator contract's source of truth (docs/PLAN.md §5
sketches the scoring model; the executable contract lives here). The
generator/stress-testing tooling is documented in `docs/TEST-TOOLING.md`.

## The contract

An evaluator is a **single Python file** the author attaches to a subtask
whose comparison is `custom_evaluator`. It runs **in the sandbox** — the same
Docker isolation as submissions (Phase 9 hardening: `--network none`,
read-only rootfs, non-root, seccomp, CPU/memory/pids limits, the staging disk
watchdog) — with the subtask's memory limit and the harness-wide
`JUDGE_EVALUATOR_TIME_LIMIT_MS` time budget (default 10 s). The evaluator is
AUTHOR content: owner-only, never exposed to solvers, and untrusted code is
never run outside the sandbox.

### Inputs (argv)

```
python3 ./evaluator.py <submission_dir> <expected_dir>
```

- `argv[1]` — the **submission output** directory:
  - stdin mode: `output.txt` (the program's stdout) + `stderr.txt`;
  - files mode: the produced output file tree (paths relative to the dir).
- `argv[2]` — the **expected output** directory, same layout (the author's
  expected files / expected stdout). The expected side is NEVER exposed to
  solvers — only the evaluator (in its own sandbox) sees it.

### Output

The **first line of stdout** must be a JSON object:

```json
{"score": 0.85, "reason": "3 of 4 lines matched"}
```

- `score` — a number in **0..1** (partial credit). Values outside the range
  are clamped; a non-numeric or missing `score` is a failure (below).
- `reason` — a short human-readable explanation (shown to the author in the
  results' detail column; empty is fine).
- Anything after the first line is ignored. Exit code 0 required.

### Score semantics

- `score >= 1.0` → verdict `correct`.
- `0 <= score < 1.0` → verdict `wrong_answer` with **partial credit**: the
  subtask's `output_score` is the score (0..1), and the results page shows it
  as the subtask's "output credit" next to the aggregate score (Phase 23).
- The subtask score formula is unchanged (docs/PLAN.md §5):
  `weight × output_score × time_factor`, memory a hard gate.

## Failure modes (pinned by the worker tests)

An evaluator that cannot produce a grade is a **judge-side failure**, not a
wrong answer by the submission (Phase 23 fix — previously every failure
collapsed into `wrong_answer`, indistinguishable from a legitimate low
score). The intended behavior, now enforced + tested:

| Failure | Verdict | Notes |
|---|---|---|
| Non-zero exit (crash) | `runtime_error` | the stderr tail rides along as the reason |
| Timeout (past the evaluator budget) | `runtime_error` | killed at budget |
| Invalid JSON on the first line | `runtime_error` | "evaluator produced no JSON score" |
| Valid JSON but missing/non-numeric `score` | `runtime_error` | same reason |
| Legitimate `score: 0` | `wrong_answer` | the evaluator RAN and graded zero — the reason renders verbatim |
| `score` out of 0..1 | graded | clamped to the range |

The split that matters: **infrastructure failure → `runtime_error`** (the
statement's evaluator is broken — fix it); **legitimate low score →
`wrong_answer` with partial credit** (the submission's output earned it).

## Starter templates

Copy-paste Python (stdin mode — for files mode, walk the directories instead
of reading `output.txt`; the contract above applies). Each prints the
`{score, reason}` JSON contract; adapt the constants to your statement.

### 1. Line-count match (partial credit by closeness)

Full credit when the line counts match; proportional partial credit as they
diverge (within a 4-line window).

```python
import json
import sys

def read_lines(path):
    try:
        with open(path) as f:
            return [l for l in f.read().splitlines() if l.strip() != ""]
    except OSError:
        return []

actual = read_lines(sys.argv[1] + "/output.txt")
expected = read_lines(sys.argv[2] + "/output.txt")

if not expected:
    print(json.dumps({"score": 1.0 if not actual else 0.0,
                      "reason": "no expected lines"}))
    sys.exit(0)

diff = abs(len(actual) - len(expected))
score = 1.0 if diff == 0 else max(0.0, 1.0 - diff / 4.0)
print(json.dumps({"score": score,
                  "reason": f"line count {len(actual)} vs {len(expected)} (diff {diff})"}))
```

### 2. Numeric closeness with tolerance (per-token partial credit)

Every whitespace-separated token that parses as a number is compared within
an absolute tolerance; the score is the fraction of tokens that match
(non-numeric tokens must match exactly).

```python
import json
import sys

TOLERANCE = 1e-6  # absolute — adapt to your statement

def tokens(path):
    try:
        with open(path) as f:
            return f.read().split()
    except OSError:
        return []

actual = tokens(sys.argv[1] + "/output.txt")
expected = tokens(sys.argv[2] + "/output.txt")

if not expected:
    print(json.dumps({"score": 1.0 if not actual else 0.0,
                      "reason": "no expected tokens"}))
    sys.exit(0)

def close(a, b):
    try:
        return abs(float(a) - float(b)) <= TOLERANCE
    except ValueError:
        return a == b

matched = sum(1 for a, b in zip(actual, expected) if close(a, b))
# Length mismatches cost proportionally too.
score = matched / max(len(actual), len(expected))
print(json.dumps({"score": score,
                  "reason": f"{matched}/{max(len(actual), len(expected))} tokens within {TOLERANCE}"}))
```

### 3. Set equality (Jaccard similarity)

Order-insensitive comparison: the score is the Jaccard similarity of the
whitespace-separated token sets (1.0 = same set, 0.0 = disjoint).

```python
import json
import sys

def token_set(path):
    try:
        with open(path) as f:
            return set(f.read().split())
    except OSError:
        return set()

actual = token_set(sys.argv[1] + "/output.txt")
expected = token_set(sys.argv[2] + "/output.txt")

if not expected:
    print(json.dumps({"score": 1.0 if not actual else 0.0,
                      "reason": "no expected tokens"}))
    sys.exit(0)

union = actual | expected
intersection = actual & expected
score = len(intersection) / len(union) if union else 1.0
print(json.dumps({"score": score,
                  "reason": f"Jaccard {len(intersection)}/{len(union)}"}))
```

### 4. Longest common prefix (sequence closeness)

For ordered outputs where early lines matter most: the score is the ratio of
the longest common prefix (line-wise) to the expected line count.

```python
import json
import sys

def read_lines(path):
    try:
        with open(path) as f:
            return f.read().splitlines()
    except OSError:
        return []

actual = read_lines(sys.argv[1] + "/output.txt")
expected = read_lines(sys.argv[2] + "/output.txt")

if not expected:
    print(json.dumps({"score": 1.0 if not actual else 0.0,
                      "reason": "no expected lines"}))
    sys.exit(0)

prefix = 0
for a, b in zip(actual, expected):
    if a != b:
        break
    prefix += 1
score = prefix / len(expected)
print(json.dumps({"score": score,
                  "reason": f"first {prefix}/{len(expected)} lines match"}))
```

## Authoring notes

- The evaluator sees ONLY the two directories above — no statement text, no
  subtask metadata. Design the check around the outputs themselves.
- Keep the evaluator deterministic and side-effect-free (it runs once per
  submission per subtask).
- A broken evaluator fails EVERY submission on that subtask with
  `runtime_error` — validate the statement (Phase 20) before curation; the
  curation auto-check runs reference solutions through the same pipeline.
- Built-in comparisons (exact / numeric tolerance / unordered lines / file
  diff) remain the right tool when they fit — the evaluator is for the
  residue.