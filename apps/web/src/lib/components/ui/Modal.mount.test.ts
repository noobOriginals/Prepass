// Phase 13 review fix — Modal onclose contract (finding 5).
//
// Pins that `onclose` fires on EVERY true→false transition of `open`:
// internal paths (Escape) AND caller-driven external `open = false` (the
// regression the review found: external closes were silent). Mounted under
// jsdom via Svelte 5's `mount()` through Modal.test-fixture.svelte, which
// owns the `open` state and counts onclose firings in a data attribute.
//
// Svelte effects and DOM updates flush asynchronously — every interaction
// is followed by `await tick()` before asserting.
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import Fixture from './Modal.test-fixture.svelte';

// mount() returns the component's exports/instance handle; unmount() takes
// that handle back (Svelte 5 API).
let mounted: unknown = null;

async function mountFixture(): Promise<HTMLElement> {
  const target = document.createElement('div');
  document.body.append(target);
  mounted = mount(Fixture, { target });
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

describe('Modal onclose contract', () => {
  it('fires onclose when the caller closes externally (open flips true→false)', async () => {
    const target = await mountFixture();
    expect(target.querySelector('[role="dialog"]')).not.toBe(null);
    expect(closedCount(target)).toBe(0);

    // Caller-driven close: the fixture sets its own `open` state to false —
    // Modal never sees an internal close() call.
    await clickButtonByText(target, 'close externally');

    expect(closedCount(target)).toBe(1);
    expect(target.querySelector('[role="dialog"]')).toBe(null);
  });

  it('fires onclose exactly once for an Escape close, and not again afterwards', async () => {
    const target = await mountFixture();

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await tick();
    expect(closedCount(target)).toBe(1);

    // Second Escape while closed: the listener is gone, no double-fire.
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await tick();
    expect(closedCount(target)).toBe(1);
  });

  it('does not fire onclose on mount while open', async () => {
    const target = await mountFixture();
    expect(closedCount(target)).toBe(0);
  });
});