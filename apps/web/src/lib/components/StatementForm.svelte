<script lang="ts">
  // Authoring form (Phase 14 migration): kit Input/Textarea/Select/Button/
  // Badge/Alert + token-driven scoped subtask cards. Validation, payload
  // building, and API flow are unchanged from the pre-migration form.
  //
  // Numeric draft fields are stored as STRINGS (what <input> editing produces
  // and what the kit Input binds); validate()/buildPayload() coerce with
  // Number() exactly as before, so validation messages are identical.
  //
  // Phase 20: (1) reference solutions are a 0..5 LIST (add/remove rows,
  // prefilled on edit — the API already stored them; the form showed one);
  // (2) the client lint mirror (#lib/lint.ts) runs over the draft for
  // instant feedback — errors block the save (the server owns the real
  // gates), warnings inform. The server remains the authority.
  //
  // Phase 21 (file-mode authoring): `files` is enabled in the I/O select;
  // each subtask whose EFFECTIVE io mode (its own override, else the
  // statement's) is `files` gets a file editor (path + content rows for the
  // input and expected sides — FileRowsEditor). Rows are TEXT in the form and
  // base64 on the wire (#lib/files.ts — the API's FileEntry.content_b64);
  // edit prefill decodes stored files back into rows. The rows feed the lint
  // mirror (#lib/lint.ts) unchanged — its files-mode rules (relative paths,
  // no traversal, ≤16 files, ≤64 KiB/file, ≤256 KiB total, comparison
  // restriction) are the same codes/bounds the server enforces. In files
  // mode the comparison select is restricted to file_diff/custom_evaluator
  // (the server 400s anything else — validation.rs).
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api } from '#lib/api';
  import { parseBulkPaste } from '#lib/bulk-paste';
  import { GENERATOR_TEMPLATES } from '#lib/generator-templates';
  import { Alert, Badge, Button, Input, Select, Textarea, type SelectOption } from '#lib/components/ui';
  import FileRowsEditor from '#lib/components/FileRowsEditor.svelte';
  import TagInput, { type TagDraft } from '#lib/components/TagInput.svelte';
  import { decodeFileContent, encodeFileContent, type FileRowDraft } from '#lib/files';
  import {
    lintStatementDraft,
    MAX_FILES_PER_SIDE,
    MAX_REFERENCE_SOLUTIONS,
    type LintDraftInput
  } from '#lib/lint';
  import {
    generateRandomCases,
    RANDOM_CASE_MAX_COUNT,
    RANDOM_CASE_MAX_VALUES
  } from '#lib/random-cases';
  import type {
    AuthorStatement,
    CandidateSubtask,
    ComparisonType,
    CreateStatementRequest,
    FileEntry,
    Language,
    IoMode,
    SubtaskAuthor,
    SubtaskInput,
    Tag
  } from '#lib/types';

  // Client-side sanity bounds; the server remains authoritative.
  const MAX_MEMORY_MB = 2048;

  // Phase 28: the per-statement tag cap — mirrors the API's
  // MAX_TAGS_PER_STATEMENT (handlers/tags.rs; the server 400s above it).
  const MAX_TAGS_PER_STATEMENT = 10;

  // Phase 28: the difficulty select — the spec's 1–5 scale + "Unset"
  // (the API's nullable column; the values mirror the browse filter's
  // whitelist — browse-state.ts BROWSE_DIFFICULTIES).
  const DIFFICULTY_OPTIONS: SelectOption[] = [
    { value: '', label: 'Unset' },
    { value: '1', label: '1 — very easy' },
    { value: '2', label: '2 — easy' },
    { value: '3', label: '3 — medium' },
    { value: '4', label: '4 — hard' },
    { value: '5', label: '5 — very hard' }
  ];

  interface SubtaskDraft {
    is_example: boolean;
    /** Per-subtask I/O override (null = the statement's mode). The form
     *  edits the statement-level mode only, but edit prefill carries a
     *  stored override through and the payload sends it back. */
    io_mode: IoMode | null;
    weight: string;
    time_target_ms: string;
    time_limit_ms: string;
    memory_limit_mb: string;
    comparison: ComparisonType;
    tolerance: string;
    input_text: string;
    expected_output: string;
    /** File rows for files mode (text in the form; base64 on submit). */
    input_files: FileRowDraft[];
    expected_files: FileRowDraft[];
    evaluator_source: string;
  }

  /** One reference-solution draft row (Phase 20: 0..5 of them). */
  interface RefSolutionDraft {
    language: Language;
    source: string;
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
    // Phase 21: 'files' enabled (the Phase 3 placeholder is gone). Phase 17:
    // 'both' stays removed — the API rejects it at authoring (400) and the
    // judge cannot stage it.
    { value: 'files', label: 'files' }
  ];

  // Comparison options per effective I/O mode — files mode allows ONLY
  // file_diff/custom_evaluator (the server 400s anything else: validation.rs;
  // the client lint mirror flags it too: `files_comparison`). stdin mode
  // never allows file_diff.
  const STDIN_COMPARISON_OPTIONS: SelectOption[] = [
    { value: 'exact', label: 'Exact' },
    { value: 'numeric_tolerance', label: 'Numeric tolerance' },
    { value: 'unordered_lines', label: 'Unordered lines' },
    { value: 'custom_evaluator', label: 'Custom evaluator' }
  ];
  const FILES_COMPARISON_OPTIONS: SelectOption[] = [
    { value: 'file_diff', label: 'File diff' },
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
    // bumps its revision-history refresh counter from it. Phase 20: the
    // callback carries the UPDATED statement (the PUT response) so the
    // page's sibling panels (validation, curation) stop rendering stale
    // state — e.g. the Validate button's "no reference solutions" gate.
    onSaved = undefined,
    // Phase 23: candidate subtasks returned from a completed test
    // generation (the GeneratorPanel on the edit page). The form consumes
    // them as DRAFT rows (the author reviews/edits; saved via the existing
    // PUT — never auto-saved) and calls `onCandidatesAdded` so the parent
    // can clear the prop (one consumption per array).
    pendingCandidates = undefined,
    onCandidatesAdded = undefined
  }: {
    mode: 'create' | 'edit';
    statement?: AuthorStatement | null;
    locked?: boolean;
    onSaved?: (updated: AuthorStatement) => void;
    pendingCandidates?: CandidateSubtask[] | null;
    onCandidatesAdded?: () => void;
  } = $props();

  let title = $state('');
  let slug = $state('');
  let statement_md = $state('');
  let language = $state<Language>('python');
  let io_mode = $state<IoMode>('stdin');
  // Phase 20: 0..5 reference solutions (the API shape already supported
  // them; the form showed a single solution before).
  let refSolutions = $state<RefSolutionDraft[]>([]);
  let subtasks = $state<SubtaskDraft[]>([]);
  let error = $state<string | null>(null);
  let saved = $state(false);
  let busy = $state(false);

  // Phase 23: the test-generator fields (saved with the statement via the
  // existing POST/PUT — the GENERATE/STRESS actions live on the edit page's
  // GeneratorPanel, which needs the stored statement).
  let generator_source = $state('');
  let generator_args = $state('');
  // Phase 23: the lightweight form helpers — bulk paste + random cases.
  let bulkPasteText = $state('');
  let bulkPasteNotice = $state<string | null>(null);
  let randomMin = $state('1');
  let randomMax = $state('100');
  let randomValues = $state('2');
  let randomCount = $state('5');
  let randomNotice = $state<string | null>(null);
  let templateId = $state(GENERATOR_TEMPLATES[0]?.id ?? '');
  // Phase 23: the notice after candidates entered the form from a
  // generation (cleared on the next save attempt).
  let candidatesNotice = $state<string | null>(null);

  // Phase 28: the tag + difficulty fields (saved with the statement via
  // the existing POST/PUT — the full-replacement rule: the payload always
  // carries both, the empty set/null clears). The tag control is a chips
  // input fed by GET /api/tags + free-text creation (the API's
  // assign-or-create rule); `tagVocabulary` is its suggestion list.
  let tags = $state<TagDraft[]>([]);
  let difficulty = $state('');
  let tagVocabulary = $state<Tag[]>([]);

  function emptyFileRow(): FileRowDraft {
    return { path: '', content: '' };
  }

  function draftFor(overrides: Partial<SubtaskDraft> = {}): SubtaskDraft {
    return {
      is_example: false,
      io_mode: null,
      weight: '1',
      time_target_ms: '100',
      time_limit_ms: '500',
      memory_limit_mb: '256',
      comparison: 'exact',
      tolerance: '',
      input_text: '',
      expected_output: '',
      // One empty row per side so the files editor shows its shape right
      // away (the lint mirror flags the empty rows until they are filled —
      // same codes the server would 400 with).
      input_files: [emptyFileRow()],
      expected_files: [emptyFileRow()],
      evaluator_source: '',
      ...overrides
    };
  }

  /** Stored files (base64 wire format) → editable rows. A files-mode
   *  subtask always shows at least one row. */
  function fileRowsFrom(files: FileEntry[] | null): FileRowDraft[] {
    if (!files || files.length === 0) return [emptyFileRow()];
    return files.map((f) => ({ path: f.path, content: decodeFileContent(f.content_b64) }));
  }

  function draftFromSubtask(s: SubtaskAuthor): SubtaskDraft {
    return {
      is_example: s.is_example,
      io_mode: s.io_mode,
      weight: String(s.weight),
      time_target_ms: String(s.time_target_ms),
      time_limit_ms: String(s.time_limit_ms),
      memory_limit_mb: String(s.memory_limit_mb),
      comparison: s.comparison,
      tolerance: s.tolerance !== null ? String(s.tolerance) : '',
      input_text: s.input_text ?? '',
      expected_output: s.expected_output ?? '',
      input_files: fileRowsFrom(s.input_files),
      expected_files: fileRowsFrom(s.expected_files),
      evaluator_source: s.evaluator_source ?? ''
    };
  }

  /** The subtask's EFFECTIVE I/O mode — its own override wins, else the
   *  statement-level mode (the server's rule: validation.rs
   *  `effective_io_mode`; the worker stages by the same rule). */
  function effIoMode(sub: SubtaskDraft): IoMode {
    return sub.io_mode ?? io_mode;
  }

  function comparisonOptionsFor(sub: SubtaskDraft): SelectOption[] {
    return effIoMode(sub) === 'files' ? FILES_COMPARISON_OPTIONS : STDIN_COMPARISON_OPTIONS;
  }

  /** A row → the API's FileEntry (base64 content — the wire format the
   *  worker decodes when staging). */
  function fileRowToEntry(r: FileRowDraft): FileEntry {
    return { path: r.path, content_b64: encodeFileContent(r.content) };
  }

  // Phase 21: keep every subtask's comparison valid for its effective I/O
  // mode — files mode allows only file_diff/custom_evaluator, stdin mode
  // never file_diff (the server 400s violations; this keeps the draft
  // coherent so the select never shows a value outside its options). Runs on
  // statement-mode changes; after prefill it is a no-op (stored data is
  // already valid). Converges in one extra pass (writes only when invalid).
  $effect(() => {
    const stmtMode = io_mode;
    for (const sub of subtasks) {
      const eff = sub.io_mode ?? stmtMode;
      if (eff === 'files') {
        if (sub.comparison !== 'file_diff' && sub.comparison !== 'custom_evaluator') {
          sub.comparison = 'file_diff';
        }
      } else if (sub.comparison === 'file_diff') {
        sub.comparison = 'exact';
      }
    }
  });

  onMount(() => {
    // Phase 28: the tag picker's vocabulary (silent failure — the control
    // still accepts free-text creation; the API creates missing tags).
    void api<Tag[]>('/tags')
      .then((list) => (tagVocabulary = list))
      .catch(() => {});

    if (mode === 'edit' && statement) {
      title = statement.title;
      slug = statement.slug;
      statement_md = statement.statement_md;
      language = statement.language;
      io_mode = statement.io_mode;
      // Phase 28: prefill the tags (name + slug ride the DTO) + the
      // difficulty (the select's string state; '' = unset).
      tags = statement.tags.map((t) => ({ name: t.name, slug: t.slug }));
      difficulty = statement.difficulty !== null ? String(statement.difficulty) : '';
      // Phase 20: prefill ALL reference solutions (the API stored up to 5).
      refSolutions = (statement.reference_solutions ?? []).map((s) => ({
        language: s.language,
        source: s.source
      }));
      // Phase 23: prefill the generator fields (the args JSON is shown
      // pretty-printed for editing; it round-trips as parsed JSON).
      generator_source = statement.generator_source ?? '';
      generator_args =
        statement.generator_args !== null && statement.generator_args !== undefined
          ? JSON.stringify(statement.generator_args, null, 2)
          : '';
      subtasks = statement.subtasks.map(draftFromSubtask);
    } else {
      subtasks = [draftFor({ is_example: true }), draftFor()];
    }
  });

  // Phase 23: consume candidate subtasks returned from a generation — they
  // enter the form's subtask state as DRAFT rows (is_example false, the
  // form's default limits, comparison exact — the generated expected output
  // is the reference solutions' agreed stdout, whose natural comparison is
  // exact). The author reviews/edits them and saves via the existing PUT;
  // nothing is auto-saved. The parent clears the prop via the callback; the
  // consumed-array marker makes each batch idempotent even if the effect
  // re-runs before the prop update lands (a fresh array is a fresh batch).
  let consumedCandidates: CandidateSubtask[] | null = null;
  $effect(() => {
    const incoming = pendingCandidates;
    if (!incoming || incoming.length === 0) return;
    if (consumedCandidates === incoming) return;
    consumedCandidates = incoming;
    for (const candidate of incoming) {
      subtasks = [
        ...subtasks,
        draftFor({
          input_text: candidate.input,
          expected_output: candidate.expected_output,
          // Generous budgets for GENERATED rows: the generation pipeline
          // proved the reference solutions run within the generator budget
          // (10 s by default), and the form's tight 100/500 defaults would
          // unfairly decay solvers before the author tunes them. The author
          // reviews/adjusts every candidate before saving.
          time_target_ms: '1000',
          time_limit_ms: '5000'
        })
      ];
    }
    candidatesNotice = `Added ${incoming.length} candidate subtask${incoming.length === 1 ? '' : 's'} from the generator (seed${incoming.length === 1 ? '' : 's'} ${incoming.map((c) => c.seed).join(', ')}) — review and adjust the limits, then save.`;
    onCandidatesAdded?.();
  });

  function addSubtask() {
    subtasks = [...subtasks, draftFor()];
  }

  function removeSubtask(i: number) {
    subtasks = subtasks.filter((_, idx) => idx !== i);
  }

  // Phase 20: reference-solution rows — new rows default to the statement
  // language (the auto-check/validation contract: every solution runs in
  // the statement's language; the lint flags mismatches).
  function addRefSolution() {
    if (refSolutions.length >= MAX_REFERENCE_SOLUTIONS) return;
    refSolutions = [...refSolutions, { language, source: '' }];
  }

  function removeRefSolution(i: number) {
    refSolutions = refSolutions.filter((_, idx) => idx !== i);
  }

  // ---- Phase 23: the lightweight form helpers --------------------------

  /** Bulk paste: parse the textarea into subtask rows (the documented
   *  format — blank-line-separated blocks, the `---` input/expected
   *  separator; #lib/bulk-paste.ts). Rows enter as DRAFTS like every other
   *  addition — nothing is auto-saved. */
  function applyBulkPaste() {
    const cases = parseBulkPaste(bulkPasteText);
    if (cases.length === 0) {
      bulkPasteNotice = 'Nothing to paste — add cases (blank-line-separated blocks; `---` splits input from expected output).';
      return;
    }
    for (const c of cases) {
      subtasks = [
        ...subtasks,
        draftFor({ input_text: c.input, expected_output: c.expected })
      ];
    }
    bulkPasteNotice = null;
    bulkPasteText = '';
  }

  /** Random-case builder: purely client-side (no sandbox) — N random small
   *  inputs within the author's bounds, added as input-only candidate rows
   *  (#lib/random-cases.ts). Expected outputs stay empty — pair them with
   *  the generator/reference solutions or fill them in. */
  function applyRandomCases() {
    const min = Number(randomMin);
    const max = Number(randomMax);
    const values = Math.floor(Number(randomValues));
    const count = Math.floor(Number(randomCount));
    if (
      !Number.isFinite(min) ||
      !Number.isFinite(max) ||
      min > max ||
      !Number.isInteger(values) ||
      values < 1 ||
      values > RANDOM_CASE_MAX_VALUES ||
      !Number.isInteger(count) ||
      count < 1 ||
      count > RANDOM_CASE_MAX_COUNT
    ) {
      randomNotice = `Invalid bounds — ${RANDOM_CASE_MAX_COUNT} cases max, ${RANDOM_CASE_MAX_VALUES} values per case max, min <= max.`;
      return;
    }
    const inputs = generateRandomCases({ min, max, valuesPerCase: values, count });
    if (inputs.length === 0) {
      randomNotice = 'No cases generated — check the bounds.';
      return;
    }
    for (const input of inputs) {
      subtasks = [...subtasks, draftFor({ input_text: input })];
    }
    randomNotice = null;
  }

  /** Insert a starter generator template into the source field (the author
   *  adapts it; docs/TEST-TOOLING.md documents the set). */
  function insertTemplate() {
    const template = GENERATOR_TEMPLATES.find((t) => t.id === templateId);
    if (template) generator_source = template.source;
  }

  function validate(): string | null {
    if (!title.trim()) return 'Title is required';
    if (title.trim().length > 200) return 'Title must be at most 200 characters';
    if (!statement_md.trim()) return 'Statement text is required';

    // Phase 23: the generator args are a JSON document on the wire — an
    // unparseable draft would 400 at the server, so mirror that here.
    if (generator_args.trim()) {
      try {
        JSON.parse(generator_args);
      } catch {
        return 'Generator args must be valid JSON';
      }
    }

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

      // Phase 21: the I/O shape depends on the subtask's effective mode.
      // These are the PRESENCE checks; the detailed files rules (relative
      // paths, no traversal, ≤16 files, ≤64 KiB/file, ≤256 KiB total) are
      // the lint mirror's job (#lib/lint.ts — error severity, blocking).
      if (effIoMode(s) === 'files') {
        if (s.input_files.length === 0 || s.expected_files.length === 0)
          return `${label}: files mode requires at least one input file and one expected file`;
        for (const [side, rows] of [
          ['input file', s.input_files],
          ['expected file', s.expected_files]
        ] as const) {
          for (const row of rows) {
            if (!row.path.trim()) return `${label}: every ${side} needs a path`;
            if (row.content === '') return `${label}: every ${side} needs content`;
          }
        }
        if (s.comparison !== 'file_diff' && s.comparison !== 'custom_evaluator')
          return `${label}: files mode allows only the file_diff or custom_evaluator comparison`;
      } else {
        if (!s.input_text.trim()) return `${label}: input text is required`;
        if (!s.expected_output.trim()) return `${label}: expected output is required`;
      }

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

  // Phase 20: the client lint mirror runs over the draft for instant
  // feedback (the same rules the server checks — #lib/lint.ts). The lint
  // input mirrors the payload: trimmed md, the draft's reference solutions,
  // and the subtask drafts coerced with Number() exactly as buildPayload
  // does. Phase 21: the file rows feed the mirror as base64 FileEntry rows
  // (the same encoding buildPayload submits) and the per-subtask io_mode
  // override is passed through — so the mirror's files-mode rules (paths,
  // sizes, base64, comparison restriction) run over the REAL editor state.
  // The server remains the authority (publish/curation gates).
  const lintInput = $derived<LintDraftInput>({
    statement_md: statement_md.trim(),
    language,
    io_mode,
    reference_solutions: refSolutions.map((r) => ({ language: r.language, source: r.source })),
    subtasks: subtasks.map((s, i) => {
      const filesMode = effIoMode(s) === 'files';
      return {
        position: i,
        is_example: s.is_example,
        weight: Number(s.weight),
        io_mode: s.io_mode,
        input_text: filesMode ? null : s.input_text,
        input_files: filesMode ? s.input_files.map(fileRowToEntry) : null,
        expected_output: filesMode ? null : s.expected_output,
        expected_files: filesMode ? s.expected_files.map(fileRowToEntry) : null,
        time_target_ms: Number(s.time_target_ms),
        time_limit_ms: Number(s.time_limit_ms),
        memory_limit_mb: Number(s.memory_limit_mb),
        comparison: s.comparison
      };
    })
  });
  const lintFindings = $derived(lintStatementDraft(lintInput));
  const lintErrors = $derived(lintFindings.filter((f) => f.severity === 'error'));
  const lintWarnings = $derived(lintFindings.filter((f) => f.severity === 'warning'));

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
          comparison: s.comparison
        };
        // Phase 21: carry a stored per-subtask I/O override through (the
        // form edits the statement-level mode only; prefill keeps overrides).
        if (s.io_mode !== null) item.io_mode = s.io_mode;
        if (effIoMode(s) === 'files') {
          // Files mode: base64-encoded rows (the API/worker wire format) and
          // NO text fields — the server rejects text in files mode.
          item.input_files = s.input_files.map(fileRowToEntry);
          item.expected_files = s.expected_files.map(fileRowToEntry);
        } else {
          // stdin mode: text I/O and NO file fields — the server rejects
          // files in stdin mode.
          item.input_text = s.input_text;
          item.expected_output = s.expected_output;
        }
        if (s.comparison === 'numeric_tolerance') item.tolerance = Number(s.tolerance);
        if (s.comparison === 'custom_evaluator') item.evaluator_source = s.evaluator_source;
        return item;
      })
    };
    if (mode === 'create' && slug.trim()) body.slug = slug.trim();
    // Phase 20: every row goes (the lint blocks empty sources — the API
    // rejects them anyway); zero rows → the field is omitted as before.
    if (refSolutions.length > 0) {
      body.reference_solutions = refSolutions.map((r) => ({
        language: r.language,
        source: r.source
      }));
    }
    // Phase 23: the generator fields travel with the statement (the
    // whitespace-only source normalizes to null — the API's rule; the args
    // parse to the JSON document the server stores as jsonb).
    body.generator_source = generator_source.trim() ? generator_source : null;
    body.generator_args = generator_args.trim() ? JSON.parse(generator_args) : null;
    // Phase 28: the tags ride as NAMES (the API assigns/creates them —
    // case-insensitive dedup, canonical names stored) + the difficulty as
    // the number or null (unset). The PUT is a FULL REPLACEMENT: both
    // fields always travel (the empty set/null clears — the
    // generator_source stance).
    body.tags = tags.map((t) => t.name);
    body.difficulty = difficulty === '' ? null : Number(difficulty);
    return body;
  }

  async function submit() {
    if (locked) return;
    error = null;
    saved = false;
    candidatesNotice = null;
    const v = validate();
    if (v) {
      error = v;
      return;
    }
    // Phase 20: client lint errors block the save (the mirrored rules use
    // the same data + bounds as the server, so a client error is a server
    // 400 — blocking here saves a round trip). Warnings never block.
    if (lintErrors.length > 0) {
      error = `quality lint: ${lintErrors.length} issue(s) must be fixed before saving (see the findings below)`;
      return;
    }
    busy = true;
    try {
      const payload = buildPayload();
      if (mode === 'create') {
        const created = await api<AuthorStatement>('/statements', { method: 'POST', body: payload });
        goto(`/author/statements/${created.slug}/edit`);
      } else if (statement) {
        const updated = await api<AuthorStatement>(`/author/statements/${statement.slug}`, {
          method: 'PUT',
          body: payload
        });
        saved = true;
        setTimeout(() => (saved = false), 4000);
        onSaved?.(updated);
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

  <!-- Phase 28: the difficulty select (the spec's 1–5 scale + "Unset" —
       the API's nullable column) + the tag control (chips fed by
       GET /api/tags + free-text creation; the API assigns/creates by
       name). Both save with the statement via the existing POST/PUT. -->
  <div class="form-field">
    <Select bind:value={difficulty} options={DIFFICULTY_OPTIONS} label="Difficulty (optional)" />
  </div>

  <div class="form-field">
    <TagInput
      bind:selected={tags}
      available={tagVocabulary}
      max={MAX_TAGS_PER_STATEMENT}
      label="Tags (optional)"
      help="Assign existing tags or create new ones — up to {MAX_TAGS_PER_STATEMENT} per statement. Tags power the /tags pages and the browse tag filter."
    />
  </div>

  <details class="ref-details">
    <summary>Reference solutions (optional — up to {MAX_REFERENCE_SOLUTIONS})</summary>
    <p class="muted field-help">
      Used by validation and the curation auto-check (run against every subtask,
      the example included). Never shown to users, even in the example subtask.
      Every solution must use the statement's language.
    </p>
    {#each refSolutions as ref, i (i)}
      <div class="ref-row">
        <div class="sub-head">
          <span class="ref-label">Solution {i + 1}</span>
          <Button variant="ghost" size="sm" onclick={() => removeRefSolution(i)}>Remove</Button>
        </div>
        <div class="row">
          <Select bind:value={ref.language} options={LANGUAGE_OPTIONS} label="Language" />
        </div>
        <div class="form-field">
          <Textarea bind:value={ref.source} label="Source" rows={5} placeholder="# reference implementation" />
        </div>
      </div>
    {/each}
    <div class="add-subtask">
      <Button
        variant="secondary"
        size="sm"
        disabled={refSolutions.length >= MAX_REFERENCE_SOLUTIONS}
        onclick={addRefSolution}
      >
        + Add reference solution
      </Button>
    </div>
  </details>

  {#if mode === 'edit'}
    <!-- Phase 23: the test-generator fields — saved with the statement via
      the existing PUT; the GENERATE/STRESS actions live on the edit page's
      GeneratorPanel (they need the stored statement). The generator is a
      Python program run in the sandbox per seed: it reads a seed from
      argv[1] and prints one subtask's stdin input to stdout. -->
    <details class="ref-details">
      <summary>Test generator (optional)</summary>
      <p class="muted field-help">
        A Python program that reads a seed from argv[1] and prints one subtask's
        stdin input. The "Generate tests" action on this page runs it per seed
        in the sandbox and computes expected outputs through your reference
        solutions — candidates come back into the form for review (never
        auto-saved). Files-mode statements are not supported (the generator
        produces stdin inputs). Save the statement first — generation runs the
        STORED generator.
      </p>
      <div class="form-field">
        <Textarea
          bind:value={generator_source}
          label="Generator source (Python)"
          rows={7}
          placeholder={'import random, sys\n\nseed = int(sys.argv[1])\nrandom.seed(seed)\nprint(random.randint(1, 100), random.randint(1, 100))'}
        />
      </div>
      <div class="form-field">
        <Input
          bind:value={generator_args}
          label="Generator args (JSON, optional)"
          type="text"
          placeholder="an arbitrary JSON document — your generator reads it at argv[2]"
        />
        <p class="muted field-help">
          An arbitrary JSON document handed to the generator as a JSON file at
          argv[2] (≤16 KiB).
        </p>
      </div>
      <div class="row">
        <Select
          bind:value={templateId}
          options={GENERATOR_TEMPLATES.map((t) => ({ value: t.id, label: t.label }))}
          label="Starter template"
        />
        <div class="template-insert">
          <Button variant="secondary" size="sm" onclick={insertTemplate} title="Replace the generator source with the selected template">
            Insert template
          </Button>
        </div>
      </div>
      <p class="muted field-help template-help">
        {GENERATOR_TEMPLATES.find((t) => t.id === templateId)?.description ?? ''}
      </p>
    </details>
  {/if}

  <h3 class="subtasks-heading">Subtasks</h3>

  {#if mode === 'edit'}
    <!-- Phase 23: the lightweight form helpers — bulk paste + the random-case
      builder (purely client-side). Both add DRAFT rows; nothing is saved
      until the author saves. -->
    <details class="helper-details">
      <summary>Case helpers</summary>
      <div class="helper-grid">
        <div class="helper-block">
          <h4>Bulk paste</h4>
          <p class="muted field-help">
            Paste multiple cases: blank-line-separated blocks; a
            <code>---</code> line splits a block's input from its expected
            output; a block without <code>---</code> is input-only. Cases with
            blank lines inside need the generator or the per-case editors.
          </p>
          <Textarea bind:value={bulkPasteText} label="Cases" rows={5} placeholder={'1 2\n---\n3\n\n10 20\n---\n30'} />
          <div class="add-subtask">
            <Button variant="secondary" size="sm" onclick={applyBulkPaste}>Parse &amp; add cases</Button>
          </div>
          {#if bulkPasteNotice}
            <p class="helper-notice">{bulkPasteNotice}</p>
          {/if}
        </div>
        <div class="helper-block">
          <h4>Random cases (client-side)</h4>
          <p class="muted field-help">
            Generate random small inputs within your bounds — no sandbox. Each
            case is one line of space-separated integers; expected outputs
            stay empty (fill them in, or generate them via the generator).
          </p>
          <div class="row">
            <Input bind:value={randomMin} label="Min" type="number" />
            <Input bind:value={randomMax} label="Max" type="number" />
          </div>
          <div class="row">
            <Input bind:value={randomValues} label="Values per case" type="number" min="1" max={RANDOM_CASE_MAX_VALUES} />
            <Input bind:value={randomCount} label="How many" type="number" min="1" max={RANDOM_CASE_MAX_COUNT} />
          </div>
          <div class="add-subtask">
            <Button variant="secondary" size="sm" onclick={applyRandomCases}>Add random cases</Button>
          </div>
          {#if randomNotice}
            <p class="helper-notice">{randomNotice}</p>
          {/if}
        </div>
      </div>
    </details>
  {/if}

  {#if candidatesNotice}
    <Alert tone="info">{candidatesNotice}</Alert>
  {/if}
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
        <Select
          bind:value={sub.comparison}
          options={comparisonOptionsFor(sub)}
          label="Comparison"
        />
      </div>

      {#if sub.comparison === 'numeric_tolerance'}
        <div class="form-field">
          <Input bind:value={sub.tolerance} label="Tolerance" type="number" min="0.000001" step="any" placeholder="0.001" />
        </div>
      {/if}

      {#if effIoMode(sub) === 'files'}
        <!-- Phase 21: file-mode I/O — path + content rows per side. -->
        <FileRowsEditor
          bind:rows={sub.input_files}
          label="Input files"
          help={`Staged under input/ for the submission. Relative paths only (no ".."), at most ${MAX_FILES_PER_SIDE} files per side, 64 KiB per file, 256 KiB total per side.`}
        />
        <FileRowsEditor
          bind:rows={sub.expected_files}
          label="Expected files"
          help="The expected output/ tree — compared with file_diff (or handed to the custom evaluator)."
        />
      {:else}
        <div class="form-field">
          <Textarea bind:value={sub.input_text} label="Input" rows={3} placeholder="stdin input for this subtask" />
        </div>

        <div class="form-field">
          <Textarea bind:value={sub.expected_output} label="Expected output" rows={3} placeholder="expected stdout" />
        </div>
      {/if}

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

  {#if lintFindings.length > 0}
    {#if lintErrors.length > 0}
      <Alert tone="danger" title="Quality lint — {lintErrors.length} issue(s) must be fixed">
        <ul class="lint-list">
          {#each lintErrors as f, fi (fi)}
            <li><code>{f.code}</code> — {f.message}</li>
          {/each}
        </ul>
      </Alert>
    {/if}
    {#if lintWarnings.length > 0}
      <Alert tone="warning" title="Quality lint — {lintWarnings.length} warning(s)">
        <ul class="lint-list">
          {#each lintWarnings as f, fi (fi)}
            <li><code>{f.code}</code> — {f.message}</li>
          {/each}
        </ul>
      </Alert>
    {/if}
  {/if}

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

  /* Phase 23: the generator section + the case-helper blocks. */
  .template-insert {
    display: flex;
    align-items: flex-end;
    padding-bottom: 2px;
  }
  .template-help {
    margin-top: 2px;
  }
  .helper-details {
    margin-top: var(--space-3);
  }
  .helper-details summary {
    cursor: pointer;
    font-weight: 600;
    font-size: 0.9rem;
  }
  .helper-grid {
    display: grid;
    gap: var(--space-4);
    margin-top: var(--space-3);
  }
  @media (min-width: 720px) {
    .helper-grid {
      grid-template-columns: 1fr 1fr;
    }
  }
  .helper-block h4 {
    margin: 0 0 4px;
    font-size: 0.9rem;
  }
  .helper-notice {
    margin: var(--space-2) 0 0;
    font-size: 0.8rem;
    color: var(--color-danger, #b00020);
  }

  /* Phase 20: reference-solution rows + lint findings. */
  .ref-row {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-3) var(--space-4);
    margin-top: var(--space-3);
    background: var(--color-surface);
  }
  .ref-label {
    font-size: 0.95rem;
    font-weight: 600;
  }
  .lint-list {
    margin: 6px 0 0;
    padding-left: 18px;
    font-size: 0.85rem;
  }
  .lint-list code {
    font-size: 0.8rem;
  }
</style>