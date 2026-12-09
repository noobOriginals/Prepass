<script lang="ts">
  // FileRowsEditor (Phase 21) — one side of a subtask's file I/O in the
  // authoring form: editable path + content rows with add/remove. The rows
  // are TEXT; StatementForm encodes them to base64 (`content_b64`, the API
  // wire format — models.rs FileEntry) on submit and decodes them back on
  // edit prefill (#lib/files.ts).
  //
  // The detailed rule checks (relative paths, no traversal, ≤16 files,
  // ≤64 KiB/file, ≤256 KiB total, valid base64) are the client lint mirror's
  // job (#lib/lint.ts — the same codes/bounds as the server); this component
  // only shapes the rows and enforces the per-side file COUNT bound on the
  // add button.
  import { Button, Input, Textarea } from '#lib/components/ui';
  import { MAX_FILES_PER_SIDE } from '#lib/lint';
  import type { FileRowDraft } from '#lib/files';

  let {
    rows = $bindable([]),
    label,
    help = undefined
  }: {
    rows: FileRowDraft[];
    label: string;
    help?: string;
  } = $props();

  function addRow() {
    if (rows.length >= MAX_FILES_PER_SIDE) return;
    rows = [...rows, { path: '', content: '' }];
  }

  function removeRow(i: number) {
    rows = rows.filter((_, idx) => idx !== i);
  }
</script>

<div class="files-group">
  <div class="files-group-head">
    <span class="files-group-label">{label}</span>
    <Button
      variant="secondary"
      size="sm"
      disabled={rows.length >= MAX_FILES_PER_SIDE}
      onclick={addRow}
    >
      + Add file
    </Button>
  </div>
  {#if help !== undefined}
    <p class="muted field-help">{help}</p>
  {/if}
  {#each rows as row, i (i)}
    <div class="file-row">
      <div class="file-row-head">
        <div class="file-row-path">
          <Input bind:value={row.path} label="Path" placeholder="in/data.txt" />
        </div>
        <Button variant="ghost" size="sm" onclick={() => removeRow(i)}>Remove</Button>
      </div>
      <Textarea bind:value={row.content} label="Content" rows={3} placeholder="file content" />
    </div>
  {/each}
</div>

<style>
  /* Token-driven, scoped — mirrors the StatementForm subtask-card look. */
  .files-group {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    padding: var(--space-3);
    margin-top: var(--space-3);
    background: var(--color-surface-sunken);
  }
  .files-group-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .files-group-label {
    font-size: 0.9rem;
    font-weight: 600;
  }
  .field-help {
    font-size: 0.75rem;
    margin: 4px 0 0;
  }
  .file-row {
    margin-top: var(--space-3);
  }
  .file-row-head {
    display: flex;
    align-items: flex-end;
    gap: var(--space-2);
  }
  .file-row-path {
    flex: 1;
    min-width: 0;
  }
</style>