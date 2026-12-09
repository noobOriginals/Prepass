// Shared prop types for the Phase 13 UI kit (src/lib/components/ui/).
//
// Conventions across the kit:
//  - Content components take a `children` snippet (Svelte 5 idiom — no slots).
//  - Every component accepts a `class` prop, merged via `cn()` (see cn.ts).
//  - Form controls are two-way bindable (`value = $bindable()`).
//  - Styling is scoped `<style>` per component, consuming the design tokens
//    from src/app.css — no hardcoded palette values.

/** Button visual variants (mirrors the legacy .btn modifiers). */
export type ButtonVariant = 'primary' | 'secondary' | 'danger' | 'ghost';

/** Button sizes. */
export type ButtonSize = 'sm' | 'md';

/** Badge/alert semantic tones — map onto the --color-{tone}-* token pairs. */
export type Tone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info';

/** One tab in a Tabs control. */
export interface TabItem {
  id: string;
  label: string;
  disabled?: boolean;
}

/** One option in a Select control. */
export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

/** One column in a Table — `key` addresses the row value. */
export interface TableColumn {
  key: string;
  label: string;
  align?: 'left' | 'right';
}