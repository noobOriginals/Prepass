// File-based I/O helpers (Phase 21).
//
// The wire format for subtask files is base64: the API's `FileEntry` carries
// `content_b64` (apps/api/src/models.rs), the authoring validation decodes it
// (validation.rs `validate_file_side`), and the worker stages the decoded
// bytes into the sandbox (runner.rs). The authoring form therefore keeps file
// rows as EDITABLE TEXT and encodes/decodes at the boundaries:
//
//   * submit:  row content (text) --encodeFileContent--> FileEntry.content_b64
//   * prefill: FileEntry.content_b64 --decodeFileContent--> row content (text)
//   * display: FileEntry.content_b64 --decodeFileContent--> rendered text
//
// Encoding is UTF-8 safe (btoa alone only accepts Latin-1, so the text is
// first converted to bytes and then to a binary string in chunks — a naive
// spread over a 64 KiB array would blow the argument limit). Decoding is
// LENIENT on purpose: display/prefill must never crash on odd bytes, so
// invalid UTF-8 sequences become U+FFFD replacement characters (the server
// owns validity — it rejects empty/oversized payloads at authoring time).

/** One editable file row in the authoring form (path + TEXT content).
 *  Encoded to a `FileEntry` (base64) on submit; decoded from one on edit
 *  prefill. Shared by StatementForm + FileRowsEditor. */
export interface FileRowDraft {
  path: string;
  content: string;
}

/** Encode text content as base64 for the API's `FileEntry.content_b64`.
 *  UTF-8 safe; chunked so large (≤64 KiB) files never hit call-stack limits. */
export function encodeFileContent(content: string): string {
  const bytes = new TextEncoder().encode(content);
  let binary = '';
  const CHUNK = 0x8000;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(i, i + CHUNK));
  }
  return btoa(binary);
}

/** Decode a `FileEntry.content_b64` payload for display/editing. Invalid
 *  UTF-8 becomes U+FFFD; input that is not valid base64 at all decodes to
 *  the empty string (never throws — the server already rejected such
 *  payloads at authoring time; this is the read-side safety net). */
export function decodeFileContent(content_b64: string): string {
  let binary: string;
  try {
    binary = atob(content_b64);
  } catch {
    return '';
  }
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return new TextDecoder().decode(bytes);
}