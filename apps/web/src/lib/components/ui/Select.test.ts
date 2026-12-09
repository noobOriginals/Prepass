// Phase 22 review — the Select bind:value + onchange ORDERING contract.
//
// The browse page's language/sort filters (and the admin role editor) rely
// on Svelte's bind:value updating the bound $state BEFORE the caller's
// onchange handler runs: the handler reads the state synchronously and
// writes the URL from it (syncUrl). A reversed ordering would make the
// FIRST selection change silently no-op (the URL would be built from the
// stale state, so page.url would not change and the fetch effect would
// never re-run). The ordering is not documented in the kit, so this test
// pins it — a Svelte/kit compiler change that flips it fails here instead
// of silently breaking the browse filters.
//
// Mounted under jsdom via Svelte 5's `mount()` through
// Select.test-fixture.svelte (the FileRowsEditor/Modal test pattern).
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import Fixture from './Select.test-fixture.svelte';

type FixtureInstance = {
  getValue(): string;
  getSeenByHandler(): string | null;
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

function selectIn(target: HTMLElement): HTMLSelectElement {
  const select = target.querySelector('select');
  expect(select, 'select not found').toBeTruthy();
  return select as HTMLSelectElement;
}

/** Simulate a user selection: set the DOM value, fire the change event
 * (what a real <select> does — and what Playwright's selectOption does). */
function userSelects(select: HTMLSelectElement, value: string): void {
  select.value = value;
  select.dispatchEvent(new Event('change', { bubbles: true }));
}

afterEach(() => {
  if (mounted) {
    unmount(mounted as Parameters<typeof unmount>[0]);
    mounted = null;
    instance = null;
  }
  document.body.innerHTML = '';
});

describe('Select bind:value + onchange ordering', () => {
  it('the onchange handler sees the NEW bound value (not the stale one)', async () => {
    const target = await mountFixture();
    const select = selectIn(target);

    expect(instance?.getValue(), 'starts at the default').toBe('');
    expect(instance?.getSeenByHandler(), 'handler has not fired').toBeNull();

    userSelects(select, 'go');
    await tick();

    // The contract: by the time onchange ran, bind:value had ALREADY
    // updated the parent's state — the handler read 'go', not ''.
    expect(instance?.getSeenByHandler()).toBe('go');
    expect(instance?.getValue()).toBe('go');
  });

  it('a second selection also sees its new value (repeated changes)', async () => {
    const target = await mountFixture();
    const select = selectIn(target);

    userSelects(select, 'python');
    await tick();
    expect(instance?.getSeenByHandler()).toBe('python');

    userSelects(select, 'go');
    await tick();
    expect(instance?.getSeenByHandler()).toBe('go');
    expect(instance?.getValue()).toBe('go');
  });

  it('selecting the empty option ("all") propagates like any other', async () => {
    const target = await mountFixture();
    const select = selectIn(target);

    userSelects(select, 'python');
    await tick();
    userSelects(select, '');
    await tick();

    expect(instance?.getSeenByHandler()).toBe('');
    expect(instance?.getValue()).toBe('');
  });
});