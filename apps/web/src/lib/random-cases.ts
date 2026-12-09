// Random-case builder (Phase 23) — the purely CLIENT-SIDE lightweight form
// helper: generates N random small inputs within author-specified bounds and
// adds them as candidate subtask rows (input only — expected outputs stay
// empty for the author; pair them with the generator/reference solutions or
// fill them in by hand). No sandbox, no network — documented in
// docs/TEST-TOOLING.md §"Random-case builder".
//
// Shape: each case's input is `valuesPerCase` space-separated integers
// within [min, max] on ONE line (the most common small-input shape — "two
// integers", "N integers", ...). Deterministic seeding is deliberately NOT
// offered: Math.random is fine for a draft aid (the generator is the
// reproducible path).
//
// Pure function — vitest-tested (random-cases.test.ts).

export interface RandomCaseBounds {
  /** Inclusive lower bound. */
  min: number;
  /** Inclusive upper bound. */
  max: number;
  /** How many integers per case (>= 1). */
  valuesPerCase: number;
  /** How many cases to generate (>= 1). */
  count: number;
}

/** Client-side sanity caps (the form's inputs mirror them; the server
 *  remains authoritative on what the rows become). */
export const RANDOM_CASE_MAX_COUNT = 50;
export const RANDOM_CASE_MAX_VALUES = 50;

/**
 * Generate `count` random cases. Each case's input is one line of
 * `valuesPerCase` space-separated integers within [min, max]. Invalid
 * bounds (min > max, non-finite, non-integer counts) yield an empty array —
 * the caller validates first and shows a message.
 */
export function generateRandomCases(bounds: RandomCaseBounds): string[] {
  const { min, max, valuesPerCase, count } = bounds;
  if (
    !Number.isFinite(min) ||
    !Number.isFinite(max) ||
    min > max ||
    !Number.isInteger(valuesPerCase) ||
    valuesPerCase < 1 ||
    valuesPerCase > RANDOM_CASE_MAX_VALUES ||
    !Number.isInteger(count) ||
    count < 1 ||
    count > RANDOM_CASE_MAX_COUNT
  ) {
    return [];
  }
  const span = max - min;
  const inputs: string[] = [];
  for (let i = 0; i < count; i++) {
    const values: number[] = [];
    for (let v = 0; v < valuesPerCase; v++) {
      values.push(min + Math.floor(Math.random() * (span + 1)));
    }
    inputs.push(values.join(' '));
  }
  return inputs;
}