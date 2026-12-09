<script lang="ts">
  // Authoring form (Phase 14 migration): kit Input/Textarea/Select/Button/
  // Badge/Alert + token-driven scoped subtask cards. Validation, payload
  // building, and API flow are unchanged from the pre-migration form.
  //
  // Numeric draft fields are stored as STRINGS (what <input> editing produces
  // and what the kit Input binds); validate()/buildPayload() coerce with
  // Number() exactly as before, so validation messages are identical.
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api } from '#lib/api';
  import { Alert, Badge, Button, Input, Select, Textarea, type SelectOption } from '#lib/components/ui';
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
    weight: string;
    time_target_ms: string;
    time_limit_ms: string;
    memory_limit_mb: string;
    comparison: ComparisonType;
    tolerance: string;
    input_text: string;
    expected_output: string;
    evaluator_source: string;
  }

  const LANGUAGE_OPTIONS: SelectOption[] = [
    { value: 'python', label: 'Python' },
    { value: 'cpp', label: 'C++' },
    { value: 'java', label: 'Java' },
    { value: 'rust', label: 'Rust' },
    { value: 'c', label: 'C' },
    { value: 'go', label: 'Go' }
  ];

  const IOMODE_OPTIONS: SelectOption[] = [
    { value: 'stdin', label: 'stdin / stdout' },
    // Phase 17: 'both' removed — the API rejects it at authoring (400) and
    // the judge cannot stage it. 'files' stays listed-but-disabled until
    // Phase 21 (file-mode authoring).
    { value: 'files', label: 'files (API only — not supported in the UI yet)', disabled: true }
  ];

  const COMPARISON_OPTIONS: SelectOption[] = [
    { value: 'exact', label: 'Exact' },
    { value: 'numeric_tolerance', label: 'Numeric tolerance' },
    { value: 'unordered_lines', label: 'Unordered lines' },
    { value: 'custom_evaluator', label: 'Custom evaluator' }
  ];

  let {
    mode,
    statement = null,
    // Phase 17: the edit page locks the form while a curation request is
    // pending (the API answers a PUT with 409 then); `locked` surfaces the
    // lock in the UI instead of letting the author hit the 409.
    locked = false,
    // Phase 19: fired after a successful edit-mode save — the edit page
    // bumps its revision-history refresh counter from it.
    onSaved = undefined
  }: {
    mode: 'create' | 'edit';
    statement?: AuthorStatement | null;
    locked?: boolean;
    onSaved?: () => void;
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
      weight: '1',
      time_target_ms: '100',
      time_limit_ms: '500',
      memory_limit_mb: '256',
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
      weight: String(s.weight),
      time_target_ms: String(s.time_target_ms),
      time_limit_ms: String(s.time_limit_ms),
      memory_limit_mb: String(s.memory_limit_mb),
      comparison: s.comparison,
      tolerance: s.tolerance !== null ? String(s.tolerance) : '',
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
    if (locked) return;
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
        onSaved?.();
      }
    } catch (e) {
      error = e instanceof Error ? e.message : 'Submission failed';
    } finally {
      busy = false;
    }
  }
</script>

<form onsubmit={(e) => { e.preventDefault(); submit(); }}>
  {#if locked}
    <Alert tone="info" title="Curation in progress">
      This statement is under curator review, so it is locked for editing. Wait for the
      decision (or a rejection) — then your changes can be saved.
    </Alert>
  {/if}
  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}
  {#if saved}
    <Alert tone="success">Saved — changes are live.</Alert>
  {/if}

  <div class="form-field">
    <Input bind:value={title} label="Title" type="text" maxlength={200} required placeholder="Add two numbers" />
  </div>

  {#if mode === 'create'}
    <div class="form-field">
      <Input bind:value={slug} label="Slug (optional)" type="text" placeholder="auto-generated from the title" />
      <p class="muted field-help">Lowercase letters, digits and hyphens. Leave empty to auto-generate.</p>
    </div>
  {:else}
    <p class="muted slug-note">Slug: <code>{slug}</code> (immutable)</p>
  {/if}

  <div class="form-field">
    <Textarea bind:value={statement_md} label="Statement text (markdown)" rows={7} required placeholder="Read two integers from stdin and print their sum." />
  </div>

  <div class="row">
    <Select bind:value={language} options={LANGUAGE_OPTIONS} label="Language" />
    <Select bind:value={io_mode} options={IOMODE_OPTIONS} label="I/O mode" />
  </div>

  <details class="ref-details">
    <summary>Reference solutions (optional)</summary>
    <p class="muted field-help">
      Used by the curation auto-check. Never shown to users, even in the example subtask.
    </p>
    <div class="row">
      <Select bind:value={refSolutionLang} options={LANGUAGE_OPTIONS} label="Language" />
    </div>
    <div class="form-field">
      <Textarea bind:value={refSource} label="Source" rows={5} placeholder="# reference implementation" />
    </div>
  </details>

  <h3 class="subtasks-heading">Subtasks</h3>
  {#each subtasks as sub, i (i)}
    <div class="subtask {sub.is_example ? 'subtask--example' : 'subtask--hidden'}">
      <div class="sub-head">
        <label class="example-toggle">
          <input type="checkbox" bind:checked={sub.is_example} />
          Subtask {i + 1}
          <Badge tone={sub.is_example ? 'success' : 'neutral'}>
            {sub.is_example ? 'Example — visible' : `Hidden #${i}`}
          </Badge>
        </label>
        <Button variant="ghost" size="sm" onclick={() => removeSubtask(i)}>Remove</Button>
      </div>

      <div class="row three subtask-fields">
        <Input bind:value={sub.weight} label="Weight" type="number" min="0.01" max="100" step="0.01" />
        <Input bind:value={sub.time_target_ms} label="Time target (ms)" type="number" min="1" />
        <Input bind:value={sub.time_limit_ms} label="Time limit (ms)" type="number" min="1" />
      </div>
      <div class="row subtask-fields">
        <div>
          <Input bind:value={sub.memory_limit_mb} label="Memory limit (MB)" type="number" min="1" max={MAX_MEMORY_MB} />
          <p class="muted field-help">Max {MAX_MEMORY_MB} MB (harness-wide cap)</p>
        </div>
        <Select bind:value={sub.comparison} options={COMPARISON_OPTIONS} label="Comparison" />
      </div>

      {#if sub.comparison === 'numeric_tolerance'}
        <div class="form-field">
          <Input bind:value={sub.tolerance} label="Tolerance" type="number" min="0.000001" step="any" placeholder="0.001" />
        </div>
      {/if}

      <div class="form-field">
        <Textarea bind:value={sub.input_text} label="Input" rows={3} placeholder="stdin input for this subtask" />
      </div>

      <div class="form-field">
        <Textarea bind:value={sub.expected_output} label="Expected output" rows={3} placeholder="expected stdout" />
      </div>

      {#if sub.comparison === 'custom_evaluator'}
        <div class="form-field">
          <Textarea bind:value={sub.evaluator_source} label="Evaluator source (single file)" rows={5} placeholder="# custom evaluator: reads the statement, submission output and expected output, and prints a JSON object with score and reason" />
        </div>
      {/if}
    </div>
  {/each}

  <div class="add-subtask">
    <Button variant="secondary" onclick={addSubtask}>+ Add subtask</Button>
  </div>

  <div class="form-submit">
    <Button type="submit" disabled={busy || locked}>
      {locked ? 'Locked — curation in progress' : busy ? 'Submitting…' : mode === 'create' ? 'Create statement (draft)' : 'Save changes'}
    </Button>
  </div>
</form>

<style>
  /* Kit fields render their own labels; these wrappers only add vertical
     rhythm between form sections. */
  .form-field {
    margin-top: var(--space-3);
  }
  .field-help {
    font-size: 0.75rem;
    margin: 4px 0 0;
  }
  .slug-note {
    margin: 10px 0 0;
    font-size: 0.8rem;
  }
  .ref-details {
    margin-top: var(--space-4);
  }
  .ref-details summary {
    cursor: pointer;
    font-weight: 600;
    font-size: 0.9rem;
  }
  .subtasks-heading {
    margin-top: 28px;
  }

  /* Subtask cards — token-driven variants of the kit Card look (example vs
     hidden), scoped here because the border color varies per subtask. */
  .subtask {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-3) var(--space-4);
    margin-top: var(--space-3);
    background: var(--color-surface);
  }
  .subtask--example {
    border-color: var(--color-accent);
  }
  .subtask--hidden {
    border-color: var(--color-border-strong);
  }
  .sub-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .example-toggle {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 0.95rem;
    font-weight: 600;
    margin: 0;
  }
  .example-toggle input[type='checkbox'] {
    width: auto;
    margin: 0;
    vertical-align: middle;
  }
  .subtask-fields {
    margin-top: 10px;
  }
  .add-subtask {
    margin-top: var(--space-3);
  }
  .form-submit {
    margin-top: 22px;
    display: flex;
    gap: 10px;
  }
</style>