<script lang="ts">
  // Test fixture for TagInput.test.ts — owns the PARENT-side $state array
  // and renders <TagInput bind:selected>, exactly the way StatementForm
  // and the curation review page do. The exported accessors read the
  // parent's LIVE state (the same state buildPayload() / the approve
  // override read when it maps drafts to tag names) — so if the child's
  // reassignments (add/remove) did not propagate to the parent, these reads
  // would show stale/lost data: the silent-data-loss-on-save failure mode.
  // Not imported by the app.
  import TagInput, { type TagDraft } from './TagInput.svelte';
  import type { Tag } from '#lib/types';

  let selected = $state<TagDraft[]>([]);

  /** The vocabulary the control suggests from (a trimmed /api/tags shape). */
  const available: Tag[] = [
    { name: 'Graphs', slug: 'graphs', statement_count: 3 },
    { name: 'Dynamic Programming', slug: 'dynamic-programming', statement_count: 1 },
    { name: 'Sorting', slug: 'sorting', statement_count: 7 }
  ];

  /** The parent's live selected tags (what the payload would serialize). */
  export function getSelected(): TagDraft[] {
    return selected;
  }

  /** Test setup: seed the selection from the parent side. */
  export function seed(tags: TagDraft[]): void {
    selected = tags;
  }
</script>

<div data-testid="taginput-fixture">
  <TagInput bind:selected {available} label="Tags" />
</div>