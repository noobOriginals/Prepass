<script lang="ts">
  // FileBlock (Phase 21) — renders file-based I/O (path header + content
  // block) for one side of a subtask (input files / expected files). Used by
  // the statement page, the results page and the curation review; every
  // consumer passes data that is already authorized for the viewer (public
  // example files, or owner/curator-gated hidden files).
  //
  // Content is decoded from the base64 wire format (files.ts) and rendered
  // as TEXT through Svelte's escaped interpolation — no HTML injection, ever.
  // Invalid UTF-8 inside a file shows as U+FFFD (decode is lenient by
  // design; the server owns payload validity).
  import { decodeFileContent } from '#lib/files';
  import type { FileEntry } from '#lib/types';
  import { cn } from '#lib/components/ui';

  let {
    files,
    /** Compact variant (smaller text, scroll cap) — for dense review views. */
    size = undefined,
    class: className = ''
  }: {
    files: FileEntry[] | null | undefined;
    size?: 'sm';
    class?: string;
  } = $props();
</script>

{#if files && files.length > 0}
  <div class={cn('file-block', className)}>
    {#each files as f, i (i)}
      <div class="file-entry">
        <div class="file-path">{f.path}</div>
        <div class="pre" class:small={size === 'sm'}>{decodeFileContent(f.content_b64)}</div>
      </div>
    {/each}
  </div>
{/if}

<style>
  /* Token-driven — both themes come from the design tokens (app.css). */
  .file-block {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .file-path {
    font-family: var(--font-mono);
    font-size: var(--text-2xs);
    font-weight: 700;
    letter-spacing: 0.03em;
    color: var(--color-text-muted);
    margin: 0 0 var(--space-1);
    word-break: break-all;
  }
</style>