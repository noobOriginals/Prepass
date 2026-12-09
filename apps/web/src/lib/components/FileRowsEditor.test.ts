// Phase 21 review — FileRowsEditor bind:rows propagation.
//
// Pins the contract StatementForm depends on: the child REASSIGNS its
// bindable `rows` prop on add/remove (`rows = [...rows, row]` /
// `rows = rows.filter(...)`) and the row inputs bind:value into row
// objects — every one of those writes must land on the PARENT's deep
// $state, because StatementForm.buildPayload() serializes the parent's
// `sub.input_files` / `sub.expected_files` (a broken propagation would be
// silent data loss on save: the form shows the rows, the payload drops
// them). Mounted under jsdom via Svelte 5's `mount()` through
// FileRowsEditor.test-fixture.svelte (same pattern as the Modal tests);
// the fixture exposes the parent's live state via exported accessors.
//
// The end-to-end counterpart is apps/e2e/tests/files-mode.spec.ts (author
// → publish → judged 100% through the real UI); its add/remove exercise is
// NET ZERO, so it cannot catch a lost reassignment — this unit test does.
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { MAX_FILES_PER_SIDE } from '#lib/lint';
import Fixture from './FileRowsEditor.test-fixture.svelte';

type FixtureInstance = {
  getRows(): { path: string; content: string }[];
  seedEmptyRows(n: number): void;
};

let mounted: unknown = null;
let instance: FixtureInstance | null = null;

async function mountFixture(): Promise<HTMLElement> {
  const target = document.createElement('div');
  document.body.append(target);
  mounted = mount(Fixture, { target });
  instance = mounted as FixtureInstance;
  await tick(); // let mount-time effects run
  return target;
}

function rowsInDom(target: HTMLElement): HTMLElement[] {
  return Array.from(target.querySelectorAll('.file-row'));
}

function addButton(target: HTMLElement): HTMLButtonElement {
  const button = Array.from(target.querySelectorAll('button')).find(
    (b) => b.textContent?.trim() === '+ Add file'
  );
  expect(button, 'add button not found').toBeDefined();
  return button as HTMLButtonElement;
}

/** Type into a row's Path/Content fields the way a user does (input event
 *  — what Svelte's bind:value listens for). */
async function typeRow(
  target: HTMLElement,
  rowIndex: number,
  path: string,
  content: string
): Promise<void> {
  const row = rowsInDom(target)[rowIndex];
  expect(row, `row ${rowIndex} not found`).toBeDefined();
  const pathInput = row.querySelector<HTMLInputElement>('.file-row-path input');
  const contentArea = row.querySelector<HTMLTextAreaElement>('textarea');
  expect(pathInput, `row ${rowIndex} path input not found`).toBeDefined();
  expect(contentArea, `row ${rowIndex} content textarea not found`).toBeDefined();
  if (pathInput) {
    pathInput.value = path;
    pathInput.dispatchEvent(new Event('input', { bubbles: true }));
  }
  if (contentArea) {
    contentArea.value = content;
    contentArea.dispatchEvent(new Event('input', { bubbles: true }));
  }
  await tick();
}

afterEach(() => {
  if (mounted !== null) {
    unmount(mounted as Parameters<typeof unmount>[0]);
    mounted = null;
  }
  instance = null;
  document.body.innerHTML = '';
});

describe('FileRowsEditor bind:rows — propagation to the parent state', () => {
  it('starts with the parent-provided rows rendered', async () => {
    const target = await mountFixture();
    expect(rowsInDom(target)).toHaveLength(1);
    expect(instance?.getRows()).toEqual([{ path: 'in.txt', content: 'hello' }]);
  });

  it('ADD reassigns the prop and the new row lands in the PARENT state', async () => {
    const target = await mountFixture();
    addButton(target).click();
    await tick();

    // DOM grew ...
    expect(rowsInDom(target)).toHaveLength(2);
    // ... and the PARENT's state did (the reassignment propagated) —
    // buildPayload() reads exactly this state.
    const parentRows = instance?.getRows() ?? [];
    expect(parentRows).toHaveLength(2);
    expect(parentRows[1]).toEqual({ path: '', content: '' });
    // The original row is untouched.
    expect(parentRows[0]).toEqual({ path: 'in.txt', content: 'hello' });
  });

  it('typing into an ADDED row reaches the parent state (no silent data loss)', async () => {
    const target = await mountFixture();
    addButton(target).click();
    await tick();
    await typeRow(target, 1, 'in/second.txt', 'second content');

    const parentRows = instance?.getRows() ?? [];
    expect(parentRows).toHaveLength(2);
    expect(parentRows[1]).toEqual({
      path: 'in/second.txt',
      content: 'second content'
    });
  });

  it('typing into an EXISTING row reaches the parent state', async () => {
    const target = await mountFixture();
    await typeRow(target, 0, 'renamed.txt', 'new content');

    const parentRows = instance?.getRows() ?? [];
    expect(parentRows).toEqual([{ path: 'renamed.txt', content: 'new content' }]);
  });

  it('REMOVE reassigns the prop; remaining rows keep their content', async () => {
    const target = await mountFixture();
    await typeRow(target, 0, 'first.txt', 'first');
    addButton(target).click();
    await tick();
    await typeRow(target, 1, 'second.txt', 'second');

    // Remove the FIRST row (index 0) — the keyed-each index-shift path.
    const removeButtons = Array.from(
      rowsInDom(target)[0].querySelectorAll('button')
    ).filter((b) => b.textContent?.trim() === 'Remove');
    expect(removeButtons).toHaveLength(1);
    removeButtons[0]?.click();
    await tick();

    expect(rowsInDom(target)).toHaveLength(1);
    const parentRows = instance?.getRows() ?? [];
    expect(parentRows).toHaveLength(1);
    // The surviving row is the SECOND one, content intact.
    expect(parentRows[0]).toEqual({ path: 'second.txt', content: 'second' });
    // The keyed-each index shift must also render the survivor's values in
    // the DOM (index keys reuse the removed row's elements — a stale-DOM
    // regression would show the FIRST row's values here).
    const survivor = rowsInDom(target)[0];
    expect(
      survivor.querySelector<HTMLInputElement>('.file-row-path input')?.value
    ).toBe('second.txt');
    expect(survivor.querySelector<HTMLTextAreaElement>('textarea')?.value).toBe(
      'second'
    );
  });

  it('remove-all leaves the parent with an empty array (validate() then blocks)', async () => {
    const target = await mountFixture();
    const removeButtons = Array.from(
      rowsInDom(target)[0].querySelectorAll('button')
    ).filter((b) => b.textContent?.trim() === 'Remove');
    removeButtons[0]?.click();
    await tick();

    expect(rowsInDom(target)).toHaveLength(0);
    expect(instance?.getRows()).toEqual([]);
  });

  it('the add button is disabled — and inert — at MAX_FILES_PER_SIDE', async () => {
    const target = await mountFixture();
    instance?.seedEmptyRows(MAX_FILES_PER_SIDE);
    await tick();

    expect(rowsInDom(target)).toHaveLength(MAX_FILES_PER_SIDE);
    expect(addButton(target).disabled).toBe(true);
    // Even a forced click (jsdom suppresses events on disabled buttons, but
    // the component guards too) must not grow the parent state past the cap.
    addButton(target).click();
    await tick();
    expect(instance?.getRows()).toHaveLength(MAX_FILES_PER_SIDE);
  });
});