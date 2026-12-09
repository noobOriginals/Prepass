<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, getToken } from '#lib/api';
  import { me } from '#lib/auth';
  import {
    BROWSE_DIFFICULTIES,
    BROWSE_LANGUAGES,
    BROWSE_SORTS,
    DEFAULT_SORT,
    DEFAULT_TAB,
    buildBrowseApiQuery,
    buildBrowseSearch,
    createBrowseUrlSync,
    isDefaultView,
    parseBrowseSearch,
    type BrowseFilters
  } from '#lib/browse-state';
  import type { AuthUser, Page, StatementSummary, Tag } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    EmptyState,
    Input,
    Pagination,
    Select,
    Skeleton,
    Tabs,
    type SelectOption,
    type TabItem
  } from '#lib/components/ui';

  // Phase 22: shareable browse state. The URL query string is the SINGLE
  // source of truth for the filters (?tab=&q=&language=&sort=&page=,
  // defaults omitted — see #lib/browse-state.ts); every control writes to
  // it and the fetch effect below reads from it, so back/forward navigation
  // and shared/bookmarked links restore the exact view.
  //
  // History semantics (documented decision):
  //   * Search typing is DEBOUNCED (300 ms) and applies on Enter too — and
  //     search updates REPLACE the current history entry (`goto` with
  //     `replace: true`): typing must not spam the back button. One history
  //     entry per search "state", not per keystroke.
  //   * Explicit choices — tab, language, sort, pagination — PUSH history
  //     entries, so back/forward walks through filter states.
  //   * Changing any filter resets to page 1.
  //   * A crafted/shared URL with invalid values (tab/page clamped; an
  //     invalid language/sort converges to the default) is coerced to the
  //     canonical form via a replace navigation — the coercion is not a
  //     user action, so it gets no history entry.
  //   * URL writes are PLAIN gotos with `reset: false` (the pre-Phase-22
  //     behavior: no scroll/focus jumps while typing or filtering). The
  //     page has no load functions, so a client-side goto costs no data
  //     fetch — the fetch effect below is the only data path — and it
  //     updates `page.url` through the standard navigation path (the
  //     `shallow` goto API would NOT: shallow targets live in
  //     `page.shallow`, leaving `page.url` — and this effect — stale).
  //   * Every URL write goes through the SELF-WRITE GUARD
  //     (`createBrowseUrlSync`, #lib/browse-state.ts): while a write is in
  //     flight `page.url` lags the controls, and the guard makes the LAST
  //     selection supersede it instead of no-opping against the stale url
  //     (Phase 22 review race — see the module docs). The search debounce
  //     timer is cancelled on destroy AND on card clicks — an orphaned
  //     timer would otherwise `goto(REPLACE)` the user off the page they
  //     clicked (Phase 22 review hijack).

  const TABS: TabItem[] = [
    { id: 'curated', label: 'Curated' },
    { id: 'user_uploaded', label: 'User-created' }
  ];

  // The "all" entry is an explicit option (repo convention — the admin
  // status filter does the same): a DISABLED placeholder could never be
  // re-selected after picking a language.
  const LANGUAGE_OPTIONS: SelectOption[] = [
    { value: '', label: 'All languages' },
    ...BROWSE_LANGUAGES.map((value) => ({
      value,
      label: value === 'cpp' ? 'C++' : value.charAt(0).toUpperCase() + value.slice(1)
    }))
  ];

  // Built from the shared whitelist (browse-state.ts) so the select can
  // never drift from the API's accepted sort values. Phase 28: the
  // difficulty sort joined the whitelist (ascending, unset last — the
  // API's order is the authority).
  const SORT_LABELS: Record<string, string> = {
    newest: 'Newest first',
    oldest: 'Oldest first',
    title: 'Title (A–Z)',
    difficulty: 'Difficulty (easy first)'
  };
  const SORT_OPTIONS: SelectOption[] = BROWSE_SORTS.map((value) => ({
    value,
    label: SORT_LABELS[value]
  }));

  // Phase 28: the difficulty filter select — the "all" entry is an explicit
  // option (repo convention, like the language select); the values mirror
  // the shared whitelist (browse-state.ts BROWSE_DIFFICULTIES = the API's
  // 1..=5 scale).
  const DIFFICULTY_OPTIONS: SelectOption[] = [
    { value: '', label: 'All difficulties' },
    ...BROWSE_DIFFICULTIES.map((value) => ({ value, label: `Difficulty ${value}` }))
  ];

  // Control state mirrors the URL (the effect below re-syncs it on every
  // URL change — back/forward, shared links, canonicalization).
  let tab = $state<string>(DEFAULT_TAB);
  let qInput = $state('');
  let language = $state('');
  let sort = $state<string>(DEFAULT_SORT);
  let pageNum = $state(1);
  // Phase 26: the favourites filter — the URL is the source of truth like
  // every other filter (it rides the SAME self-write guard; the Phase 22
  // inheritance rule: never compare against page.url directly). Only
  // meaningful for authenticated users — the control renders for them; an
  // anonymous visitor with the param in a shared URL gets the API's empty
  // page + a sign-in hint (the documented decision).
  let favourited = $state(false);
  let authed = $state(false);
  // Phase 28: the tag + difficulty filters — the URL stays the source of
  // truth (they ride the SAME self-write guard; the Phase 22 inheritance
  // rule: never compare against page.url directly). The tag filter is a
  // PICKER fed by GET /api/tags (the documented choice: the vocabulary is
  // the API's, the control writes slugs — the `/tags/{slug}` route key).
  let tag = $state('');
  let difficulty = $state('');
  let tagVocabulary = $state<Tag[]>([]);

  onMount(async () => {
    // The tag picker's vocabulary (public endpoint; a failure leaves the
    // picker at "All tags" — the filter still works via shared URLs).
    try {
      tagVocabulary = await api<Tag[]>('/tags');
    } catch {
      tagVocabulary = [];
    }
    if (getToken()) {
      try {
        const user: AuthUser = await me();
        authed = !!user;
      } catch {
        authed = false;
      }
    }
  });

  // The picker options: "All tags" + the vocabulary by name. A shared URL
  // whose tag is missing from the vocabulary (renamed/removed since the
  // link was shared) still renders: its slug rides as the option (the
  // filter keeps working — the API answers the empty page for unknown
  // slugs, the documented decision).
  const TAG_OPTIONS: SelectOption[] = $derived.by(() => {
    const options: SelectOption[] = [
      { value: '', label: 'All tags' },
      ...tagVocabulary.map((t) => ({ value: t.slug, label: t.name }))
    ];
    if (tag !== '' && !tagVocabulary.some((t) => t.slug === tag)) {
      options.push({ value: tag, label: tag });
    }
    return options;
  });

  let pageData = $state<Page<StatementSummary> | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  const perPage = 20;

  // Non-reactive fetch sequence: a stale response must never overwrite a
  // newer one when navigations overlap (debounced typing + selects).
  let loadSeq = 0;
  let searchTimer: ReturnType<typeof setTimeout> | null = null;

  function currentHref(search: string): string {
    return search ? `/statements?${search}` : '/statements';
  }

  // The URL-write guard (Phase 22 review — the tab/filter race): while a
  // self-initiated goto is IN FLIGHT, `page.url` lags the controls, so a
  // naive no-op guard would skip a real change made inside the navigation
  // window — and the landing effect would then re-sync the controls FROM
  // the stale url, reverting the latest selection permanently. The guard
  // (browse-state.ts — pure + unit-tested, inherited by future browse
  // filters like Phase 28 tags/difficulty) tracks the in-flight write and
  // lets the LAST selection supersede it.
  const urlSync = createBrowseUrlSync((search, replace) => {
    // Plain gotos with `reset: false`: no scroll/focus jumps (the page has
    // no load functions, so this costs no data fetch — the fetch effect
    // below is the only data path).
    void goto(currentHref(search), { replace, reset: false });
  });

  /** Write the control state into the URL through the guard. `replace` =
   * replace the history entry (search typing); otherwise a push (an
   * explicit choice gets a history entry). The guard skips the write only
   * when the url already reflects the controls (or the in-flight write
   * already targets it) — see createBrowseUrlSync. */
  function syncUrl(replace: boolean): void {
    urlSync.write(
      { tab, q: qInput, language, sort, page: pageNum, favourited, tag, difficulty },
      page.url.search.replace(/^\?/, ''),
      replace
    );
  }

  // ---- search input (debounced; Enter applies immediately) ----

  function cancelPendingSearch(): void {
    if (searchTimer) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
  }

  function onSearchInput(): void {
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      searchTimer = null;
      applySearch();
    }, 300);
  }

  function onSearchKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    cancelPendingSearch();
    applySearch();
  }

  function applySearch(): void {
    pageNum = 1;
    syncUrl(true);
  }

  function clearFilters(): void {
    qInput = '';
    language = '';
    sort = DEFAULT_SORT;
    favourited = false;
    tag = '';
    difficulty = '';
    pageNum = 1;
    syncUrl(false);
  }

  // Phase 22 review (orphaned-debounce hijack): the debounce timer must
  // not outlive the component — type into the search box and click a
  // statement card within the 300 ms window, and a timer firing AFTER
  // unmount would `goto(REPLACE)` the user OFF the page they clicked
  // (and the replace entry would make Back unable to return). onDestroy is
  // the repo's cleanup pattern (the results page clears its poll timer the
  // same way); the card links ALSO cancel the timer on click, closing the
  // narrower window where the timer fires while the click's navigation is
  // still in flight (the component has not unmounted yet).
  onDestroy(() => {
    cancelPendingSearch();
  });

  // ---- the fetch effect: URL → controls → API ----

  async function load(filters: BrowseFilters, seq: number): Promise<void> {
    loading = true;
    error = null;
    try {
      const data = await api<Page<StatementSummary>>(
        `/statements?${buildBrowseApiQuery(filters, perPage)}`
      );
      if (seq !== loadSeq) return;
      pageData = data;
    } catch (e) {
      if (seq !== loadSeq) return;
      error = e instanceof Error ? e.message : 'Failed to load statements';
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  $effect(() => {
    const search = page.url.search;

    // A navigation has landed: page.url is the truth again — clear the
    // guard's in-flight marker (our write either landed or was superseded;
    // either way it must not distort the next syncUrl comparison).
    urlSync.landed();

    const filters = parseBrowseSearch(search);

    // Coerce invalid/crafted values to the canonical form (a replace
    // navigation — not a user action, no history entry). forceWrite marks
    // it in-flight EXACTLY like a control write, so a selection racing the
    // coercion is guarded the same way. The re-run re-parses the canonical
    // url and converges (the guard stops the loop).
    const canonical = buildBrowseSearch(filters);
    if (canonical !== search.replace(/^\?/, '')) {
      urlSync.forceWrite(canonical, true);
    }

    // Sync the controls from the URL — this is what makes back/forward and
    // shared links restore the view. A pending debounced search is dropped:
    // the URL it would have written is already superseded.
    if (searchTimer) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
    tab = filters.tab;
    qInput = filters.q;
    language = filters.language;
    sort = filters.sort;
    pageNum = filters.page;
    favourited = filters.favourited;
    tag = filters.tag;
    difficulty = filters.difficulty;

    const seq = ++loadSeq;
    void load(filters, seq);
  });

  // ---- control handlers (every one resets to page 1 except pagination) --

  function onTabChange(): void {
    pageNum = 1;
    syncUrl(false);
  }

  function onLanguageChange(): void {
    pageNum = 1;
    syncUrl(false);
  }

  function onSortChange(): void {
    pageNum = 1;
    syncUrl(false);
  }

  /** Phase 26: toggle the favourites filter — an explicit choice, so it
   * PUSHes a history entry like tab/language/sort (through the guard). */
  function onFavouritedChange(): void {
    favourited = !favourited;
    pageNum = 1;
    syncUrl(false);
  }

  /** Phase 28: the tag + difficulty selects — explicit choices, so they
   * PUSH a history entry like the other selects (through the guard). */
  function onTagChange(): void {
    pageNum = 1;
    syncUrl(false);
  }

  function onDifficultyChange(): void {
    pageNum = 1;
    syncUrl(false);
  }

  function goToPage(n: number): void {
    pageNum = n;
    syncUrl(false);
  }

  const totalPages = $derived(
    pageData ? Math.max(1, Math.ceil(pageData.total / pageData.per_page)) : 1
  );

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:head><title>Browse — Prepass</title></svelte:head>

<h1>Browse statements</h1>
<p class="muted">Everything below is published and safe to read. The example subtask is visible; hidden subtasks never leave the server.</p>

<Tabs tabs={TABS} bind:value={tab} onchange={onTabChange} ariaLabel="Statement categories" />

<div class="filter-bar" role="search" aria-label="Filter statements">
  <div class="filter-field filter-search">
    <Input
      bind:value={qInput}
      label="Search"
      type="search"
      placeholder="Search by title…"
      maxlength={200}
      oninput={onSearchInput}
      onkeydown={onSearchKeydown}
    />
  </div>
  <div class="filter-field filter-select">
    <Select
      options={LANGUAGE_OPTIONS}
      bind:value={language}
      label="Language"
      onchange={onLanguageChange}
    />
  </div>
  <!-- Phase 28: the tag filter — a picker fed by GET /api/tags (the
       documented choice: the vocabulary is the API's, the control writes
       the slug — the /tags/{slug} route key). The URL is the source of
       truth; the write rides the self-write guard like every other filter. -->
  <div class="filter-field filter-select">
    <Select
      options={TAG_OPTIONS}
      bind:value={tag}
      label="Tag"
      onchange={onTagChange}
    />
  </div>
  <div class="filter-field filter-select">
    <Select
      options={DIFFICULTY_OPTIONS}
      bind:value={difficulty}
      label="Difficulty"
      onchange={onDifficultyChange}
    />
  </div>
  <div class="filter-field filter-select">
    <Select
      options={SORT_OPTIONS}
      bind:value={sort}
      label="Sort"
      onchange={onSortChange}
    />
  </div>
  {#if authed}
    <!-- Phase 26: the favourites filter — a pressed-state toggle (the URL
         is the source of truth; the write rides the self-write guard like
         every other filter). Authenticated-only: the filter is meaningless
         without an account (the API answers anonymous callers an empty
         page — the hint below covers a shared URL). -->
    <div class="filter-field filter-favourite">
      <Button
        variant={favourited ? 'primary' : 'secondary'}
        aria-pressed={favourited}
        title="Show only the statements you have favourited"
        onclick={onFavouritedChange}
      >
        <span aria-hidden="true">♥</span> Favourites only
      </Button>
    </div>
  {/if}
</div>

{#if favourited && !authed}
  <Alert tone="info" title="Favourites need an account">
    You're browsing with the favourites filter on, but you're not signed in —
    <a href="/login">sign in</a> to see your favourited statements (or
    <button type="button" class="link-button" onclick={clearFilters}>clear the filter</button>).
  </Alert>
{/if}

{#if loading}
  <p class="sr-only" role="status">Loading…</p>
  <div class="card-list" aria-hidden="true">
    {#each [0, 1, 2] as i (i)}
      <div class="skel-card">
        <Skeleton width="55%" height="18px" />
        <Skeleton width="85%" height="12px" />
        <Skeleton width="40%" height="12px" />
      </div>
    {/each}
  </div>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if !pageData || pageData.items.length === 0}
  {#if !isDefaultView({ tab, q: qInput, language, sort, page: pageNum, favourited, tag, difficulty })}
    <EmptyState
      title="No statements match"
      message="Try a different search term, language or sort — or clear the filters."
    >
      <Button variant="secondary" onclick={clearFilters}>Clear filters</Button>
    </EmptyState>
  {:else}
    <EmptyState
      title="No statements in this tab yet"
      message={tab === 'curated'
        ? 'Curated statements are reviewed by a curator before publishing.'
        : 'No user-created statements have been published yet. Be the first — authors can create their own under the Statements page.'}
    >
      <Button href="/statements/new" variant="secondary">New statement</Button>
    </EmptyState>
  {/if}
{:else}
  <div class="card-list">
    {#each pageData.items as stmt (stmt.slug)}
      <!-- Phase 25: STRETCHED-LINK card. The whole card used to be one
           anchor; the author handle now links to the public profile — and
           nested anchors are invalid HTML (the parser would split them).
           The title anchor keeps the whole-card click behavior via a
           full-card overlay (the standard stretched-link pattern, see the
           .card-item CSS below); the author link sits above the overlay as
           a real link. The e2e selectors (a.card-link + hasText) keep
           matching the title anchor. -->
      <div class="card-item">
        <Card>
          <div class="stmt-head">
            <h3>
              <a
                class="card-link"
                href={`/statements/${stmt.slug}`}
                onclick={cancelPendingSearch}
              >{stmt.title}</a>
            </h3>
            <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
              {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
            </Badge>
          </div>
          <p class="muted stmt-meta">
            {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · by
            <a
              class="author-link"
              href={`/u/${stmt.author_handle}`}
              onclick={cancelPendingSearch}
            >{stmt.author_handle}</a>
            · {formatDate(stmt.created_at)}
          </p>
          <!-- Phase 28 card badges (the documented split): the difficulty
               badge + up to 3 tag links + a "+N more" overflow marker —
               the FULL tag set lives on the statement page. The tag links
               sit above the stretched-link overlay (the author-link
               pattern); the card itself still opens the statement. -->
          {#if stmt.difficulty !== null || stmt.tags.length > 0}
            <div class="stmt-badges">
              {#if stmt.difficulty !== null}
                <Badge tone="info">Difficulty {stmt.difficulty}/5</Badge>
              {/if}
              {#each stmt.tags.slice(0, 3) as tagRef (tagRef.slug)}
                <a
                  class="tag-link"
                  href={`/tags/${tagRef.slug}`}
                  onclick={cancelPendingSearch}
                >
                  <Badge tone="accent">{tagRef.name}</Badge>
                </a>
              {/each}
              {#if stmt.tags.length > 3}
                <span class="muted more-tags">+{stmt.tags.length - 3} more</span>
              {/if}
            </div>
          {/if}
          <p class="muted stmt-subs">
            1 example subtask (visible) · {stmt.hidden_subtask_count} hidden subtask{stmt.hidden_subtask_count === 1 ? '' : 's'}
          </p>
        </Card>
      </div>
    {/each}
  </div>

  <Pagination bind:page={pageNum} pageCount={totalPages} onchange={goToPage} label="Statements pages" />
{/if}

<style>
  /* Phase 22 filter bar — token-driven, wraps on mobile (375px: the search
     takes the full row, the selects wrap below). */
  .filter-bar {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    align-items: flex-end;
    margin: var(--space-3) 0 var(--space-4);
  }
  .filter-field {
    min-width: 0;
  }
  .filter-search {
    flex: 1 1 220px;
  }
  /* 160px basis: the filter selects (Phase 28: language + tag + difficulty
     + sort) wrap freely — at 375px two still share one row (160+12+160 =
     332 ≤ the 335px content width), the rest wrap below; flex-wrap +
     min-width:0 keep the page scroll-free at any select count. */
  .filter-select {
    flex: 0 1 160px;
  }
  /* Phase 26: the favourites toggle rides the same wrapping filter bar. */
  .filter-favourite {
    display: flex;
    align-items: flex-end;
  }
  .link-button {
    background: none;
    border: none;
    padding: 0;
    font: inherit;
    color: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  .skel-card {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-4) var(--space-5);
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }
  .stmt-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .stmt-head h3 {
    margin: 0;
  }
  .stmt-meta {
    margin: var(--space-2) 0 0;
    font-size: 0.88rem;
  }
  .stmt-subs {
    margin: 4px 0 0;
    font-size: 0.82rem;
  }
  /* Phase 28 card badges: a wrapping row between the meta line and the
     subtask count — difficulty + tag badges (token-driven, both themes). */
  .stmt-badges {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  .more-tags {
    font-size: var(--text-2xs);
  }
  /* Phase 25 stretched-link card: the title anchor's ::after stretches over
     the whole card (clicking anywhere opens the statement — the pre-Phase-25
     whole-card-anchor behavior), while the author link stays a real link
     above the overlay. See the markup comment for the nested-anchor rule. */
  .card-item {
    position: relative;
  }
  .card-item a.card-link::after {
    content: '';
    position: absolute;
    inset: 0;
    z-index: 1;
  }
  .author-link {
    position: relative;
    z-index: 2;
  }
  /* Phase 28: the tag badges link to /tags/{slug} — they sit above the
     stretched-link overlay exactly like the author link (the nested-anchor
     rule: the overlay would otherwise swallow the clicks). */
  .tag-link {
    position: relative;
    z-index: 2;
    text-decoration: none;
  }
</style>