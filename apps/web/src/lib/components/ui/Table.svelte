<script lang="ts" generics="T">
  // Table (Phase 13 UI kit).
  //
  // Generic over the row type. Two rendering modes:
  //  - Default: `columns` drives <th> labels and each cell renders
  //    `row[column.key]` (stringified; null/undefined → empty).
  //  - Custom: pass a `cell` snippet — it renders the <td> cells for one
  //    row (columns still drive the header row), e.g.
  //    {#snippet cell(row, index)}<td>{row.id}</td>{/snippet}
  //
  // `rowKey` optionally provides stable keys for the row list.
  // `rowClass` (Phase 29) optionally renders a per-row class on the <tr>
  // (the leaderboards' "your rank" highlight — additive, default none).
  import type { Snippet } from 'svelte';
  import { cn } from './cn';
  import type { TableColumn } from './types';

  let {
    columns,
    rows,
    rowKey = undefined,
    rowClass = undefined,
    cell,
    caption = undefined,
    class: className = ''
  }: {
    columns: TableColumn[];
    rows: T[];
    rowKey?: (row: T, index: number) => string;
    /** Optional per-row class (merged onto the <tr>) — Phase 29: the
     *  leaderboard's "your rank" highlight. */
    rowClass?: (row: T, index: number) => string;
    cell?: Snippet<[row: T, index: number]>;
    caption?: string;
    class?: string;
  } = $props();

  // Internal cast keeps the generic row type honest at the API boundary
  // while still allowing key-based default cell rendering.
  function cellValue(row: T, key: string): unknown {
    return (row as Record<string, unknown> | null | undefined)?.[key];
  }
</script>

<table class={cn('pp-table', className)}>
  {#if caption !== undefined}
    <caption>{caption}</caption>
  {/if}
  <thead>
    <tr>
      {#each columns as column (column.key)}
        <th class:pp-table__right={column.align === 'right'}>{column.label}</th>
      {/each}
    </tr>
  </thead>
  <tbody>
    {#each rows as row, i (rowKey ? rowKey(row, i) : i)}
      <tr class={rowClass ? rowClass(row, i) : undefined}>
        {#if cell}
          {@render cell(row, i)}
        {:else}
          {#each columns as column (column.key)}
            <td class:pp-table__right={column.align === 'right'}>
              {String(cellValue(row, column.key) ?? '')}
            </td>
          {/each}
        {/if}
      </tr>
    {/each}
  </tbody>
</table>

<style>
  .pp-table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  .pp-table caption {
    caption-side: top;
    text-align: left;
    color: var(--color-text-muted);
    font-size: var(--text-xs);
    padding-bottom: var(--space-2);
  }
  .pp-table th,
  .pp-table td {
    text-align: left;
    padding: var(--space-2);
    border-bottom: 1px solid var(--color-border);
  }
  .pp-table th {
    font-size: var(--text-2xs);
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--color-text-muted);
  }
  .pp-table tbody tr:last-child td {
    border-bottom: none;
  }
  .pp-table__right {
    text-align: right;
  }
</style>