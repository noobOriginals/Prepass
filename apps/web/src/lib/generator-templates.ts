// Generator starter templates (Phase 23) — a small, documented set of
// starter TEST-GENERATOR programs the author can insert into the generator
// source field and adapt (docs/TEST-TOOLING.md §"Generator templates").
//
// Every template follows the generator contract: a PYTHON program that
// reads the seed from argv[1] and prints one subtask's stdin input to
// stdout (run in the sandbox, one run per seed — never on the host). The
// expected output is NOT part of the template: it is computed through the
// statement's reference solutions during generation (the author writes the
// reference solution that solves the template's task).
//
// Pure data — no logic to test beyond the contract comments; the templates
// are exercised for real by the worker generation tests + the e2e.

export interface GeneratorTemplate {
  id: string;
  label: string;
  description: string;
  source: string;
}

export const GENERATOR_TEMPLATES: GeneratorTemplate[] = [
  {
    id: 'a_plus_b',
    label: 'A + B sum',
    description:
      'Prints two random integers (1..1000) on one line. Pair it with a reference solution that reads the line and prints the sum.',
    source: `# A + B sum generator — prints two random integers on one line.
# Contract: argv[1] is the seed; stdout is the subtask's stdin input.
import random
import sys

seed = int(sys.argv[1])
random.seed(seed)

a = random.randint(1, 1000)
b = random.randint(1, 1000)
print(a, b)
`
  },
  {
    id: 'count_vowels',
    label: 'Count vowels',
    description:
      'Prints a random lowercase word. Pair it with a reference solution that prints the number of vowels in it.',
    source: `# Count-vowels generator — prints a random lowercase word.
# Contract: argv[1] is the seed; stdout is the subtask's stdin input.
import random
import string
import sys

seed = int(sys.argv[1])
random.seed(seed)

length = random.randint(3, 12)
word = ''.join(random.choices(string.ascii_lowercase, k=length))
print(word)
`
  },
  {
    id: 'max_of_n',
    label: 'Max of N',
    description:
      'Prints 8 random integers (-100..100) on one line. Pair it with a reference solution that prints the maximum.',
    source: `# Max-of-N generator — prints 8 random integers on one line.
# Contract: argv[1] is the seed; stdout is the subtask's stdin input.
import random
import sys

seed = int(sys.argv[1])
random.seed(seed)

numbers = [random.randint(-100, 100) for _ in range(8)]
print(' '.join(map(str, numbers)))
`
  }
];