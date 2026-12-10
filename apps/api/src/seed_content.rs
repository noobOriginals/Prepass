//! Phase 33 — first-run CONTENT seeding: the engine behind the
//! `seed-content` binary (`make db-seed-content` / `make deploy-seed-content`).
//!
//! # What it seeds
//!
//! The companion `seed` binary creates the admin USER; this module seeds the
//! CONTENT a fresh deploy needs to feel complete:
//!
//!   * **Eight statements** covering every comparison mode (exact, numeric
//!     tolerance, unordered lines, file diff, custom evaluator), both I/O
//!     modes (stdin + files) and all six judge languages (Python, C++, Java,
//!     Rust, C, Go — the Phase 12 languages included where sensible). Each
//!     carries an example subtask + ≥1 hidden subtasks, a reference solution,
//!     tags and a difficulty rating.
//!   * **The official "Starter pack" collection** (Phase 26 shape): owner =
//!     the seeded admin, `visibility = public`, `is_official = true`,
//!     containing every seeded statement in learning order.
//!
//! # Idempotency — SKIP-IF-EXISTS by slug (the documented mechanism)
//!
//! Re-running never duplicates and never overwrites:
//!
//!   * **statements** — keyed by `slug`. A statement whose slug already
//!     exists is left ALONE (inserted on the first run, no-op after). The
//!     skip-if-exists shape (over an upsert) is deliberate: a site owner may
//!     have edited the seeded content, and a re-seed must never clobber
//!     owner edits — the seed populates, it does not manage. (The one
//!     exception: a slug that is FREE but a title that is TAKEN by another
//!     statement is skipped with a warning — the Phase 20 duplicate-title
//!     lint would block publishing it anyway.)
//!   * **collection** — keyed by `slug` (`starter-pack`). Reused when it
//!     exists; its items are then topped up (`ON CONFLICT DO NOTHING`) so a
//!     partially-seeded collection still ends up complete without duplicating
//!     existing items.
//!   * **tags** — resolved BY NAME with the Phase 28 assign-or-create helper
//!     ([`crate::handlers::tags::resolve_tag_ids`], case-insensitive match),
//!     so a re-run links to the existing tags, never duplicates them.
//!
//! # Decisions (documented per the Phase 33 spec)
//!
//!   * **Author = the seeded admin.** The admin is looked up by
//!     `SEED_ADMIN_EMAIL` (default `admin@prepass.local` — the same variable
//!     the Phase 1 `seed` binary uses). Missing admin → a clear error naming
//!     the fix (`make db-seed` / `make deploy-seed` first), never a silent
//!     fallback author.
//!   * **category `curated` + curation `approved` + status `published`.**
//!     The seeded content is ADMIN content: it ships curator-verified (the
//!     browse "Curated" tab + the verified badge — a fresh site looks
//!     finished) and is published immediately (it must surface without a
//!     manual publish step). The user curation pipeline is for user-uploaded
//!     statements; seeding admin content straight through it would award
//!     reputation and manufacture review records that never happened. The
//!     references are correct BY CONSTRUCTION (verified against the judge's
//!     exact toolchains) and every statement passes the SAME authoring
//!     validation + quality lint the publish gate runs (below) — so
//!     "approved" reflects a checked shape, not a shortcut. Editing a seeded
//!     statement later follows the normal Phase 17 rules (a curated+approved
//!     statement demotes on edit — consistent, not a bug).
//!   * **Direct SQL inserts mirroring the API handlers** — the same INSERT
//!     shapes as `handlers/statements.rs` (statement + subtasks + the
//!     Phase 19 revision-1 baseline + the Phase 28 tag links, one
//!     transaction per statement), so seeded rows are indistinguishable from
//!     API-authored ones. Side effects the API would fire are deliberately
//!     NOT replicated: no rate-limit consumption (a seed is not a user
//!     action), no reputation awards (no farming), no audit events (no
//!     privileged mutation happened).
//!   * **Validation + lint are BUILT IN.** Every statement runs through
//!     [`validation::validate_statement`] (the authoring rules) and
//!     [`lint::lint_statement`] (the quality-lint engine — the SAME pure
//!     functions the publish gate uses) before its rows are written. An
//!     error-severity finding aborts the run with the finding detail (a
//!     content bug fails LOUDLY at seed time — it can never become a
//!     statement that fails to publish later).
//!   * **No contests.** The seed content creates no contests and assumes
//!     nothing about contest lifecycle (the Phase 32 handoff: a published
//!     contest past its window stays `published` until a manager finishes
//!     it — irrelevant here: the seed simply does not touch contests).
//!
//! # The content itself
//!
//! [`STATEMENTS`] is the single source of truth (slug, title, markdown,
//! language, io mode, tags, difficulty, reference solutions, subtasks). The
//! expected outputs were generated by running every reference solution
//! through the judge's exact pinned toolchains (the worker language
//! registry's compile/run commands in the pinned sandbox images) — the
//! references pass their own statements' auto-check by construction.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use uuid::Uuid;

use crate::error::ApiError;
use crate::handlers::tags;
use crate::lint::{lint_statement, LintInput, LintSubtask};
use crate::models::{
    CollectionVisibility, ComparisonType, CreateStatementRequest, FileEntry, IoMode, Language,
    LintSeverity, ReferenceSolution, RevisionSnapshot, RevisionSubtask, SubtaskInput,
};
use crate::validation::{self, NormalizedSubtask};

// ---------------------------------------------------------------- error

#[derive(Debug, thiserror::Error)]
pub enum SeedContentError {
    /// The admin author does not exist — the Phase 1 `seed` binary has not
    /// run (or uses a different `SEED_ADMIN_EMAIL`).
    #[error(
        "seeded admin not found ({email}) — run the admin seed first \
         (make db-seed / SEED_ADMIN_PASSWORD=... make deploy-seed)"
    )]
    AdminNotFound { email: String },
    /// A statement definition failed authoring validation or the quality
    /// lint — a CONTENT BUG (the definitions are static and tested; this
    /// fires only if the code and the lint rules ever drift).
    #[error("statement '{slug}' is not seedable: {message}")]
    InvalidStatement { slug: String, message: String },
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

// ---------------------------------------------------------------- report

/// What happened to one statement definition during a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementOutcomeKind {
    /// The statement did not exist — it was inserted (published).
    Inserted,
    /// The slug already existed — left alone (the skip-if-exists rule).
    AlreadySeeded,
    /// The slug was free but ANOTHER statement carries the same title
    /// (case-insensitive) — skipped: the duplicate-title lint would block
    /// publishing it anyway. An environment condition, not a content bug.
    TitleTaken,
}

#[derive(Debug)]
pub struct StatementOutcome {
    pub slug: &'static str,
    pub kind: StatementOutcomeKind,
    /// Non-blocking lint warnings (expected EMPTY for the shipped content —
    /// they are surfaced so a drifted definition is visible, never silent).
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct CollectionOutcome {
    pub slug: &'static str,
    /// true = created by this run; false = an existing collection was reused.
    pub created: bool,
    /// Items added by this run (existing items are never duplicated).
    pub items_added: usize,
    /// The collection's total item count after the run.
    pub items_total: usize,
}

#[derive(Debug)]
pub struct SeedReport {
    pub admin_id: Uuid,
    pub statements: Vec<StatementOutcome>,
    pub collection: CollectionOutcome,
}

impl SeedReport {
    pub fn inserted(&self) -> usize {
        self.statements
            .iter()
            .filter(|s| s.kind == StatementOutcomeKind::Inserted)
            .count()
    }

    pub fn skipped(&self) -> usize {
        self.statements.len() - self.inserted()
    }
}

// ---------------------------------------------------------------- definitions

/// One subtask definition. Files-mode subtasks carry `input_files` /
/// `expected_files` (path + raw content — base64-encoded at insert time);
/// stdin-mode subtasks carry `input_text` / `expected_output`.
pub struct SeedSubtask {
    pub is_example: bool,
    pub input_text: Option<&'static str>,
    pub input_files: Option<&'static [(&'static str, &'static str)]>,
    pub expected_output: Option<&'static str>,
    pub expected_files: Option<&'static [(&'static str, &'static str)]>,
    pub time_target_ms: i32,
    pub time_limit_ms: i32,
    pub memory_limit_mb: i32,
    pub comparison: ComparisonType,
    pub tolerance: Option<f64>,
    pub evaluator_source: Option<&'static str>,
}

/// One statement definition — the full authoring payload (the same shape the
/// authoring API accepts, validated through [`validation::validate_statement`]
/// before it is inserted).
pub struct SeedStatement {
    pub slug: &'static str,
    pub title: &'static str,
    pub statement_md: &'static str,
    pub language: Language,
    pub io_mode: IoMode,
    /// Phase 28 difficulty (1..=5).
    pub difficulty: i16,
    /// Phase 28 tag names (resolved assign-or-create at seed time).
    pub tags: &'static [&'static str],
    /// (language, source) — the reference solution(s). The lint rule: the
    /// language MUST equal the statement's (the auto-check runs every
    /// solution through the statement's pipeline).
    pub reference_solutions: &'static [(Language, &'static str)],
    pub subtasks: &'static [SeedSubtask],
}

/// The official collection (Phase 26): owner = the seeded admin, public,
/// official, containing every seeded statement in learning order.
pub const COLLECTION_SLUG: &str = "starter-pack";
pub const COLLECTION_TITLE: &str = "Starter pack";
pub const COLLECTION_DESCRIPTION: &str = "The official starter pack — one problem per \
comparison mode (exact, numeric tolerance, unordered lines, file diff, custom evaluator) \
and a taste of every supported language. Authored by the Prepass admin: the friendly way \
around the platform.";

/// The seeded statement set, IN COLLECTION ORDER (the starter pack lists
/// them easy → hard). Eight statements covering:
///
/// | slug                | language | io     | comparison        | difficulty |
/// |---------------------|----------|--------|-------------------|------------|
/// | hello-prepass       | python   | stdin  | exact             | 1          |
/// | class-average       | python   | stdin  | numeric_tolerance | 1          |
/// | digit-sum           | java     | stdin  | exact             | 1          |
/// | word-frequency      | cpp      | stdin  | unordered_lines   | 2          |
/// | fibonacci           | rust     | stdin  | exact             | 2          |
/// | merge-two-files     | go       | files  | file_diff         | 2          |
/// | signal-smoothing    | c        | stdin  | custom_evaluator  | 3          |
/// | box-blur            | python   | files  | custom_evaluator  | 3          |
pub const STATEMENTS: &[SeedStatement] = &[
    // ------------------------------------------------------------ 1. hello
    SeedStatement {
        slug: "hello-prepass",
        title: "Hello, Prepass!",
        language: Language::Python,
        io_mode: IoMode::Stdin,
        difficulty: 1,
        tags: &["beginner", "strings"],
        statement_md: r##"Read a single line — a name — and greet it.

## Input

One line: a name (any text except a newline).

## Output

One line: `Hello, <name>!`

For example, the input `World` produces `Hello, World!` — the example
subtask below shows exactly that.

Print exactly one line. The judge compares your output line by line
(trailing whitespace is ignored), so print nothing else."##,
        reference_solutions: &[(Language::Python, r#"print("Hello, " + input() + "!")"#)],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: Some("World\n"),
                input_files: None,
                expected_output: Some("Hello, World!\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("Prepass\n"),
                input_files: None,
                expected_output: Some("Hello, Prepass!\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("Curated content\n"),
                input_files: None,
                expected_output: Some("Hello, Curated content!\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
        ],
    },
    // ------------------------------------------------------------ 2. average
    SeedStatement {
        slug: "class-average",
        title: "Class Average",
        language: Language::Python,
        io_mode: IoMode::Stdin,
        difficulty: 1,
        tags: &["beginner", "math"],
        statement_md: r##"Compute the arithmetic mean of a list of numbers.

## Input

- The first line: an integer `N` (1 ≤ N ≤ 1000).
- The next `N` lines: one real number per line.

## Output

One line: the mean of the `N` numbers, with six decimal places.

## Scoring

This statement is graded with **numeric tolerance**: every
whitespace-separated token you print is compared against the expected
value, and a token passes when it is within `0.0001` of it. Print
exactly one number — extra tokens cannot match and will cost you the
subtask."##,
        reference_solutions: &[(
            Language::Python,
            r#"import sys

data = sys.stdin.read().split()
n = int(data[0])
values = [float(token) for token in data[1 : 1 + n]]
print(f"{sum(values) / n:.6f}")"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: Some("3\n1.5\n2.5\n4.0\n"),
                input_files: None,
                expected_output: Some("2.666667\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::NumericTolerance,
                tolerance: Some(0.0001),
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("4\n10\n20\n30\n40\n"),
                input_files: None,
                expected_output: Some("25.000000\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::NumericTolerance,
                tolerance: Some(0.0001),
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("1\n7.25\n"),
                input_files: None,
                expected_output: Some("7.250000\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::NumericTolerance,
                tolerance: Some(0.0001),
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("5\n-3.5\n2\n0.25\n10\n-0.75\n"),
                input_files: None,
                expected_output: Some("1.600000\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::NumericTolerance,
                tolerance: Some(0.0001),
                evaluator_source: None,
            },
        ],
    },
    // ------------------------------------------------------------ 3. digit sum (java)
    SeedStatement {
        slug: "digit-sum",
        title: "Digit Sum",
        language: Language::Java,
        io_mode: IoMode::Stdin,
        difficulty: 1,
        tags: &["beginner", "math"],
        statement_md: r##"Sum the decimal digits of a positive integer.

## Input

One line: an integer `N` with 1 ≤ N ≤ 10^9.

## Output

One line: the sum of the digits of `N` — for example, `12345` produces
`15` (1 + 2 + 3 + 4 + 5).

Print exactly one line containing one integer."##,
        reference_solutions: &[(
            Language::Java,
            r#"import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;

public class Main {
    public static void main(String[] args) throws IOException {
        BufferedReader reader =
                new BufferedReader(new InputStreamReader(System.in));
        long n = Long.parseLong(reader.readLine().trim());
        long sum = 0;
        while (n > 0) {
            sum += n % 10;
            n /= 10;
        }
        System.out.println(sum);
    }
}"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: Some("12345\n"),
                input_files: None,
                expected_output: Some("15\n"),
                expected_files: None,
                time_target_ms: 1500,
                time_limit_ms: 4000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("7\n"),
                input_files: None,
                expected_output: Some("7\n"),
                expected_files: None,
                time_target_ms: 1500,
                time_limit_ms: 4000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("999999999\n"),
                input_files: None,
                expected_output: Some("81\n"),
                expected_files: None,
                time_target_ms: 1500,
                time_limit_ms: 4000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("1000000000\n"),
                input_files: None,
                expected_output: Some("1\n"),
                expected_files: None,
                time_target_ms: 1500,
                time_limit_ms: 4000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
        ],
    },
    // ------------------------------------------------------------ 4. word frequency (cpp)
    SeedStatement {
        slug: "word-frequency",
        title: "Word Frequency",
        language: Language::Cpp,
        io_mode: IoMode::Stdin,
        difficulty: 2,
        tags: &["strings", "maps"],
        statement_md: r##"Count how often each word appears and print one line per distinct word.

## Input

Words separated by whitespace (spaces, newlines, tabs) until the end of
input. At least one word is guaranteed.

## Output

One line per DISTINCT word: `<word> <count>` — the word and the number
of times it appeared, separated by a single space.

## Scoring

**Line order does not matter** — this statement is graded with
*unordered lines* comparison: your lines and the expected lines are
sorted before they are compared, so print the words in whatever order
is convenient for you (the example shows one valid order).

Words are compared exactly: `Apple` and `apple` are different words."##,
        reference_solutions: &[(
            Language::Cpp,
            r#"#include <iostream>
#include <map>
#include <string>

int main() {
    std::ios::sync_with_stdio(false);
    std::map<std::string, int> counts;
    std::string word;
    while (std::cin >> word) {
        counts[word]++;
    }
    for (const auto& [w, count] : counts) {
        std::cout << w << ' ' << count << '\n';
    }
    return 0;
}"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: Some("apple\nbanana\napple\ncherry\nbanana\napple\n"),
                input_files: None,
                expected_output: Some("apple 3\nbanana 2\ncherry 1\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::UnorderedLines,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("solo\nsolo\nsolo\nsolo\nsolo\n"),
                input_files: None,
                expected_output: Some("solo 5\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::UnorderedLines,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some(
                    "one two three\none two three\none two three\none two three\n\
                     one two three\none two\n",
                ),
                input_files: None,
                expected_output: Some("one 6\nthree 5\ntwo 6\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::UnorderedLines,
                tolerance: None,
                evaluator_source: None,
            },
        ],
    },
    // ------------------------------------------------------------ 5. fibonacci (rust)
    SeedStatement {
        slug: "fibonacci",
        title: "Fibonacci Number",
        language: Language::Rust,
        io_mode: IoMode::Stdin,
        difficulty: 2,
        tags: &["math", "dynamic-programming"],
        statement_md: r##"Print the n-th Fibonacci number.

## Input

One line: an integer `n` with 0 ≤ n ≤ 90, using the indexing
F(0) = 0, F(1) = 1 and F(k) = F(k-1) + F(k-2).

## Output

One line: F(n).

## Notes

F(90) = 2880067194370816120 — the largest value fits in a 64-bit
unsigned integer, but an iterative loop (or memoization) is the safe
path: naive recursion recomputes the same values exponentially many
times and will time out on the larger subtasks."##,
        reference_solutions: &[(
            Language::Rust,
            r#"use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let n: u32 = input.trim().parse().unwrap();
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..n {
        let next = a + b;
        a = b;
        b = next;
    }
    println!("{a}");
}"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: Some("10\n"),
                input_files: None,
                expected_output: Some("55\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("0\n"),
                input_files: None,
                expected_output: Some("0\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("1\n"),
                input_files: None,
                expected_output: Some("1\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("90\n"),
                input_files: None,
                expected_output: Some("2880067194370816120\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::Exact,
                tolerance: None,
                evaluator_source: None,
            },
        ],
    },
    // ------------------------------------------------------------ 6. merge two files (go, files mode)
    SeedStatement {
        slug: "merge-two-files",
        title: "Merge Two Files",
        language: Language::Go,
        io_mode: IoMode::Files,
        difficulty: 2,
        tags: &["files", "strings"],
        statement_md: r##"Combine two text files into one.

## The file layout

This statement runs in **files mode** — your program reads and writes
FILES instead of stdin/stdout:

- `input/a.txt` and `input/b.txt` — the two input files, already staged
  in your working directory;
- `output/merged.txt` — the file you must produce.

## Task

Write `output/merged.txt` containing the exact contents of
`input/a.txt` followed by the exact contents of `input/b.txt` — a
plain concatenation: no separator, no reformatting, nothing added or
removed.

The judge compares the produced file byte for byte (line endings
normalized), so copy the input contents verbatim."##,
        reference_solutions: &[(
            Language::Go,
            r#"package main

import (
	"log"
	"os"
)

func main() {
	a, err := os.ReadFile("input/a.txt")
	if err != nil {
		log.Fatal(err)
	}
	b, err := os.ReadFile("input/b.txt")
	if err != nil {
		log.Fatal(err)
	}
	if err := os.MkdirAll("output", 0o755); err != nil {
		log.Fatal(err)
	}
	if err := os.WriteFile("output/merged.txt", append(a, b...), 0o644); err != nil {
		log.Fatal(err)
	}
}"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: None,
                input_files: Some(&[("a.txt", "alpha\nbeta\n"), ("b.txt", "gamma\n")]),
                expected_output: None,
                expected_files: Some(&[("merged.txt", "alpha\nbeta\ngamma\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::FileDiff,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: None,
                input_files: Some(&[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "four\n")]),
                expected_output: None,
                expected_files: Some(&[("merged.txt", "one\ntwo\nthree\nfour\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::FileDiff,
                tolerance: None,
                evaluator_source: None,
            },
            SeedSubtask {
                is_example: false,
                input_text: None,
                input_files: Some(&[("a.txt", "x\n"), ("b.txt", "y\nz\n")]),
                expected_output: None,
                expected_files: Some(&[("merged.txt", "x\ny\nz\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::FileDiff,
                tolerance: None,
                evaluator_source: None,
            },
        ],
    },
    // ------------------------------------------------------------ 7. signal smoothing (c, custom evaluator)
    SeedStatement {
        slug: "signal-smoothing",
        title: "Signal Smoothing",
        language: Language::C,
        io_mode: IoMode::Stdin,
        difficulty: 3,
        tags: &["arrays", "numerical"],
        statement_md: r##"Smooth a series of measurements with a 3-point moving average.

## Input

- The first line: an integer `N` (1 ≤ N ≤ 1000).
- The next `N` lines: one measurement (real number) per line.

## Output

`N` lines: the smoothed series, one value per line. The smoothed value
at position `i` is the average of the measurements at positions `i-1`,
`i` and `i+1` THAT EXIST — the window is clipped at the edges, so the
first and last positions average their two available neighbours (and a
single-measurement series averages to itself).

## Scoring

This statement uses a **custom evaluator** with partial credit: every
line you print is compared against the expected value with a tolerance
of `0.001`, and each matching line earns its share of the subtask's
score. Print exactly `N` lines — one number per line, with at least
three decimal places."##,
        reference_solutions: &[(
            Language::C,
            r#"#include <stdio.h>

int main(void) {
    int n;
    if (scanf("%d", &n) != 1 || n < 1 || n > 1000) {
        return 1;
    }
    static double v[1000];
    for (int i = 0; i < n; i++) {
        if (scanf("%lf", &v[i]) != 1) {
            return 1;
        }
    }
    for (int i = 0; i < n; i++) {
        double sum = 0.0;
        int count = 0;
        for (int j = i - 1; j <= i + 1; j++) {
            if (j >= 0 && j < n) {
                sum += v[j];
                count++;
            }
        }
        printf("%.6f\n", sum / count);
    }
    return 0;
}"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: Some("4\n1\n2\n3\n4\n"),
                input_files: None,
                expected_output: Some("1.500000\n2.000000\n3.000000\n3.500000\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(SIGNAL_EVALUATOR),
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("6\n10\n20\n30\n40\n50\n60\n"),
                input_files: None,
                expected_output: Some(
                    "15.000000\n20.000000\n30.000000\n40.000000\n50.000000\n55.000000\n",
                ),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(SIGNAL_EVALUATOR),
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("1\n42\n"),
                input_files: None,
                expected_output: Some("42.000000\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(SIGNAL_EVALUATOR),
            },
            SeedSubtask {
                is_example: false,
                input_text: Some("2\n1\n2\n"),
                input_files: None,
                expected_output: Some("1.500000\n1.500000\n"),
                expected_files: None,
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 256,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(SIGNAL_EVALUATOR),
            },
        ],
    },
    // ------------------------------------------------------------ 8. box blur (python, files + custom evaluator)
    SeedStatement {
        slug: "box-blur",
        title: "Box Blur",
        language: Language::Python,
        io_mode: IoMode::Files,
        difficulty: 3,
        tags: &["files", "numerical"],
        statement_md: r##"Blur a grid with a 3×3 box filter.

## The file layout

This statement runs in **files mode**:

- `input/grid.txt` — the grid to blur. First line: `R C` (rows,
  columns). The next `R` lines: `C` integers per line, separated by
  whitespace.
- `output/grid.txt` — the file you must produce: the blurred grid as
  `R` lines × `C` values per line, separated by single spaces.

## Task

Replace every cell with the average of its 3×3 neighbourhood — the
window is clipped at the edges (corner cells average their four
available neighbours, edge cells their six, and a 1×1 grid averages to
itself).

## Scoring

A **custom evaluator** grades the grid cell by cell with a tolerance of
`0.05` — every cell within tolerance earns its share of the subtask's
score (partial credit). One or more decimal places are enough (`4.5`,
`42.0`)."##,
        reference_solutions: &[(
            Language::Python,
            r#"def main():
    with open("input/grid.txt") as f:
        data = f.read().split()
    pos = 0
    rows = int(data[pos]); pos += 1
    cols = int(data[pos]); pos += 1
    grid = []
    for _ in range(rows):
        row = []
        for _ in range(cols):
            row.append(float(data[pos])); pos += 1
        grid.append(row)
    out_lines = []
    for i in range(rows):
        cells = []
        for j in range(cols):
            total = 0.0
            count = 0
            for di in (-1, 0, 1):
                for dj in (-1, 0, 1):
                    ni, nj = i + di, j + dj
                    if 0 <= ni < rows and 0 <= nj < cols:
                        total += grid[ni][nj]
                        count += 1
            cells.append(f"{total / count:.1f}")
        out_lines.append(" ".join(cells))
    with open("output/grid.txt", "w") as f:
        f.write("\n".join(out_lines) + "\n")


main()"#,
        )],
        subtasks: &[
            SeedSubtask {
                is_example: true,
                input_text: None,
                input_files: Some(&[("grid.txt", "3 3\n1 2 3\n4 5 6\n7 8 9\n")]),
                expected_output: None,
                expected_files: Some(&[("grid.txt", "3.0 3.5 4.0\n4.5 5.0 5.5\n6.0 6.5 7.0\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(BLUR_EVALUATOR),
            },
            SeedSubtask {
                is_example: false,
                input_text: None,
                input_files: Some(&[("grid.txt", "1 1\n42\n")]),
                expected_output: None,
                expected_files: Some(&[("grid.txt", "42.0\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(BLUR_EVALUATOR),
            },
            SeedSubtask {
                is_example: false,
                input_text: None,
                input_files: Some(&[("grid.txt", "2 3\n1 0 1\n0 1 0\n")]),
                expected_output: None,
                expected_files: Some(&[("grid.txt", "0.5 0.5 0.5\n0.5 0.5 0.5\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(BLUR_EVALUATOR),
            },
            SeedSubtask {
                is_example: false,
                input_text: None,
                input_files: Some(&[("grid.txt", "4 2\n1 2\n3 4\n5 6\n7 8\n")]),
                expected_output: None,
                expected_files: Some(&[("grid.txt", "2.5 2.5\n3.5 3.5\n5.5 5.5\n6.5 6.5\n")]),
                time_target_ms: 500,
                time_limit_ms: 2000,
                memory_limit_mb: 128,
                comparison: ComparisonType::CustomEvaluator,
                tolerance: None,
                evaluator_source: Some(BLUR_EVALUATOR),
            },
        ],
    },
];

/// The signal-smoothing evaluator (stdin mode): per-token numeric closeness
/// with partial credit — the docs/EVALUATORS.md template-2 shape, adapted to
/// the statement's 0.001 tolerance. Robust by design: unparseable tokens
/// simply never match (a legitimate low score, never an evaluator crash).
const SIGNAL_EVALUATOR: &str = r#"import json
import sys

TOLERANCE = 1e-3


def tokens(path):
    try:
        with open(path) as f:
            return f.read().split()
    except OSError:
        return []


def value(token):
    try:
        return float(token)
    except ValueError:
        return None


actual = tokens(sys.argv[1] + "/output.txt")
expected = tokens(sys.argv[2] + "/output.txt")

if not expected:
    print(json.dumps({"score": 1.0 if not actual else 0.0,
                      "reason": "no expected tokens"}))
    sys.exit(0)

matched = 0
for a, e in zip(actual, expected):
    av, ev = value(a), value(e)
    if av is not None and ev is not None and abs(av - ev) <= TOLERANCE:
        matched += 1
score = matched / max(len(actual), len(expected))
print(json.dumps({"score": score,
                  "reason": f"{matched}/{max(len(actual), len(expected))} tokens within {TOLERANCE}"}))"#;

/// The box-blur evaluator (files mode): per-cell numeric closeness with
/// partial credit — walks the produced grid (flat cell comparison, so any
/// whitespace layout grades). Unparseable output grades zero (a legitimate
/// low score), never crashes the evaluator.
const BLUR_EVALUATOR: &str = r#"import json
import sys

TOLERANCE = 0.05


def read_cells(path):
    try:
        with open(path) as f:
            return [float(t) for line in f.read().splitlines() for t in line.split()]
    except (OSError, ValueError):
        return None


actual = read_cells(sys.argv[1] + "/grid.txt")
expected = read_cells(sys.argv[2] + "/grid.txt")

if expected is None:
    print(json.dumps({"score": 0.0, "reason": "no expected grid"}))
    sys.exit(0)
if actual is None:
    print(json.dumps({"score": 0.0, "reason": "output grid missing or not numeric"}))
    sys.exit(0)

if len(actual) != len(expected):
    print(json.dumps({"score": 0.0,
                      "reason": f"grid has {len(actual)} cells, expected {len(expected)}"}))
    sys.exit(0)

matched = sum(1 for a, e in zip(actual, expected) if abs(a - e) <= TOLERANCE)
score = matched / len(expected)
print(json.dumps({"score": score,
                  "reason": f"{matched}/{len(expected)} cells within {TOLERANCE}"}))"#;

// ---------------------------------------------------------------- engine

fn file_entries(files: &[(&'static str, &'static str)]) -> Vec<FileEntry> {
    files
        .iter()
        .map(|(path, content)| FileEntry {
            path: (*path).to_string(),
            content_b64: BASE64.encode(content),
        })
        .collect()
}

/// Build the authoring request for one definition — the SAME request shape
/// the authoring API accepts, so `validate_statement` checks exactly what
/// the publish gate will later see.
fn build_request(def: &SeedStatement) -> CreateStatementRequest {
    let subtasks = def
        .subtasks
        .iter()
        .map(|s| SubtaskInput {
            is_example: s.is_example,
            weight: Some(1.0),
            io_mode: None,
            input_text: s.input_text.map(|t| t.to_string()),
            input_files: s.input_files.map(file_entries),
            expected_output: s.expected_output.map(|t| t.to_string()),
            expected_files: s.expected_files.map(file_entries),
            time_target_ms: s.time_target_ms,
            time_limit_ms: s.time_limit_ms,
            memory_limit_mb: s.memory_limit_mb,
            comparison: s.comparison,
            tolerance: s.tolerance,
            evaluator_source: s.evaluator_source.map(|e| e.to_string()),
            evaluator_args: None,
        })
        .collect();
    CreateStatementRequest {
        slug: Some(def.slug.to_string()),
        title: def.title.to_string(),
        statement_md: def.statement_md.to_string(),
        language: def.language,
        io_mode: def.io_mode,
        reference_solutions: Some(
            def.reference_solutions
                .iter()
                .map(|(language, source)| ReferenceSolution {
                    language: *language,
                    source: (*source).to_string(),
                })
                .collect(),
        ),
        generator_source: None,
        generator_args: None,
        tags: Some(def.tags.iter().map(|t| (*t).to_string()).collect()),
        difficulty: Some(def.difficulty),
        subtasks,
    }
}

/// Run the quality lint over the VALIDATED shape (the same pure engine the
/// publish gate's stored-statement lint uses — the rows are inserted exactly
/// as validated, so a clean pre-insert lint means a clean publish gate).
/// Returns the non-blocking warnings; error-severity findings become an
/// `InvalidStatement` error (a content bug fails LOUDLY here, never as a
/// statement that refuses to publish later).
fn lint_validated(
    validated: &validation::ValidatedStatement,
    harness_memory_max_mb: i64,
) -> Result<Vec<String>, SeedContentError> {
    let lint_subtasks: Vec<LintSubtask> = validated
        .subtasks
        .iter()
        .map(|s| LintSubtask {
            position: s.position,
            is_example: s.is_example,
            weight: s.weight,
            io_mode: s.io_mode,
            input_text: s.input_text.clone(),
            input_files: s.input_files.clone(),
            expected_output: s.expected_output.clone(),
            expected_files: s.expected_files.clone(),
            time_target_ms: s.time_target_ms,
            time_limit_ms: s.time_limit_ms,
            memory_limit_mb: s.memory_limit_mb,
            comparison: s.comparison,
        })
        .collect();
    // duplicate_title is resolved by the caller (a DB query) — the engine
    // check here would only ever fire for a title clash the caller already
    // skipped, so it stays false (documented in lint.rs: caller-resolved).
    let input = LintInput {
        title: &validated.title,
        statement_md: &validated.statement_md,
        language: validated.language,
        io_mode: validated.io_mode,
        reference_solutions: &validated.reference_solutions,
        subtasks: &lint_subtasks,
        harness_memory_max_mb,
        duplicate_title: false,
    };
    let findings = lint_statement(&input);
    let errors: Vec<String> = findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Error)
        .map(|f| format!("{}: {}", f.code, f.message))
        .collect();
    if !errors.is_empty() {
        return Err(SeedContentError::InvalidStatement {
            slug: validated.slug.clone().unwrap_or_default(),
            message: errors.join("; "),
        });
    }
    Ok(findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Warning)
        .map(|f| format!("{}: {}", f.code, f.message))
        .collect())
}

/// Insert one statement + its subtasks + the Phase 19 revision-1 baseline +
/// the Phase 28 tag links — ONE transaction, mirroring the authoring API's
/// create path (the same INSERT shapes as handlers/statements.rs, with the
/// seed's curated/approved/published classification).
async fn insert_statement(
    pool: &sqlx::PgPool,
    def: &SeedStatement,
    admin_id: Uuid,
    validated: &validation::ValidatedStatement,
) -> Result<Uuid, SeedContentError> {
    let reference_solutions = serde_json::to_value(&validated.reference_solutions)?;
    let mut tx = pool.begin().await?;

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, \
         category, curation_status, status, author_id, reference_solutions, \
         generator_source, generator_args, difficulty) \
         VALUES ($1, $2, $3, $4, $5, 'curated', 'approved', 'published', $6, $7, \
         NULL, NULL, $8) \
         RETURNING id",
    )
    .bind(def.slug)
    .bind(&validated.title)
    .bind(&validated.statement_md)
    .bind(validated.language)
    .bind(validated.io_mode)
    .bind(admin_id)
    .bind(&reference_solutions)
    .bind(validated.difficulty)
    .fetch_one(&mut *tx)
    .await?;

    for sub in &validated.subtasks {
        insert_subtask(&mut tx, id, sub).await?;
    }

    // Phase 28 tag links — the SAME assign-or-create resolution the
    // authoring API uses (case-insensitive match, missing tags created).
    if !validated.tag_names.is_empty() {
        let tag_ids = tags::resolve_tag_ids(&mut tx, &validated.tag_names).await?;
        tags::set_statement_tags(&mut tx, id, &tag_ids).await?;
    }

    // Phase 19: the creation baseline (revision 1) — the same snapshot the
    // authoring API writes, so seeded statements are fully diffable/editable
    // through the normal revision machinery.
    let snapshot = RevisionSnapshot {
        title: validated.title.clone(),
        statement_md: validated.statement_md.clone(),
        language: validated.language,
        io_mode: validated.io_mode,
        reference_solutions: validated.reference_solutions.clone(),
        subtasks: validated.subtasks.iter().map(revision_subtask).collect(),
    };
    let snapshot_json = serde_json::to_value(&snapshot)?;
    sqlx::query(
        "INSERT INTO statement_revisions (statement_id, revision_no, author_id, snapshot) \
         VALUES ($1, \
                 COALESCE((SELECT MAX(revision_no) FROM statement_revisions \
                           WHERE statement_id = $1), 0) + 1, \
                 $2, $3)",
    )
    .bind(id)
    .bind(admin_id)
    .bind(snapshot_json)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(id)
}

fn revision_subtask(s: &NormalizedSubtask) -> RevisionSubtask {
    RevisionSubtask {
        position: s.position,
        is_example: s.is_example,
        weight: s.weight,
        io_mode: s.io_mode,
        input_text: s.input_text.clone(),
        input_files: s.input_files.clone(),
        expected_output: s.expected_output.clone(),
        expected_files: s.expected_files.clone(),
        time_target_ms: s.time_target_ms,
        time_limit_ms: s.time_limit_ms,
        memory_limit_mb: s.memory_limit_mb,
        comparison: s.comparison,
        tolerance: s.tolerance,
        evaluator_source: s.evaluator_source.clone(),
        evaluator_args: s.evaluator_args.clone(),
    }
}

/// The subtask INSERT — byte-for-byte the authoring API's shape
/// (handlers/statements.rs `insert_subtask`), `is_current = TRUE` explicit.
async fn insert_subtask(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement_id: Uuid,
    sub: &NormalizedSubtask,
) -> Result<(), SeedContentError> {
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, \
         io_mode, input_text, input_files, expected_output, expected_files, \
         time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance, \
         evaluator_source, evaluator_args, is_current) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
         $16, $17, TRUE)",
    )
    .bind(statement_id)
    .bind(sub.position)
    .bind(sub.weight)
    .bind(sub.is_example)
    .bind(!sub.is_example)
    .bind(sub.io_mode)
    .bind(&sub.input_text)
    .bind(
        sub.input_files
            .as_ref()
            .map(|f| serde_json::to_value(f).expect("file entries serialize")),
    )
    .bind(&sub.expected_output)
    .bind(
        sub.expected_files
            .as_ref()
            .map(|f| serde_json::to_value(f).expect("file entries serialize")),
    )
    .bind(sub.time_target_ms)
    .bind(sub.time_limit_ms)
    .bind(sub.memory_limit_mb)
    .bind(sub.comparison)
    .bind(sub.tolerance)
    .bind(&sub.evaluator_source)
    .bind(sub.evaluator_args.clone())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Seed the content. `admin_email` locates the author (the Phase 1 seed's
/// `SEED_ADMIN_EMAIL`); `harness_memory_max_mb` is the SAME ceiling the
/// authoring validation enforces (the deployment's `HARNESS_MEMORY_MAX_MB`).
pub async fn seed_content(
    pool: &sqlx::PgPool,
    admin_email: &str,
    harness_memory_max_mb: i64,
) -> Result<SeedReport, SeedContentError> {
    // 1. The admin author — the Phase 1 seed must have run first.
    let admin_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(admin_email)
        .fetch_optional(pool)
        .await?;
    let admin_id = admin_id.ok_or_else(|| SeedContentError::AdminNotFound {
        email: admin_email.to_string(),
    })?;

    // 2. The statements — skip-if-exists by slug (the documented mechanism).
    let mut outcomes = Vec::with_capacity(STATEMENTS.len());
    let mut seeded_ids: Vec<Uuid> = Vec::with_capacity(STATEMENTS.len());
    for def in STATEMENTS {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM statements WHERE slug = $1)")
                .bind(def.slug)
                .fetch_one(pool)
                .await?;
        if exists {
            // Already seeded (or the slug is taken) — leave it alone. The
            // collection still references it by slug below.
            outcomes.push(StatementOutcome {
                slug: def.slug,
                kind: StatementOutcomeKind::AlreadySeeded,
                warnings: Vec::new(),
            });
            let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
                .bind(def.slug)
                .fetch_one(pool)
                .await?;
            seeded_ids.push(id);
            continue;
        }

        // The authoring validation — the SAME rules the API enforces (a
        // content bug fails here, loudly, before any row exists).
        let request = build_request(def);
        let validated =
            validation::validate_statement(&request, harness_memory_max_mb).map_err(|e| {
                SeedContentError::InvalidStatement {
                    slug: def.slug.to_string(),
                    message: e.to_string(),
                }
            })?;

        // The duplicate-title condition (the Phase 20 lint's DB-dependent
        // rule): the slug is free but another statement owns the title —
        // publishing would be blocked anyway, so skip with a warning instead
        // of failing the whole seed over an environment condition.
        let title_taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM statements WHERE lower(title) = lower($1))",
        )
        .bind(&validated.title)
        .fetch_one(pool)
        .await?;
        if title_taken {
            outcomes.push(StatementOutcome {
                slug: def.slug,
                kind: StatementOutcomeKind::TitleTaken,
                warnings: Vec::new(),
            });
            continue;
        }

        // The quality lint — the publish gate's engine, run pre-insert.
        let warnings = lint_validated(&validated, harness_memory_max_mb)?;

        let id = insert_statement(pool, def, admin_id, &validated).await?;
        seeded_ids.push(id);
        outcomes.push(StatementOutcome {
            slug: def.slug,
            kind: StatementOutcomeKind::Inserted,
            warnings,
        });
    }

    // 3. The official Starter pack collection (skip-if-exists by slug;
    //    items topped up idempotently — ON CONFLICT DO NOTHING).
    let collection_id: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM collections WHERE slug = $1")
            .bind(COLLECTION_SLUG)
            .fetch_optional(pool)
            .await?;
    let (collection_id, created) = match collection_id {
        Some(id) => (id, false),
        None => {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO collections (owner_id, title, slug, description, visibility, is_official) \
                 VALUES ($1, $2, $3, $4, $5, TRUE) \
                 RETURNING id",
            )
            .bind(admin_id)
            .bind(COLLECTION_TITLE)
            .bind(COLLECTION_SLUG)
            .bind(COLLECTION_DESCRIPTION)
            .bind(CollectionVisibility::Public)
            .fetch_one(pool)
            .await?;
            (id, true)
        }
    };

    // The items: every statement that exists after this run (inserted or
    // pre-existing), appended in definition order. ON CONFLICT DO NOTHING —
    // existing items are never duplicated (the gaps-allowed position shape:
    // append = MAX(position) + 1, the API's own append semantics).
    let mut items_added = 0usize;
    for id in &seeded_ids {
        let inserted = sqlx::query(
            "INSERT INTO collection_items (collection_id, statement_id, position) \
             SELECT $1, $2, COALESCE((SELECT MAX(position) + 1 FROM collection_items \
                                      WHERE collection_id = $1), 0) \
             ON CONFLICT (collection_id, statement_id) DO NOTHING",
        )
        .bind(collection_id)
        .bind(id)
        .execute(pool)
        .await?;
        if inserted.rows_affected() > 0 {
            items_added += 1;
        }
    }
    let items_total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM collection_items WHERE collection_id = $1")
            .bind(collection_id)
            .fetch_one(pool)
            .await?;

    Ok(SeedReport {
        admin_id,
        statements: outcomes,
        collection: CollectionOutcome {
            slug: COLLECTION_SLUG,
            created,
            items_added,
            items_total: items_total as usize,
        },
    })
}
