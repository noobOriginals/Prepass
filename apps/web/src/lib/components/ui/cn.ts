// Tiny class-name joiner (Phase 13 UI kit). Plain string concat — no
// Tailwind, no runtime deps: falsy parts are dropped, the rest joined with
// single spaces. Components call `cn(base, variantClass, props.class)`.
export function cn(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ');
}