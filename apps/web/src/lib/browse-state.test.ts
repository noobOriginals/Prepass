// Phase 22 unit tests for the browse URL-state layer (browse-state.ts).
//
// WHAT THIS COVERS: the pure parse/build logic that makes any browse view
// shareable/bookmarkable — defaults, clamping/coercion of crafted values,
// round-trips and encoding. The page-level wiring (goto replaceState vs
// push, the debounce, the fetch race guard) is browser behavior and stays
// out of scope here — it is covered by the e2e browse-filter step instead.
import { describe, expect, it } from 'vitest';
import {
  buildBrowseApiQuery,
  buildBrowseSearch,
  createBrowseUrlSync,
  DEFAULT_SORT,
  DEFAULT_TAB,
  isDefaultView,
  parseBrowseSearch,
  type BrowseFilters
} from './browse-state';

const BASE: BrowseFilters = {
  tab: DEFAULT_TAB,
  q: '',
  language: '',
  sort: DEFAULT_SORT,
  page: 1,
  favourited: false,
  tag: '',
  difficulty: ''
};

describe('parseBrowseSearch', () => {
  it('defaults every filter when the search is empty', () => {
    expect(parseBrowseSearch('')).toEqual(BASE);
    expect(parseBrowseSearch('?')).toEqual(BASE);
  });

  it('parses the full param set', () => {
    expect(
      parseBrowseSearch(
        '?tab=user_uploaded&q=two+sums&language=cpp&sort=title&page=3&tag=graphs&difficulty=2'
      )
    ).toEqual({
      tab: 'user_uploaded',
      q: 'two sums',
      language: 'cpp',
      sort: 'title',
      page: 3,
      favourited: false,
      tag: 'graphs',
      difficulty: '2'
    });
  });

  it('accepts a leading question mark or not', () => {
    expect(parseBrowseSearch('tab=user_uploaded')).toEqual(
      parseBrowseSearch('?tab=user_uploaded')
    );
  });

  it('clamps an invalid tab to the default (the Tabs component cannot render one)', () => {
    expect(parseBrowseSearch('?tab=bogus').tab).toBe(DEFAULT_TAB);
    expect(parseBrowseSearch('?tab=').tab).toBe(DEFAULT_TAB);
  });

  it('converges an invalid language to "" (all) and an invalid sort to newest', () => {
    expect(parseBrowseSearch('?language=kotlin').language).toBe('');
    expect(parseBrowseSearch('?sort=bogus').sort).toBe(DEFAULT_SORT);
    // The valid values pass through untouched (case matters — the API
    // enum labels are lowercase).
    expect(parseBrowseSearch('?language=go').language).toBe('go');
    expect(parseBrowseSearch('?sort=oldest').sort).toBe('oldest');
  });

  it('clamps nonsense page values to 1', () => {
    for (const raw of ['', '0', '-3', 'abc', '2.9', 'NaN', '1e309']) {
      expect(parseBrowseSearch(`?page=${raw}`).page, `page=${raw}`).toBe(1);
    }
    expect(parseBrowseSearch('?page=7').page).toBe(7);
  });

  it('passes q through verbatim (the API owns trimming + capping)', () => {
    expect(parseBrowseSearch('?q=%20%20hi%20').q).toBe('  hi ');
    expect(parseBrowseSearch('?q=').q).toBe('');
  });

  it('decodes percent-encoded specials in q (shared URLs survive)', () => {
    // "100% & more?/=" encoded by URLSearchParams → decoded back exactly.
    const encoded = new URLSearchParams({ q: '100% & more?/=' }).toString();
    expect(parseBrowseSearch(`?${encoded}`).q).toBe('100% & more?/=');
  });

  // Phase 26: the favourites filter — the exact string `true` or the
  // converged default; a crafted/shared value never errors the page.
  it('parses the favourites filter (only the exact string "true" is on)', () => {
    expect(parseBrowseSearch('?favourited=true').favourited).toBe(true);
    expect(parseBrowseSearch('?favourited=false').favourited).toBe(false);
    expect(parseBrowseSearch('?favourited=TRUE').favourited).toBe(false);
    expect(parseBrowseSearch('?favourited=1').favourited).toBe(false);
    expect(parseBrowseSearch('?favourited=').favourited).toBe(false);
    expect(parseBrowseSearch('').favourited).toBe(false);
  });

  // Phase 28: the tag filter — a slug-shaped value passes through (an
  // unknown-but-well-formed slug is a legitimate EMPTY result, the API's
  // documented decision); a malformed one converges to '' (all).
  it('parses the tag filter (slug-shaped values pass; malformed converge)', () => {
    expect(parseBrowseSearch('?tag=graphs').tag).toBe('graphs');
    expect(parseBrowseSearch('?tag=dynamic-programming').tag).toBe('dynamic-programming');
    expect(parseBrowseSearch('?tag=a1-b2').tag).toBe('a1-b2');
    // Malformed shapes converge to '' (all tags) — the same forgiving
    // convergence as the language/sort whitelists.
    for (const raw of ['', 'Bad-Case', 'has space', 'has_underscore', '-lead', 'trail-', 'a--b', 'ünicode']) {
      expect(parseBrowseSearch(`?tag=${encodeURIComponent(raw)}`).tag, `tag=${raw}`).toBe('');
    }
  });

  // Phase 28: the difficulty filter — the API's 1..=5 whitelist; anything
  // else converges to '' (all). The difficulty SORT joins BROWSE_SORTS.
  it('parses the difficulty filter (1..=5 pass; anything else converges)', () => {
    for (const d of ['1', '2', '3', '4', '5']) {
      expect(parseBrowseSearch(`?difficulty=${d}`).difficulty).toBe(d);
    }
    for (const raw of ['', '0', '6', '-1', '3.5', 'abc', '03', ' 3']) {
      expect(parseBrowseSearch(`?difficulty=${encodeURIComponent(raw)}`).difficulty, `difficulty=${raw}`).toBe('');
    }
    expect(parseBrowseSearch('?sort=difficulty').sort).toBe('difficulty');
    expect(parseBrowseSearch('?sort=Difficulty').sort).toBe(DEFAULT_SORT);
  });
});

describe('buildBrowseSearch', () => {
  it('omits every default (the default view keeps the clean URL)', () => {
    expect(buildBrowseSearch(BASE)).toBe('');
  });

  it('serializes only the non-defaults', () => {
    expect(
      buildBrowseSearch({
        tab: 'user_uploaded',
        q: '',
        language: 'rust',
        sort: 'newest',
        page: 1,
        favourited: false,
        tag: '',
        difficulty: ''
      })
    ).toBe('tab=user_uploaded&language=rust');
    expect(buildBrowseSearch({ ...BASE, q: 'two sums', page: 2 })).toBe('q=two+sums&page=2');
    // Phase 26: the favourites filter serializes as `favourited=true`
    // (the only value the API's whitelist accepts as "on").
    expect(buildBrowseSearch({ ...BASE, favourited: true })).toBe('favourited=true');
    expect(buildBrowseSearch({ ...BASE, favourited: true, page: 2 })).toBe('favourited=true&page=2');
    // Phase 28: the tag + difficulty filters serialize at their
    // non-defaults (defaults omitted — the default view stays `/statements`).
    expect(buildBrowseSearch({ ...BASE, tag: 'graphs' })).toBe('tag=graphs');
    expect(buildBrowseSearch({ ...BASE, difficulty: '3' })).toBe('difficulty=3');
    expect(buildBrowseSearch({ ...BASE, tag: 'graphs', difficulty: '3', sort: 'difficulty' })).toBe(
      'sort=difficulty&tag=graphs&difficulty=3'
    );
  });

  it('round-trips through parse for every non-default combination', () => {
    const filters: BrowseFilters[] = [
      { ...BASE, tab: 'user_uploaded' },
      { ...BASE, q: 'two sums' },
      { ...BASE, q: '100% _ \\ &' },
      { ...BASE, language: 'go' },
      { ...BASE, sort: 'oldest' },
      { ...BASE, sort: 'title' },
      { ...BASE, sort: 'difficulty' },
      { ...BASE, page: 42 },
      {
        tab: 'user_uploaded',
        q: 'sum',
        language: 'c',
        sort: 'title',
        page: 3,
        favourited: false,
        tag: '',
        difficulty: ''
      },
      { ...BASE, favourited: true },
      // Phase 28: the tag + difficulty filters round-trip (including
      // combined with the other filters + the difficulty sort).
      { ...BASE, tag: 'graphs' },
      { ...BASE, tag: 'dynamic-programming' },
      { ...BASE, difficulty: '5' },
      { ...BASE, tag: 'graphs', difficulty: '2', sort: 'difficulty', page: 2 }
    ];
    for (const f of filters) {
      expect(parseBrowseSearch(buildBrowseSearch(f)), JSON.stringify(f)).toEqual(f);
    }
  });
});

describe('buildBrowseApiQuery', () => {
  it('always carries category/page/per_page; filters ride only when set', () => {
    expect(buildBrowseApiQuery(BASE, 20)).toBe('category=curated&page=1&per_page=20');
    expect(buildBrowseApiQuery({ ...BASE, q: 'a b', language: 'cpp', sort: 'title', page: 2 }, 50)).toBe(
      'category=curated&page=2&per_page=50&q=a+b&language=cpp&sort=title'
    );
    // Phase 26: the favourites filter rides the API query (only when on).
    expect(buildBrowseApiQuery({ ...BASE, favourited: true }, 20)).toBe(
      'category=curated&page=1&per_page=20&favourited=true'
    );
    // Phase 28: the tag (slug) + difficulty filters ride the API query too
    // (omitted at their defaults — the API's absent = no filter).
    expect(buildBrowseApiQuery({ ...BASE, tag: 'graphs' }, 20)).toBe(
      'category=curated&page=1&per_page=20&tag=graphs'
    );
    expect(buildBrowseApiQuery({ ...BASE, difficulty: '4' }, 20)).toBe(
      'category=curated&page=1&per_page=20&difficulty=4'
    );
    expect(
      buildBrowseApiQuery({ ...BASE, tag: 'graphs', difficulty: '2', sort: 'difficulty' }, 20)
    ).toBe('category=curated&page=1&per_page=20&sort=difficulty&tag=graphs&difficulty=2');
  });

  it('the API query round-trips q through URLSearchParams encoding', () => {
    const q = 'a&b=c #d/e?f';
    const query = buildBrowseApiQuery({ ...BASE, q }, 20);
    const round = new URLSearchParams(query).get('q');
    expect(round).toBe(q);
  });
});

describe('isDefaultView', () => {
  it('is true only for the untouched default view', () => {
    expect(isDefaultView(BASE)).toBe(true);
    expect(isDefaultView({ ...BASE, q: 'x' })).toBe(false);
    expect(isDefaultView({ ...BASE, tab: 'user_uploaded' })).toBe(false);
    expect(isDefaultView({ ...BASE, language: 'python' })).toBe(false);
    expect(isDefaultView({ ...BASE, sort: 'oldest' })).toBe(false);
    expect(isDefaultView({ ...BASE, page: 2 })).toBe(false);
    expect(isDefaultView({ ...BASE, favourited: true })).toBe(false);
    // Phase 28: the tag + difficulty filters count as non-default.
    expect(isDefaultView({ ...BASE, tag: 'graphs' })).toBe(false);
    expect(isDefaultView({ ...BASE, difficulty: '3' })).toBe(false);
  });
});

// The self-write guard (Phase 22 review — the tab/filter race). These pin
// the RACE SEMANTICS purely: while a self-initiated write is in flight,
// page.url lags the controls, and a naive no-op guard would revert the
// latest selection when the landing effect re-syncs from the stale url.
describe('createBrowseUrlSync — self-write guard', () => {
  /** A guard whose navigate callback records the writes it was asked to
   * perform (the page injects its real goto). */
  function makeSync() {
    const writes: Array<{ search: string; replace: boolean }> = [];
    const sync = createBrowseUrlSync((search, replace) => {
      writes.push({ search, replace });
    });
    return { sync, writes };
  }

  it('no-ops when the URL already reflects the controls', () => {
    const { sync, writes } = makeSync();
    expect(sync.write(BASE, '', false)).toBe(false);
    expect(writes).toHaveLength(0);
    expect(sync.pending).toBeNull();
  });

  it('writes when the controls differ from the URL', () => {
    const { sync, writes } = makeSync();
    expect(sync.write({ ...BASE, tab: 'user_uploaded' }, '', false)).toBe(true);
    expect(writes).toEqual([{ search: 'tab=user_uploaded', replace: false }]);
    expect(sync.pending).toBe('tab=user_uploaded');
  });

  it('no-ops when the in-flight write already targets the same search', () => {
    const { sync, writes } = makeSync();
    sync.write({ ...BASE, language: 'go' }, '', false);
    // A second identical request while the first is in flight: the in-flight
    // write already lands it — skipping is correct (no duplicate history
    // entry / navigation).
    expect(sync.write({ ...BASE, language: 'go' }, '', false)).toBe(false);
    expect(writes).toHaveLength(1);
  });

  it('THE RACE: a selection back to the stale-URL state while a write is in flight is a REAL write', () => {
    const { sync, writes } = makeSync();
    // ArrowRight: select user_uploaded → the write is in flight; page.url
    // still lags at ''.
    sync.write({ ...BASE, tab: 'user_uploaded' }, '', false);
    // ArrowLeft (inside the navigation window): the controls are back to
    // the default — `next === current` against the STALE url. The naive
    // guard would no-op here and the landing effect would revert the tab;
    // the guard must issue the real write (the new navigation supersedes
    // the in-flight one — last selection wins).
    expect(sync.write(BASE, '', false)).toBe(true);
    expect(writes).toEqual([
      { search: 'tab=user_uploaded', replace: false },
      { search: '', replace: false }
    ]);
    expect(sync.pending).toBe('');
  });

  it('landed() clears the marker — the next no-op compares against truth', () => {
    const { sync, writes } = makeSync();
    sync.write({ ...BASE, tab: 'user_uploaded' }, '', false);
    // The write landed: page.url is now '?tab=user_uploaded' (truth).
    sync.landed();
    expect(sync.pending).toBeNull();
    // The controls match the landed url → no-op (no redundant navigation).
    expect(sync.write({ ...BASE, tab: 'user_uploaded' }, 'tab=user_uploaded', false)).toBe(false);
    expect(writes).toHaveLength(1);
  });

  it('forceWrite issues unconditionally and marks the write in-flight', () => {
    const { sync, writes } = makeSync();
    sync.forceWrite('tab=user_uploaded', true);
    expect(writes).toEqual([{ search: 'tab=user_uploaded', replace: true }]);
    expect(sync.pending).toBe('tab=user_uploaded');
    // …and the marker guards a racing selection exactly like write() does.
    expect(sync.write(BASE, '', false)).toBe(true);
    expect(writes).toHaveLength(2);
  });

  it('converges: the full ArrowRight+ArrowLeft trace — last selection wins, no loop', () => {
    const { sync, writes } = makeSync();
    // Mount: default view, url ''.
    sync.landed();
    // ArrowRight + ArrowLeft inside ONE navigation window.
    sync.write({ ...BASE, tab: 'user_uploaded' }, '', false);
    sync.write(BASE, '', false);
    // The last navigation (the default view) lands.
    sync.landed();
    // Exactly two writes were issued (the superseded one included), the
    // LAST targets the settled state, and the marker is clear — a further
    // identical write no-ops (convergence, no infinite loop).
    expect(writes).toEqual([
      { search: 'tab=user_uploaded', replace: false },
      { search: '', replace: false }
    ]);
    expect(sync.pending).toBeNull();
    expect(sync.write(BASE, '', false)).toBe(false);
    expect(writes).toHaveLength(2);
  });

  // Phase 28 inheritance (the Phase 22 rule): the tag + difficulty
  // filters + the difficulty sort ride the SAME guard — a control write
  // serializes through buildBrowseSearch exactly like every other filter,
  // and the race semantics (last selection supersedes an in-flight write)
  // apply to them unchanged.
  it('the Phase 28 filters ride the guard: writes serialize + supersede like any filter', () => {
    const { sync, writes } = makeSync();
    // A tag selection issues the canonical search (defaults omitted).
    expect(sync.write({ ...BASE, tag: 'graphs' }, '', false)).toBe(true);
    expect(writes).toEqual([{ search: 'tag=graphs', replace: false }]);
    // A difficulty selection made inside the navigation window is a REAL
    // write (the guard supersedes — the naive page.url comparison would
    // no-op against the stale url and the landing effect would revert).
    expect(sync.write({ ...BASE, tag: 'graphs', difficulty: '3' }, '', false)).toBe(true);
    expect(writes).toEqual([
      { search: 'tag=graphs', replace: false },
      { search: 'tag=graphs&difficulty=3', replace: false }
    ]);
    // The difficulty sort rides too.
    sync.landed();
    expect(sync.write({ ...BASE, sort: 'difficulty', tag: 'graphs' }, 'tag=graphs', false)).toBe(
      true
    );
    expect(writes[2]).toEqual({ search: 'sort=difficulty&tag=graphs', replace: false });
  });

  it('converges: coercion forceWrite → landed → identical write no-ops', () => {
    const { sync, writes } = makeSync();
    // Crafted url '?tab=bogus' → parse clamps to the default → canonical ''.
    sync.forceWrite('', true);
    sync.landed();
    // The re-run re-parses the canonical url: canonical === raw → no
    // further coercion, and an identical control write no-ops.
    expect(sync.write(BASE, '', false)).toBe(false);
    expect(writes).toEqual([{ search: '', replace: true }]);
  });
});