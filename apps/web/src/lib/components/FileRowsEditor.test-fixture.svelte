<script lang="ts">
  // Test fixture for FileRowsEditor.test.ts — owns the PARENT-side deep
  // $state array and renders <FileRowsEditor bind:rows>, exactly the way
  // StatementForm does. The exported accessors read the parent's LIVE state
  // (the same state StatementForm.buildPayload() reads when it maps rows to
  // base64 FileEntry rows) — so if the child's reassignments (add/remove) or
  // the rows' bind:value writes did not propagate to the parent, these reads
  // would show stale/lost data: the silent-data-loss-on-save failure mode.
  // Not imported by the app.
  import FileRowsEditor from './FileRowsEditor.svelte';
  import type { FileRowDraft } from '#lib/files';

  let rows = $state<FileRowDraft[]>([{ path: 'in.txt', content: 'hello' }]);

  /** The parent's live rows (what buildPayload would serialize). */
  export function getRows(): FileRowDraft[] {
    return rows;
  }

  /** Test setup: replace the rows with n empty rows (exercises the
   * MAX_FILES_PER_SIDE add-button bound from the parent side). */
  export function seedEmptyRows(n: number): void {
    rows = Array.from({ length: n }, () => ({ path: '', content: '' }));
  }
</script>

<div data-testid="rows-fixture">
  <FileRowsEditor bind:rows label="Input files" />
</div>