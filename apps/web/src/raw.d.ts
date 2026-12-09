// vite/client's ambient types aren't in this project's type chain; declare
// the `?raw` suffix Vite supports natively (theme-script.test.ts reads
// src/app.html through it). Ambient (non-module) declaration file on purpose.
declare module '*?raw' {
  const content: string;
  export default content;
}