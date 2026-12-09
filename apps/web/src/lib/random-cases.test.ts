// Phase 23 gate: the random-case builder (#lib/random-cases.ts) — the
// bounds/shape contract (one-line cases of space-separated integers within
// [min, max], the documented caps, invalid-bounds rejection).
import { describe, expect, it } from 'vitest';
import {
  generateRandomCases,
  RANDOM_CASE_MAX_COUNT,
  RANDOM_CASE_MAX_VALUES
} from '#lib/random-cases';

describe('generateRandomCases — bounds + shape', () => {
  it('generates the requested count of one-line cases', () => {
    const inputs = generateRandomCases({ min: 1, max: 10, valuesPerCase: 2, count: 5 });
    expect(inputs).toHaveLength(5);
    for (const input of inputs) {
      const values = input.split(' ').map(Number);
      expect(values).toHaveLength(2);
      for (const v of values) {
        expect(v).toBeGreaterThanOrEqual(1);
        expect(v).toBeLessThanOrEqual(10);
        expect(Number.isInteger(v)).toBe(true);
      }
      // One line — no newlines in a case.
      expect(input).not.toContain('\n');
    }
  });

  it('honors degenerate bounds (min == max, single value)', () => {
    const inputs = generateRandomCases({ min: 7, max: 7, valuesPerCase: 3, count: 2 });
    expect(inputs).toEqual(['7 7 7', '7 7 7']);
  });

  it('rejects invalid bounds with an empty array', () => {
    expect(generateRandomCases({ min: 10, max: 1, valuesPerCase: 1, count: 1 })).toEqual([]);
    expect(generateRandomCases({ min: 0, max: 1, valuesPerCase: 0, count: 1 })).toEqual([]);
    expect(generateRandomCases({ min: 0, max: 1, valuesPerCase: 1, count: 0 })).toEqual([]);
    expect(
      generateRandomCases({ min: 0, max: 1, valuesPerCase: 1, count: RANDOM_CASE_MAX_COUNT + 1 })
    ).toEqual([]);
    expect(
      generateRandomCases({ min: 0, max: 1, valuesPerCase: RANDOM_CASE_MAX_VALUES + 1, count: 1 })
    ).toEqual([]);
    expect(generateRandomCases({ min: NaN, max: 1, valuesPerCase: 1, count: 1 })).toEqual([]);
  });

  it('respects the documented caps', () => {
    expect(RANDOM_CASE_MAX_COUNT).toBe(50);
    expect(RANDOM_CASE_MAX_VALUES).toBe(50);
    // The cap boundary itself is valid.
    expect(
      generateRandomCases({ min: 0, max: 1, valuesPerCase: RANDOM_CASE_MAX_VALUES, count: RANDOM_CASE_MAX_COUNT })
    ).toHaveLength(RANDOM_CASE_MAX_COUNT);
  });
});