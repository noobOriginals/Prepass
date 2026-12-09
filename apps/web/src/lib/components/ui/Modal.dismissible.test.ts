// Phase 14 review — Modal `dismissible` prop coverage.
//
// Pins the contract added for the admin password-reset flow (modal must not
// be dismissable while a request is in flight):
//  - `dismissible={false}` makes the INTERNAL close paths inert: Escape and
//    backdrop clicks do not close, and `onclose` does not fire;
//  - an external `open = false` STILL closes and STILL fires `onclose`
//    (the Phase 13 contract is unaffected by the prop);
//  - the focus trap (Tab cycling) stays active while `dismissible={false}` —
//    only the close paths are gated, not the a11y machinery;
//  - contrast case: with the default (`dismissible` unset → true), a backdrop
//    click DOES close — proving the inert behaviour above comes from the
//    prop gate, not from an unwired backdrop.
//
// Mounted under jsdom via Svelte 5's `mount()`, same pattern as
// Modal.mount.test.ts. Effects/DOM flush asynchronously — `await tick()`
// after every interaction.
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import Fixture from './Modal.dismissible.test-fixture.svelte';
import DefaultFixture from './Modal.test-fixture.svelte';

let mounted: unknown = null;

async function mountFixture(component: typeof Fixture | typeof DefaultFixture): Promise<HTMLElement> {
  const target = document.createElement('div');
  document.body.append(target);
  mounted = mount(component, { target });
  await tick(); // let mount-time effects (listeners, focus) run
  return target;
}

function closedCount(target: HTMLElement): number {
  const el = target.querySelector('[data-testid="modal-fixture"]');
  return Number(el?.getAttribute('data-closed') ?? '-1');
}

async function clickButtonByText(target: HTMLElement, text: string): Promise<void> {
  const button = Array.from(target.querySelectorAll('button')).find(
    (b) => b.textContent?.trim() === text
  );
  expect(button, `button "${text}" not found`).toBeDefined();
  button?.click();
  await tick();
}

afterEach(() => {
  if (mounted !== null) {
    unmount(mounted as Parameters<typeof unmount>[0]);
    mounted = null;
  }
  document.body.innerHTML = '';
});

describe('Modal dismissible={false}', () => {
  it('ignores Escape — the dialog stays open and onclose does not fire', async () => {
    const target = await mountFixture(Fixture);
    expect(target.querySelector('[role="dialog"]')).not.toBe(null);

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await tick();

    expect(target.querySelector('[role="dialog"]')).not.toBe(null);
    expect(closedCount(target)).toBe(0);
  });

  it('ignores backdrop clicks — the dialog stays open and onclose does not fire', async () => {
    const target = await mountFixture(Fixture);
    const backdrop = target.querySelector('[role="presentation"]');
    expect(backdrop).not.toBe(null);

    backdrop?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    await tick();

    expect(target.querySelector('[role="dialog"]')).not.toBe(null);
    expect(closedCount(target)).toBe(0);
  });

  it('still closes on an external open=false and fires onclose exactly once', async () => {
    const target = await mountFixture(Fixture);

    await clickButtonByText(target, 'close externally');

    expect(target.querySelector('[role="dialog"]')).toBe(null);
    expect(closedCount(target)).toBe(1);
  });

  it('keeps the Tab focus trap active while non-dismissable', async () => {
    const target = await mountFixture(Fixture);
    const inner = target.querySelector<HTMLElement>('#modal-fixture-inner');
    expect(inner).not.toBe(null);
    inner?.focus();

    // With a single focusable inside, Tab from it must be trapped (the
    // handler preventDefaults and cycles back to the first element) — even
    // though Escape/backdrop closes are inert.
    const event = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true });
    document.dispatchEvent(event);
    await tick();

    expect(event.defaultPrevented).toBe(true);
    expect(target.querySelector('[role="dialog"]')).not.toBe(null);
  });
});

describe('Modal default (dismissible unset)', () => {
  it('closes on a backdrop click — contrast case for the prop gate', async () => {
    const target = await mountFixture(DefaultFixture);
    const backdrop = target.querySelector('[role="presentation"]');
    expect(backdrop).not.toBe(null);

    backdrop?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    await tick();

    expect(target.querySelector('[role="dialog"]')).toBe(null);
    expect(closedCount(target)).toBe(1);
  });
});