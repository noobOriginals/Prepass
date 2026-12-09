// Phase 28 — TagInput contract tests.
//
// The control StatementForm (authoring) AND the curation review page (the
// curator's approve override) drive. Pins:
//
//   * the selected tags render as chips (the bind:selected propagation —
//     the silent-data-loss failure mode the FileRowsEditor fixture pins
//     for the subtask rows: the child MUST reassign its bindable prop);
//   * suggestions come from `available` (the /api/tags vocabulary),
//     filtered by the draft; clicking one adds the tag WITH its slug;
//   * free-text CREATE: a draft that matches no existing tag offers a
//     "Create …" option; Enter adds it (no slug — the API generates it);
//   * removal via the chip's remove button;
//   * the caps: the per-statement max disables the entry + the 50-char
//     name bound errors instead of adding (client mirrors of the API);
//   * case-insensitive dedup: a variant of an existing selection is not
//     added (the API's create rule mirrored).
//
// Mounted under jsdom via Svelte 5's `mount()` through
// TagInput.test-fixture.svelte (the FileRowsEditor pattern).
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import Fixture from './TagInput.test-fixture.svelte';

type FixtureInstance = {
  getSelected(): { name: string; slug?: string }[];
  seed(tags: { name: string; slug?: string }[]): void;
};

let mounted: unknown = null;
let instance: FixtureInstance | null = null;

async function mountFixture(): Promise<HTMLElement> {
  const target = document.createElement('div');
  document.body.append(target);
  mounted = mount(Fixture, { target });
  instance = mounted as FixtureInstance;
  await tick();
  return target;
}

function chips(target: HTMLElement): HTMLElement[] {
  return Array.from(target.querySelectorAll('.chip'));
}

function chipNames(target: HTMLElement): string[] {
  return chips(target).map((c) => c.querySelector('.pp-badge')?.textContent?.trim() ?? '');
}

function entry(target: HTMLElement): HTMLInputElement {
  const input = target.querySelector('input[type="text"]');
  expect(input, 'tag entry input not found').toBeDefined();
  return input as HTMLInputElement;
}

/** Type into the entry the way a user does (input event — what Svelte's
 * bind:value listens for). */
async function typeEntry(target: HTMLElement, text: string): Promise<void> {
  const input = entry(target);
  input.value = text;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await tick();
}

function pressEnter(target: HTMLElement): void {
  entry(target).dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
}

function suggestions(target: HTMLElement): HTMLButtonElement[] {
  return Array.from(target.querySelectorAll('.suggestion')) as HTMLButtonElement[];
}

afterEach(() => {
  if (mounted !== null) {
    unmount(mounted as Parameters<typeof unmount>[0]);
    mounted = null;
  }
  instance = null;
  document.body.innerHTML = '';
});

describe('TagInput (Phase 28)', () => {
  it('renders the seeded selection as chips (parent-side state)', async () => {
    const target = await mountFixture();
    instance!.seed([
      { name: 'Graphs', slug: 'graphs' },
      { name: 'Fresh Idea' }
    ]);
    await tick();
    expect(chipNames(target)).toEqual(['Graphs', 'Fresh Idea']);
    // The chips carry the parent's names — the bind propagation works.
    expect(instance!.getSelected()).toHaveLength(2);
  });

  it('adds an existing tag from the suggestions (with its slug)', async () => {
    const target = await mountFixture();
    await typeEntry(target, 'sort');
    // The filtered suggestion list shows Sorting (and only it).
    const options = suggestions(target);
    expect(options).toHaveLength(1);
    expect(options[0].textContent).toContain('Sorting');
    options[0].click();
    await tick();
    expect(chipNames(target)).toEqual(['Sorting']);
    // The parent sees the slug too (the /tags/{slug} route key rides along).
    expect(instance!.getSelected()).toEqual([{ name: 'Sorting', slug: 'sorting' }]);
  });

  it('creates a free-text tag when the draft matches nothing existing', async () => {
    const target = await mountFixture();
    await typeEntry(target, 'Quantum Computing');
    // A "Create" option leads the list (the free-text creation affordance).
    const options = suggestions(target);
    expect(options[0].textContent).toContain('Create');
    expect(options[0].textContent).toContain('Quantum Computing');
    options[0].click();
    await tick();
    expect(chipNames(target)).toEqual(['Quantum Computing']);
    // No slug — the API generates it on create (the payload sends names).
    expect(instance!.getSelected()).toEqual([{ name: 'Quantum Computing' }]);
  });

  it('Enter adds the draft as a free-text tag', async () => {
    const target = await mountFixture();
    await typeEntry(target, 'Binary Search');
    pressEnter(target);
    await tick();
    expect(chipNames(target)).toEqual(['Binary Search']);
    expect(instance!.getSelected()).toEqual([{ name: 'Binary Search' }]);
  });

  it('removes a chip via its remove button (parent-side reassignment)', async () => {
    const target = await mountFixture();
    instance!.seed([
      { name: 'Graphs', slug: 'graphs' },
      { name: 'Sorting', slug: 'sorting' }
    ]);
    await tick();
    const removeButtons = Array.from(
      target.querySelectorAll<HTMLButtonElement>('.chip-remove')
    );
    expect(removeButtons).toHaveLength(2);
    removeButtons[0].click();
    await tick();
    expect(chipNames(target)).toEqual(['Sorting']);
    expect(instance!.getSelected()).toEqual([{ name: 'Sorting', slug: 'sorting' }]);
  });

  it('dedups case-insensitively: a variant of an existing selection is not added', async () => {
    const target = await mountFixture();
    instance!.seed([{ name: 'Graphs', slug: 'graphs' }]);
    await tick();
    // Typing the lowercase variant offers no "Create" (it matches the
    // existing selection case-insensitively) — and Enter is a no-op.
    await typeEntry(target, 'graphs');
    const options = suggestions(target);
    expect(options.some((o) => o.textContent?.includes('Create'))).toBe(false);
    pressEnter(target);
    await tick();
    expect(chipNames(target)).toEqual(['Graphs']);
    expect(instance!.getSelected()).toEqual([{ name: 'Graphs', slug: 'graphs' }]);
  });

  it('enforces the 50-char name bound with an error (no add)', async () => {
    const target = await mountFixture();
    await typeEntry(target, 'x'.repeat(51));
    pressEnter(target);
    await tick();
    expect(chipNames(target)).toEqual([]);
    expect(target.querySelector('.error')?.textContent).toContain('50');
  });

  it('disables the entry at the per-statement cap', async () => {
    const target = await mountFixture();
    // The fixture's control uses the default max (10) — seed the cap.
    const full = Array.from({ length: 10 }, (_, i) => ({ name: `tag-${i}` }));
    instance!.seed(full);
    await tick();
    expect(entry(target).disabled).toBe(true);
    expect(entry(target).placeholder).toContain('limit');
    // Typing cannot sneak a tag past the cap.
    await typeEntry(target, 'sneaky');
    pressEnter(target);
    await tick();
    expect(instance!.getSelected()).toHaveLength(10);
  });
});