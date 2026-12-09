<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api } from '#lib/api';
  import type {
    AuthorStatement,
    ComparisonType,
    CreateStatementRequest,
    Language,
    IoMode,
    SubtaskAuthor,
    SubtaskInput
  } from '#lib/types';

  // Client-side sanity bounds; the server remains authoritative.
  const MAX_MEMORY_MB = 2048;

  interface SubtaskDraft {
    is_example: boolean;
    weight: number | '';
    time_target_ms: number | '';
    time_limit_ms: number | '';
    memory_limit_mb: number | '';
    comparison: ComparisonType;
    tolerance: number | '';
    input_text: string;
    expected_output: string;
    evaluator_source: string;
  }

  let {
    mode,
    statement = null
  }: {
    mode: 'create' | 'edit';
    statement?: AuthorStatement | null;
  } = $props();

  let title = $state('');
  let slug = $state('');
  let statement_md = $state('');
  let language = $state<Language>('python');
  let io_mode = $state<IoMode>('stdin');
  let refSolutionLang = $state<Language>('python');
  let refSource = $state('');
  let subtasks = $state<SubtaskDraft[]>([]);
  let error = $state<string | null>(null);
  let saved = $state(false);
  let busy = $state(false);

  function draftFor(overrides: Partial<SubtaskDraft> = {}): SubtaskDraft {
    return {
      is_example: false,
      weight: 1,
      time_target_ms: 100,
      time_limit_ms: 500,
      memory_limit_mb: 256,
      comparison: 'exact',
      tolerance: '',
      input_text: '',
      expected_output: '',
      evaluator_source: '',
      ...overrides
    };
  }

  function draftFromSubtask(s: SubtaskAuthor): SubtaskDraft {
    return {
      is_example: s.is_example,
      weight: s.weight,
      time_target_ms: s.time_target_ms,
      time_limit_ms: s.time_limit_ms,
      memory_limit_mb: s.memory_limit_mb,
      comparison: s.comparison,
      tolerance: s.tolerance ?? '',
      input_text: s.input_text ?? '',
      expected_output: s.expected_output ?? '',
      evaluator_source: s.evaluator_source ?? ''
    };
  }

  onMount(() => {
    if (mode === 'edit' && statement) {
      title = statement.title;
      slug = statement.slug;
      statement_md = statement.statement_md;
      language = statement.language;
      io_mode = statement.io_mode;
      refSolutionLang = statement.reference_solutions?.[0]?.language ?? statement.language;
      refSource = statement.reference_solutions?.[0]?.source ?? '';
      subtasks = statement.subtasks.map(draftFromSubtask);
    } else {
      subtasks = [draftFor({ is_example: true }), draftFor()];
    }
  });

  function addSubtask() {
    subtasks = [...subtasks, draftFor()];
  }

  function removeSubtask(i: number) {
    subtasks = subtasks.filter((_, idx) => idx !== i);
  }

  function validate(): string | null {
    if (!title.trim()) return 'Title is required';
    if (title.trim().length > 200) return 'Title must be at most 200 characters';
    if (!statement_md.trim()) return 'Statement text is required';

    const exampleCount = subtasks.filter((s) => s.is_example).length;
    if (exampleCount !== 1) return 'Exactly one subtask must be marked as the example (is_example)';
    if (subtasks.filter((s) => !s.is_example).length < 1)
      return 'At least one hidden subtask is required';

    for (let i = 0; i < subtasks.length; i++) {
      const s = subtasks[i];
      const label = `Subtask ${i + 1}`;
      const weight = Number(s.weight);
      const target = Number(s.time_target_ms);
      const limit = Number(s.time_limit_ms);
      const memory = Number(s.memory_limit_mb);

      if (!Number.isFinite(weight) || weight <= 0 || weight > 100)
        return `${label}: weight must be between 0 and 100`;
      if (!Number.isFinite(target) || target <= 0)
        return `${label}: time target must be a positive number of milliseconds`;
      if (!Number.isFinite(limit) || limit < target)
        return `${label}: time limit must be >= the time target`;
      if (!Number.isFinite(memory) || memory <= 0)
        return `${label}: memory limit must be a positive number of MB`;
      if (memory > MAX_MEMORY_MB)
        return `${label}: memory limit (${memory} MB) exceeds the harness maximum (${MAX_MEMORY_MB} MB)`;
      if (!s.input_text.trim()) return `${label}: input text is required`;
      if (!s.expected_output.trim()) return `${label}: expected output is required`;
      if (s.comparison === 'numeric_tolerance') {
        if (s.tolerance === '' || !Number.isFinite(Number(s.tolerance)) || Number(s.tolerance) <= 0)
          return `${label}: tolerance must be a positive number`;
      } else if (s.comparison === 'custom_evaluator') {
        if (!s.evaluator_source.trim()) return `${label}: evaluator source is required for a custom evaluator`;
      } else if (s.evaluator_source.trim()) {
        return `${label}: evaluator source is only valid for the custom_evaluator comparison`;
      }
    }
    return null;
  }

  function buildPayload(): CreateStatementRequest {
    const body: CreateStatementRequest = {
      title: title.trim(),
      statement_md: statement_md.trim(),
      language,
      io_mode,
      subtasks: subtasks.map((s) => {
        const item: SubtaskInput = {
          is_example: s.is_example,
          weight: Number(s.weight),
          time_target_ms: Math.floor(Number(s.time_target_ms)),
          time_limit_ms: Math.floor(Number(s.time_limit_ms)),
          memory_limit_mb: Math.floor(Number(s.memory_limit_mb)),
          comparison: s.comparison,
          input_text: s.input_text,
          expected_output: s.expected_output
        };
        if (s.comparison === 'numeric_tolerance') item.tolerance = Number(s.tolerance);
        if (s.comparison === 'custom_evaluator') item.evaluator_source = s.evaluator_source;
        return item;
      })
    };
    if (mode === 'create' && slug.trim()) body.slug = slug.trim();
    if (refSource.trim()) {
      body.reference_solutions = [{ language: refSolutionLang, source: refSource }];
    }
    return body;
  }

  async function submit() {
    error = null;
    saved = false;
    const v = validate();
    if (v) {
      error = v;
      return;
    }
    busy = true;
    try {
      const payload = buildPayload();
      if (mode === 'create') {
        const created = await api<AuthorStatement>('/statements', { method: 'POST', body: payload });
        goto(`/author/statements/${created.slug}/edit`);
      } else if (statement) {
        await api<AuthorStatement>(`/author/statements/${statement.slug}`, {
          method: 'PUT',
          body: payload
        });
        saved = true;
        setTimeout(() => (saved = false), 4000);
      }
    } catch (e) {
      error = e instanceof Error ? e.message : 'Submission failed';
    } finally {
      busy = false;
    }
  }
</script>

<form onsubmit={(e) => { e.preventDefault(); submit(); }}>
  {#if error}
    <div class="error-box">{error}</div>
  {/if}
  {#if saved}
    <div class="ok-box">Saved — changes are live.</div>
  {/if}

  <label for="title">Title</label>
  <input type="text" id="title" bind:value={title} maxlength={200} required placeholder="Add two numbers" />

  {#if mode === 'create'}
    <label for="slug">Slug (optional)</label>
    <input type="text" id="slug" bind:value={slug} placeholder="auto-generated from the title" />
    <p class="muted" style="font-size: 0.75rem; margin: 4px 0 0;">Lowercase letters, digits and hyphens. Leave empty to auto-generate.</p>
  {:else}
    <p class="muted" style="margin: 10px 0 0; font-size: 0.8rem;">Slug: <code>{slug}</code> (immutable)</p>
  {/if}

  <label for="md">Statement text (markdown)</label>
  <textarea id="md" rows="7" bind:value={statement_md} required placeholder="Read two integers from stdin and print their sum."></textarea>

  <div class="row">
    <div>
      <label for="lang">Language</label>
      <select id="lang" bind:value={language}>
        <option value="python">Python</option>
        <option value="cpp">C++</option>
        <option value="java">Java</option>
        <option value="rust">Rust</option>
        <option value="c">C</option>
        <option value="go">Go</option>
      </select>
    </div>
    <div>
      <label for="io">I/O mode</label>
      <select id="io" bind:value={io_mode}>
        <option value="stdin">stdin / stdout</option>
        <option value="files" disabled>files (API only — not supported in the UI yet)</option>
        <option value="both" disabled>both (API only — not supported in the UI yet)</option>
      </select>
    </div>
  </div>

  <details style="margin-top: 16px;">
    <summary style="cursor: pointer; font-weight: 600; font-size: 0.9rem;">Reference solutions (optional)</summary>
    <p class="muted" style="font-size: 0.8rem; margin: 6px 0 0;">
      Used by the curation auto-check. Never shown to users, even in the example subtask.
    </p>
    <div class="row">
      <div>
        <label for="ref-lang">Language</label>
        <select id="ref-lang" bind:value={refSolutionLang}>
          <option value="python">Python</option>
          <option value="cpp">C++</option>
          <option value="java">Java</option>
          <option value="rust">Rust</option>
          <option value="c">C</option>
          <option value="go">Go</option>
        </select>
      </div>
    </div>
    <label for="ref-source">Source</label>
    <textarea id="ref-source" rows="5" bind:value={refSource} placeholder="# reference implementation"></textarea>
  </details>

  <h3 style="margin-top: 28px;">Subtasks</h3>
  {#each subtasks as sub, i (i)}
    <div class="subtask-card {sub.is_example ? 'example' : 'hidden-subtask'}">
      <div class="sub-head">
        <label style="display:flex; align-items:center; gap:6px; font-size:0.95rem; margin:0;">
          <input type="checkbox" bind:checked={sub.is_example} />
          Subtask {i + 1}
          <span class="badge {sub.is_example ? 'curated' : 'status'}">
            {sub.is_example ? 'Example — visible' : `Hidden #${i}`}
          </span>
        </label>
        <button type="button" class="btn ghost btn-sm" onclick={() => removeSubtask(i)}>Remove</button>
      </div>

      <div class="row three" style="margin-top: 10px;">
        <div>
          <label for={`w-${i}`}>Weight</label>
          <input type="number" id={`w-${i}`} min="0.01" max="100" step="0.1" bind:value={sub.weight} />
        </div>
        <div>
          <label for={`t-${i}`}>Time target (ms)</label>
          <input type="number" id={`t-${i}`} min="1" bind:value={sub.time_target_ms} />
        </div>
        <div>
          <label for={`l-${i}`}>Time limit (ms)</label>
          <input type="number" id={`l-${i}`} min="1" bind:value={sub.time_limit_ms} />
        </div>
      </div>
      <div class="row">
        <div>
          <label for={`m-${i}`}>Memory limit (MB)</label>
          <input type="number" id={`m-${i}`} min="1" max={MAX_MEMORY_MB} bind:value={sub.memory_limit_mb} />
          <p class="muted" style="font-size: 0.72rem; margin: 2px 0 0;">Max {MAX_MEMORY_MB} MB (harness-wide cap)</p>
        </div>
        <div>
          <label for={`c-${i}`}>Comparison</label>
          <select id={`c-${i}`} bind:value={sub.comparison}>
            <option value="exact">Exact</option>
            <option value="numeric_tolerance">Numeric tolerance</option>
            <option value="unordered_lines">Unordered lines</option>
            <option value="custom_evaluator">Custom evaluator</option>
          </select>
        </div>
      </div>

      {#if sub.comparison === 'numeric_tolerance'}
        <div>
          <label for={`tol-${i}`}>Tolerance</label>
          <input type="number" id={`tol-${i}`} min="0.000001" step="any" bind:value={sub.tolerance} placeholder="0.001" />
        </div>
      {/if}

      <label for={`in-${i}`}>Input</label>
      <textarea id={`in-${i}`} rows="3" bind:value={sub.input_text} placeholder="stdin input for this subtask"></textarea>

      <label for={`out-${i}`}>Expected output</label>
      <textarea id={`out-${i}`} rows="3" bind:value={sub.expected_output} placeholder="expected stdout"></textarea>

      {#if sub.comparison === 'custom_evaluator'}
        <label for={`ev-${i}`}>Evaluator source (single file)</label>
        <textarea id={`ev-${i}`} rows="5" bind:value={sub.evaluator_source} placeholder="# custom evaluator: reads the statement, submission output and expected output, and prints a JSON object with score and reason"></textarea>
      {/if}
    </div>
  {/each}

  <button type="button" class="btn secondary" onclick={addSubtask} style="margin-top: 12px;">+ Add subtask</button>

  <div style="margin-top: 22px; display:flex; gap: 10px;">
    <button class="btn" type="submit" disabled={busy}>
      {busy ? 'Submitting…' : mode === 'create' ? 'Create statement (draft)' : 'Save changes'}
    </button>
  </div>
</form>
