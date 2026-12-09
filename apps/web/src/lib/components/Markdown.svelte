<script lang="ts">
  // Markdown (Phase 13). Renders markdown source as sanitized HTML.
  //
  // SAFETY CONTRACT: `source` goes through renderMarkdown() (#lib/markdown)
  // — marked for markdown→HTML, then DOMPurify with an explicit config that
  // strips <script>/event handlers/javascript:-style URLs and hardens links
  // (rel="noopener noreferrer", target="_blank" for external). The {@html}
  // below is safe ONLY because of that sanitization — see the module docs
  // in #lib/markdown.ts before changing anything here. Styling lives in
  // app.css under `.markdown` (global on purpose: {@html} content carries
  // no Svelte scope classes).
  import { renderMarkdown } from '#lib/markdown';

  let { source }: { source: string } = $props();

  const html = $derived(renderMarkdown(source));
</script>

<div class="markdown">{@html html}</div>