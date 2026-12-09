<script lang="ts">
  // TagInput (Phase 28) — the authoring/curator tag control: chips +
  // suggestions fed by `GET /api/tags` + free-text CREATE (the API's
  // assign-or-create rule — a name that matches no existing tag is created
  // case-insensitively-deduped server-side).
  //
  // Documented decisions (the Phase 28 handoff):
  //   * CHIPS input (not a plain select): authors assign EXISTING tags and
  //     create NEW ones in the same control (the spec's "authors assign/
  //     create"); the suggestions list is the `/api/tags` vocabulary.
  //   * Client mirrors of the API bounds (the server remains the authority):
  //     the per-statement cap (`max`, the API's ≤10) + the 50-char name cap.
  //   * Case-insensitive dedup on add (the API's create rule — the first
  //     casing wins server-side; the control simply never adds a variant).
  //   * Free-text creation is explicit: when the draft matches no existing
  //     tag, a "Create …" option leads the suggestion list.
  //
  // Controlled via `bind:selected` — the parent owns the state (the
  // StatementForm's payload + the curation review page's approve override
  // both read it). `slug` rides along for tags that already exist (the
  // `/tags/{slug}` route key); created tags carry none until the API
  // responds (the payload sends NAMES only — the slug is the server's).
  import { Badge } from '#lib/components/ui';
  import { uniqueId } from '#lib/components/ui/ids';
  import type { Tag } from '#lib/types';

  /** A selected tag draft — `slug` is present for existing tags, absent
   *  for free-text creations (the API generates it). */
  export interface TagDraft {
    name: string;
    slug?: string;
  }

  let {
    selected = $bindable([] as TagDraft[]),
    available = [] as Tag[],
    max = 10,
    label = 'Tags',
    help = undefined,
    disabled = false,
    id = undefined
  }: {
    selected?: TagDraft[];
    /** The suggestion vocabulary (GET /api/tags) — may be empty (the
     *  control still accepts free-text creation). */
    available?: Tag[];
    /** The per-statement cap (the API's MAX_TAGS_PER_STATEMENT). */
    max?: number;
    label?: string;
    help?: string;
    disabled?: boolean;
    id?: string;
  } = $props();

  // Stable id for the label/input wiring (the kit's uniqueId pattern).
  const instanceId = uniqueId('pp-taginput');
  const inputId = `${instanceId}-input`;
  const listId = `${instanceId}-list`;

  const MAX_NAME_LEN = 50;

  let draft = $state('');
  let open = $state(false);
  let highlight = $state(0);
  let localError = $state<string | null>(null);

  const atCap = $derived(selected.length >= max);

  /** The selected names, lowercased — the case-insensitive dedup mirror. */
  function isSelected(name: string): boolean {
    const lower = name.toLowerCase();
    return selected.some((t) => t.name.toLowerCase() === lower);
  }

  /** The suggestion list: matching available tags (selected ones excluded).
   *  A "Create" option leads ONLY when nothing matches — a prefix of an
   *  existing tag offers the existing tag, not a near-duplicate create;
   *  and a draft that exactly matches an existing tag (selected ones
   *  INCLUDED — a case-variant of a selection is a duplicate, never a
   *  create) never offers one. */
  const suggestions = $derived.by(() => {
    const q = draft.trim().toLowerCase();
    const matches = available
      .filter((t) => !isSelected(t.name))
      .filter((t) => q === '' || t.name.toLowerCase().includes(q))
      .slice(0, 8);
    const existsSomewhere =
      q !== '' &&
      (available.some((t) => t.name.toLowerCase() === q) ||
        selected.some((t) => t.name.toLowerCase() === q));
    const options: Array<{ kind: 'existing'; tag: Tag } | { kind: 'create'; name: string }> = [];
    if (q !== '' && matches.length === 0 && !existsSomewhere) {
      options.push({ kind: 'create', name: draft.trim() });
    }
    for (const tag of matches) {
      options.push({ kind: 'existing', tag });
    }
    return options;
  });

  function openList(): void {
    if (atCap || disabled) return;
    open = true;
    highlight = 0;
  }

  function closeList(): void {
    open = false;
  }

  function addName(name: string): void {
    const trimmed = name.trim();
    if (trimmed === '') return;
    if (trimmed.length > MAX_NAME_LEN) {
      localError = `Tag names must be at most ${MAX_NAME_LEN} characters`;
      return;
    }
    if (isSelected(trimmed)) {
      // The case-insensitive dedup mirror — a variant of an existing
      // selection is simply not added (the API would dedup it anyway).
      localError = null;
      draft = '';
      closeList();
      return;
    }
    if (selected.length >= max) {
      localError = `At most ${max} tags per statement`;
      return;
    }
    localError = null;
    const existing = available.find((t) => t.name.toLowerCase() === trimmed.toLowerCase());
    selected = [
      ...selected,
      existing ? { name: existing.name, slug: existing.slug } : { name: trimmed }
    ];
    draft = '';
    closeList();
  }

  function removeTag(i: number): void {
    selected = selected.filter((_, idx) => idx !== i);
    localError = null;
  }

  function onInputKeydown(event: KeyboardEvent): void {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (!open) {
        openList();
        return;
      }
      highlight = Math.min(highlight + 1, Math.max(0, suggestions.length - 1));
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (open) highlight = Math.max(highlight - 1, 0);
    } else if (event.key === 'Enter') {
      // The form's submit button is type="submit" OUTSIDE this input; the
      // Enter here adds the highlighted suggestion (or the free text) and
      // must not submit the form.
      event.preventDefault();
      if (atCap) return;
      const option = open ? suggestions[highlight] : undefined;
      if (option) {
        if (option.kind === 'create') addName(option.name);
        else addName(option.tag.name);
      } else {
        addName(draft);
      }
    } else if (event.key === 'Escape') {
      closeList();
    }
  }

  function onBlur(): void {
    // Close after the click latency window so a suggestion click lands.
    setTimeout(() => closeList(), 150);
  }
</script>

<div class="tag-input" class:tag-input--disabled={disabled}>
  {#if label !== undefined}
    <label class="pp-field__label" for={inputId}>{label}</label>
  {/if}

  {#if selected.length > 0}
    <ul class="chip-list" aria-label="Selected tags">
      {#each selected as tag, i (i)}
        <li class="chip">
          <Badge tone="accent">{tag.name}</Badge>
          {#if !disabled}
            <button
              type="button"
              class="chip-remove"
              aria-label={`Remove tag ${tag.name}`}
              onclick={() => removeTag(i)}
            >
              ×
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  <div class="entry">
    <input
      bind:value={draft}
      id={inputId}
      type="text"
      class="pp-input"
      placeholder={atCap ? 'Tag limit reached' : 'Add a tag…'}
      disabled={disabled || atCap}
      role="combobox"
      aria-expanded={open && suggestions.length > 0}
      aria-controls={listId}
      aria-autocomplete="list"
      autocomplete="off"
      oninput={() => {
        localError = null;
        openList();
      }}
      onfocus={openList}
      onkeydown={onInputKeydown}
      onblur={onBlur}
    />
    {#if open && suggestions.length > 0 && !disabled && !atCap}
      <ul class="suggestions" id={listId} role="listbox" aria-label="Tag suggestions">
        {#each suggestions as option, i (i)}
          <li>
            <button
              type="button"
              role="option"
              aria-selected={i === highlight}
              class="suggestion"
              class:suggestion--highlight={i === highlight}
              onclick={() => {
                if (option.kind === 'create') addName(option.name);
                else addName(option.tag.name);
              }}
            >
              {#if option.kind === 'create'}
                Create <strong>{option.name}</strong>
              {:else}
                {option.tag.name}
                <span class="muted suggestion-count">
                  {option.tag.statement_count} statement{option.tag.statement_count === 1 ? '' : 's'}
                </span>
              {/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>

  {#if localError}
    <p class="error" role="alert">{localError}</p>
  {/if}
  {#if help !== undefined}
    <p class="muted help">{help}</p>
  {/if}
  <p class="muted counter" aria-hidden="true">{selected.length}/{max}</p>
</div>

<style>
  /* Token-driven (Phase 13 conventions) — both themes ride the tokens;
     the layout wraps on mobile (375px: chips wrap, the input takes the
     full row). */
  .tag-input {
    display: block;
    position: relative;
  }
  .tag-input--disabled {
    opacity: 0.6;
  }
  .pp-field__label {
    display: block;
    font-weight: 600;
    font-size: var(--text-sm);
    margin: 0 0 var(--space-1);
  }
  .chip-list {
    list-style: none;
    margin: 0 0 var(--space-2);
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .chip-remove {
    background: none;
    border: none;
    padding: 0 4px;
    font: inherit;
    font-size: var(--text-md);
    line-height: 1;
    color: var(--color-text-muted);
    cursor: pointer;
    border-radius: var(--radius-sm);
  }
  .chip-remove:hover {
    color: var(--color-text);
  }
  .chip-remove:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
  }
  .entry {
    position: relative;
  }
  .pp-input {
    width: 100%;
    padding: var(--space-2);
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-md);
    font: inherit;
    background: var(--color-surface);
    color: var(--color-text);
    transition: border-color var(--transition-fast) var(--transition-ease);
  }
  .pp-input:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
    border-color: var(--color-accent);
  }
  .pp-input:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }
  .suggestions {
    position: absolute;
    z-index: 30;
    top: calc(100% + 4px);
    left: 0;
    right: 0;
    margin: 0;
    padding: var(--space-1);
    list-style: none;
    background: var(--color-surface);
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-md);
    max-height: 220px;
    overflow-y: auto;
  }
  .suggestion {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: var(--space-3);
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    padding: var(--space-2);
    font: inherit;
    font-size: var(--text-sm);
    color: var(--color-text);
    cursor: pointer;
    border-radius: var(--radius-sm);
  }
  .suggestion--highlight {
    background: var(--color-accent-soft);
  }
  .suggestion:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: calc(-1 * var(--focus-ring-width));
  }
  .suggestion-count {
    font-size: var(--text-2xs);
    white-space: nowrap;
  }
  .error {
    margin: var(--space-2) 0 0;
    font-size: var(--text-sm);
    color: var(--color-danger-text);
  }
  .help {
    margin: var(--space-2) 0 0;
    font-size: var(--text-sm);
  }
  .counter {
    margin: var(--space-1) 0 0;
    font-size: var(--text-2xs);
    text-align: right;
  }
</style>