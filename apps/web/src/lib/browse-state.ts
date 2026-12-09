// Browse URL state (Phase 22) — the pure parse/build layer behind the
// browse page's shareable filter state.
//
// The URL query string is the SINGLE source of truth for the browse
// filters (tab/q/language/sort/page — Phase 26 added `favourited`,
// Phase 28 added `tag` + `difficulty` + the difficulty sort); the page's
// controls write to it and a fetch effect reads from it, so back/forward
// navigation and shared links restore the exact view. This module owns the
// mapping so the behavior is unit-testable without a browser
// (browse-state.test.ts).
//
// Conventions:
//   * Defaults are OMITTED from the serialized form — a default view keeps
//     the clean `/statements` URL; only non-defaults appear.
//   * `tab` and `page` are clamped to renderable values (an invalid tab
//     cannot be rendered by the Tabs component); `q` passes through as-is
//     (the API trims + caps it); `language`/`sort` are validated against
//     the API's whitelists — an invalid value converges to the default
//     (the page coerces the URL to the canonical form, so a crafted/shared
//     bad URL self-heals instead of erroring).

export const BROWSE_TABS = ['curated', 'user_uploaded'] as const;
export type BrowseTab = (typeof BROWSE_TABS)[number];
export const DEFAULT_TAB: BrowseTab = 'curated';

/** The language whitelist — must mirror the API's `?language=` validation
 * (handlers/statements.rs `parse_language_filter`) and the `Language` type. */
export const BROWSE_LANGUAGES = ['python', 'cpp', 'java', 'rust', 'c', 'go'] as const;

// Phase 28: the difficulty sort joined the whitelist (the spec's "browse
// filter/sort" — ascending, unset last; the API's order is the authority).
export const BROWSE_SORTS = ['newest', 'oldest', 'title', 'difficulty'] as const;
export type BrowseSort = (typeof BROWSE_SORTS)[number];
export const DEFAULT_SORT: BrowseSort = 'newest';

/** The difficulty filter whitelist — the API's 1..=5 scale (the spec's).
 *  Mirrors the API's `?difficulty=` validation (handlers/statements.rs
 *  `parse_difficulty_filter`); anything else converges to '' (all). */
export const BROWSE_DIFFICULTIES = ['1', '2', '3', '4', '5'] as const;

/** A tag slug's shape — the API's auto-generated slugs are lowercase
 *  alphanumeric with single hyphens (validation.rs `generate_slug`). A
 *  crafted URL carrying anything else converges to '' (all tags) — the
 *  same forgiving convergence as the language/sort whitelists. */
const TAG_SLUG_RE = /^[a-z0-9]+(-[a-z0-9]+)*$/;

export interface BrowseFilters {
  /** The tab/category — always one of BROWSE_TABS. */
  tab: BrowseTab;
  /** Raw search term (the page's input draft; the API trims + caps it). */
  q: string;
  /** Language filter — '' means "all"; always one of BROWSE_LANGUAGES otherwise. */
  language: string;
  /** Sort key — always one of BROWSE_SORTS. */
  sort: BrowseSort;
  /** 1-based page — always >= 1. */
  page: number;
  /** Phase 26: restrict to the caller's favourites. Only ever written as
   *  `?favourited=true` (anything else parses to false — the URL converges
   *  like every other filter). Meaningful for authenticated users; the API
   *  answers an EMPTY page for anonymous callers (documented decision — the
   *  page shows a sign-in hint instead of an error). */
  favourited: boolean;
  /** Phase 28: the tag filter — a tag SLUG (the `/tags/{slug}` route key;
   *  the API's documented decision: slugs only, names are not accepted).
   *  '' means "all tags"; a well-formed but UNKNOWN slug stays (the API
   *  answers an EMPTY page — the favourites-anonymous precedent), a
   *  malformed one converges to ''. */
  tag: string;
  /** Phase 28: the difficulty filter — '' means "all"; always one of
   *  BROWSE_DIFFICULTIES otherwise. */
  difficulty: string;
}

/** The builder accepts the plain-string shape of the filters (the page's
 * control state is strings until parsed); [`parseBrowseSearch`] returns the
 * narrowed [`BrowseFilters`], which is assignable to this shape. */
export interface BrowseFiltersInput {
  tab: string;
  q: string;
  language: string;
  sort: string;
  page: number;
  favourited: boolean;
  tag: string;
  difficulty: string;
}

/** True when no filter differs from the default view (drives the
 * "Clear filters" affordance + the empty-state copy). Accepts the plain
 * string shape — the page's control state is strings until parsed. */
export function isDefaultView(f: BrowseFiltersInput): boolean {
  return (
    f.tab === DEFAULT_TAB &&
    f.q === '' &&
    f.language === '' &&
    f.sort === DEFAULT_SORT &&
    f.page === 1 &&
    !f.favourited &&
    f.tag === '' &&
    f.difficulty === ''
  );
}

/** Parse a `location.search` string (with or without the leading '?') into
 * fully-clamped filters. Never throws; unknown/invalid values converge to
 * the documented defaults. */
export function parseBrowseSearch(search: string): BrowseFilters {
  const params = new URLSearchParams(search.startsWith('?') ? search.slice(1) : search);

  const rawTab = params.get('tab');
  const tab: BrowseTab = (BROWSE_TABS as readonly string[]).includes(rawTab ?? '')
    ? (rawTab as BrowseTab)
    : DEFAULT_TAB;

  const q = params.get('q') ?? '';

  const rawLanguage = params.get('language');
  const language =
    rawLanguage !== null && (BROWSE_LANGUAGES as readonly string[]).includes(rawLanguage)
      ? rawLanguage
      : '';

  const rawSort = params.get('sort');
  const sort: BrowseSort = (BROWSE_SORTS as readonly string[]).includes(rawSort ?? '')
    ? (rawSort as BrowseSort)
    : DEFAULT_SORT;

  // Page: a pure digit string only — anything else (missing, 0, negative,
  // float, exponent, garbage) converges to 1; huge values are capped so a
  // crafted URL can never produce an unserializable page number.
  const rawPage = params.get('page') ?? '';
  const page = /^\d+$/.test(rawPage)
    ? Math.min(Math.max(1, Number.parseInt(rawPage, 10)), 1_000_000)
    : 1;

  // Phase 26: the favourites filter — the exact string `true` (the only
  // value the UI + the API's filter accept); anything else converges to
  // false, like every other crafted value.
  const favourited = params.get('favourited') === 'true';

  // Phase 28: the tag filter — a slug-shaped value passes through (an
  // unknown-but-well-formed slug is a legitimate EMPTY result, the API's
  // documented decision); a malformed one converges to '' (all), like
  // every other crafted value.
  const rawTag = params.get('tag') ?? '';
  const tag = TAG_SLUG_RE.test(rawTag) ? rawTag : '';

  // Phase 28: the difficulty filter — the API's 1..=5 whitelist; anything
  // else converges to '' (all).
  const rawDifficulty = params.get('difficulty');
  const difficulty =
    rawDifficulty !== null && (BROWSE_DIFFICULTIES as readonly string[]).includes(rawDifficulty)
      ? rawDifficulty
      : '';

  return { tab, q, language, sort, page, favourited, tag, difficulty };
}

/** Serialize filters to a `location.search` string WITHOUT the leading '?'.
 * Defaults are omitted so the default view stays `/statements`. Inverse of
 * [`parseBrowseSearch`] for every value parse accepts (round-trip pinned
 * by the tests). */
export function buildBrowseSearch(f: BrowseFiltersInput): string {
  const params = new URLSearchParams();
  if (f.tab !== DEFAULT_TAB) params.set('tab', f.tab);
  if (f.q !== '') params.set('q', f.q);
  if (f.language !== '') params.set('language', f.language);
  if (f.sort !== DEFAULT_SORT) params.set('sort', f.sort);
  if (f.favourited) params.set('favourited', 'true');
  // Phase 28: the tag + difficulty filters ride the same serialization
  // (defaults omitted — the default view stays `/statements`).
  if (f.tag !== '') params.set('tag', f.tag);
  if (f.difficulty !== '') params.set('difficulty', f.difficulty);
  if (f.page !== 1) params.set('page', String(f.page));
  return params.toString();
}

/** Build the API query string for a filter set (the `/statements?...`
 * part — `category` is the API's name for the tab). Filters that equal
 * their API default are omitted; `q`/`language`/`sort` ride through
 * URLSearchParams encoding. */
export function buildBrowseApiQuery(f: BrowseFiltersInput, perPage: number): string {
  const params = new URLSearchParams();
  params.set('category', f.tab);
  params.set('page', String(f.page));
  params.set('per_page', String(perPage));
  if (f.q !== '') params.set('q', f.q);
  if (f.language !== '') params.set('language', f.language);
  if (f.sort !== DEFAULT_SORT) params.set('sort', f.sort);
  // Phase 26: the favourites filter rides the API query too (only the
  // `true` value — the API's whitelist is true|false; false = no filter).
  if (f.favourited) params.set('favourited', 'true');
  // Phase 28: the tag (slug) + difficulty filters ride the API query too
  // (omitted at their defaults — the API's absent = no filter).
  if (f.tag !== '') params.set('tag', f.tag);
  if (f.difficulty !== '') params.set('difficulty', f.difficulty);
  return params.toString();
}

// ---------------------------------------------------------------- URL-write
// guard (Phase 22 review)

/** The navigate callback the guard drives — the page injects its `goto`
 * (with the history/reset options) so this module stays framework-free. */
export type BrowseNavigate = (search: string, replace: boolean) => void;

/** The self-write guard for browse URL state.
 *
 * WHY IT EXISTS (the Phase 22 review race): while a self-initiated
 * navigation is IN FLIGHT, `page.url` LAGS the controls — it still holds
 * the pre-write URL. A naive `next === current` no-op guard then compares
 * against the STALE url: a second selection made inside the navigation
 * window (e.g. ArrowRight+ArrowLeft on the tabs) can compute a `next` that
 * equals the stale url, skip the write, and when the first navigation
 * lands, the page's fetch effect re-syncs the controls FROM that url —
 * silently reverting the user's latest selection, permanently (nothing
 * re-triggers). `loadSeq`-style fetch guards do NOT help: they order
 * responses, not control state.
 *
 * THE GUARD: track the last self-written search (`pendingSearch`).
 *   * skip a write only when the url ALREADY reflects the controls (no
 *     write in flight) — the classic no-op;
 *   * skip only when the in-flight write ALREADY targets this exact search;
 *   * otherwise treat it as a REAL write — the new navigation supersedes
 *     the in-flight one (kit navigation tokens serialize them), so the
 *     LAST selection is what lands. Convergence: the final `page.url`
 *     reflects the latest selection; the effect's control re-sync from it
 *     is then correct by construction.
 *
 * INHERITANCE (Phase 28 tags/difficulty + any future filter): controls
 * must go through `write()` / `landed()` — never compare their target
 * against `page.url` directly. The guard is pure (the navigate callback is
 * injected), so the race semantics are unit-testable without a browser
 * (browse-state.test.ts). */
export function createBrowseUrlSync(navigate: BrowseNavigate) {
  /** The search string of the most recent self-write that has not been
   * reflected in `page.url` yet; null = no write in flight. Non-reactive
   * on purpose: it is only read synchronously by `write`/`landed`. */
  let pendingSearch: string | null = null;

  return {
    /** The in-flight self-write's search (null = none) — exposed for
     * tests/diagnostics; the page itself never reads it. */
    get pending(): string | null {
      return pendingSearch;
    },

    /** Write `filters` to the URL. `currentSearch` is the page's CURRENT
     * `page.url.search` minus the leading '?' (the guard's comparison
     * base). Returns true when a navigation was issued. */
    write(filters: BrowseFiltersInput, currentSearch: string, replace: boolean): boolean {
      const next = buildBrowseSearch(filters);
      if (next === currentSearch && pendingSearch === null) return false;
      if (next === pendingSearch) return false;
      pendingSearch = next;
      navigate(next, replace);
      return true;
    },

    /** Issue a write unconditionally — for callers that have ALREADY
     * established the url differs (the page's canonical-form coercion).
     * Marks it in-flight exactly like `write` does, so a selection racing
     * the coercion write is guarded the same way. */
    forceWrite(search: string, replace: boolean): void {
      pendingSearch = search;
      navigate(search, replace);
    },

    /** A navigation has LANDED (the page's URL effect calls this on every
     * `page.url` change): whatever the landed url is, it is now the truth
     * — the in-flight marker is stale by definition (our write either
     * landed or was superseded) and must not distort the next `write`
     * comparison. */
    landed(): void {
      pendingSearch = null;
    }
  };
}