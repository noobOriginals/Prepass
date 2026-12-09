// Module-scoped unique-id generator for components that need to wire
// <label for> / aria-describedby without the caller supplying an id
// (Input, Textarea, Select, Tabs, Modal). Plain counter — unique per JS
// module instance, which is all accessibility wiring needs.
let counter = 0;

export function uniqueId(prefix: string): string {
  counter += 1;
  return `${prefix}-${counter}`;
}