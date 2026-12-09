<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, apiForm, ApiError, getToken } from '#lib/api';
  import type { StatementDetail, SubmissionCreated } from '#lib/types';

  let slug = $derived(page.params.slug as string);

  const EXPECTED_EXT: Record<string, string> = {
    python: '.py',
    cpp: '.cpp',
    java: '.java',
    rust: '.rs',
    c: '.c',
    go: '.go'
  };

  let stmt = $state<StatementDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let file = $state<File | null>(null);
  let fileError = $state<string | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);

  let expectedExt = $derived(stmt ? EXPECTED_EXT[stmt.language] ?? '' : '');

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    try {
      stmt = await api<StatementDetail>(`/statements/${slug}`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load statement';
      }
    } finally {
      loading = false;
    }
  });

  function pickFile(event: Event) {
    const input = event.target as HTMLInputElement;
    fileError = null;
    error = null;
    const picked = input.files?.[0];
    if (!picked) {
      file = null;
      return;
    }
    const ext = '.' + (picked.name.split('.').pop() ?? '').toLowerCase();
    if (ext !== expectedExt) {
      fileError = `Expected a ${expectedExt} file (statement language: ${stmt?.language.toUpperCase() ?? '?'})`;
      file = null;
      return;
    }
    if (picked.size > 256 * 1024) {
      fileError = 'File too large — maximum is 256 KiB';
      file = null;
      return;
    }
    file = picked;
  }

  async function submit() {
    if (!file) return;
    busy = true;
    error = null;
    try {
      const form = new FormData();
      form.append('file', file, file.name);
      const created = await apiForm<SubmissionCreated>(`/statements/${slug}/submissions`, form);
      goto(`/submissions/${created.id}`);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Submission failed';
      busy = false;
    }
  }
</script>

<svelte:head><title>Submit — {stmt?.title ?? 'Prepass'}</title></svelte:head>

<p style="margin: 0 0 4px;"><a href={`/statements/${slug}`} class="muted">← Back to statement</a></p>

{#if loading}
  <p class="muted">Loading…</p>
{:else if notFound}
  <div class="card">
    <h1>Not found</h1>
    <p class="muted">This statement doesn't exist or isn't published.</p>
  </div>
{:else if stmt}
  <h1>Submit code</h1>
  <p class="muted" style="margin-top: 0;">
    One single-file program, written in <strong>{stmt.language.toUpperCase()}</strong>.
    Your code is compiled and run in a sandbox against hidden subtasks — never on the API host.
  </p>

  {#if stmt.category === 'user_uploaded'}
    <div class="notice">
      <strong>Not curator-verified.</strong> This statement was created by <strong>{stmt.author_handle}</strong> and has not been reviewed by a curator. Prepass and curators assume no liability for its content, scoring, or outcomes.
    </div>
  {/if}

  <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
    <label for="source">Source file ({expectedExt})</label>
    <input id="source" type="file" accept={expectedExt} onchange={pickFile} />
    {#if fileError}
      <div class="error-box" style="margin-top: 12px;">{fileError}</div>
    {:else if file}
      <p class="muted" style="margin: 10px 0 0; font-size: 0.85rem;">
        Selected: <strong>{file.name}</strong> ({Math.round(file.size / 1024 * 10) / 10} KiB)
      </p>
    {/if}

    {#if error}
      <div class="error-box" style="margin-top: 12px;">{error}</div>
    {/if}

    <div style="margin-top: 16px; display: flex; gap: 10px; align-items: center;">
      <button class="btn" type="submit" disabled={!file || busy}>
        {busy ? 'Submitting…' : 'Submit for judging'}
      </button>
      <span class="muted" style="font-size: 0.82rem;">
        Rate limit: 15 submissions per hour, enforced at submit time.
      </span>
    </div>
  </form>
{/if}
