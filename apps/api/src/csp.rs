//! Content-Security-Policy construction with SPA boot-script hashing
//! (Phase 10).
//!
//! The built SvelteKit SPA carries its boot code in an inline `<script>` in
//! `index.html` (the `__sveltekit_*` init snippet). Historically that forced
//! `script-src 'unsafe-inline'`. This module hashes every distinct inline
//! script at startup (when `STATIC_DIR` points at a build with an
//! `index.html`) and serves `script-src 'self' 'sha256-…' …` without
//! `'unsafe-inline'`.
//!
//! Browsers hash the **entity-decoded** script text (inline script content
//! is HTML character data — `&amp;` executes as `&`). Hashes here are
//! computed over decoded content. The decoder covers a pragmatic subset —
//! named `amp lt gt quot apos` plus numeric decimal/hex references — which
//! is all the SvelteKit boot script can contain (it is machine-generated).
//! If a future build ever introduces another entity inside the inline boot
//! script, the hash would not match and the integration test
//! `csp_hashes_the_real_built_spa_when_available` fails loudly — extend
//! [`decode_html_entities`] then; do not weaken the hash.
//!
//! Fallback (spec-sanctioned): when there is no static dir, `index.html`
//! cannot be read, or no inline script can be extracted, the policy keeps
//! `'unsafe-inline'` and a clear warning is logged — a wrong CSP that bricks
//! the SPA boot is worse than the status quo. The dev story is unaffected:
//! `make dev-web` serves the app through the Vite dev server, which never
//! sees this header (docs/DEPLOY.md).

use std::collections::HashSet;
use std::path::Path;

use base64::Engine;
use sha2::{Digest, Sha256};

/// Build the full CSP header value. See module docs for the fallback rules.
pub fn content_security_policy(static_dir: Option<&Path>) -> String {
    let script_src = match static_dir {
        None => {
            // Dev mode: the API serves JSON only; the SvelteKit dev server
            // serves the app and never sees this header. Not a warning —
            // there is no HTML to protect here.
            tracing::info!(
                "no STATIC_DIR configured — serving API only; CSP keeps script-src 'unsafe-inline'"
            );
            None
        }
        Some(dir) => match inline_script_hashes(dir) {
            Ok(hashes) if !hashes.is_empty() => {
                tracing::info!(
                    "CSP script hashing active — {} inline script(s) hashed, \
                     script-src 'unsafe-inline' dropped",
                    hashes.len()
                );
                Some(format!("'self' {}", hashes.join(" ")))
            }
            Ok(_) => {
                tracing::warn!(
                    dir = %dir.display(),
                    "index.html contains no inline <script> — keeping script-src 'unsafe-inline' \
                     (CSP hardening inactive; check STATIC_DIR points at the built SPA)"
                );
                None
            }
            Err(reason) => {
                tracing::warn!(
                    dir = %dir.display(),
                    err = %reason,
                    "could not hash SPA inline scripts — keeping script-src 'unsafe-inline' \
                     (CSP hardening inactive; the SPA keeps booting)"
                );
                None
            }
        },
    };

    let script_src = script_src.unwrap_or_else(|| "'self' 'unsafe-inline'".to_string());
    format!(
        "default-src 'self'; \
         script-src {script_src}; \
         style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; \
         font-src 'self'; \
         connect-src 'self'; \
         worker-src 'self'; \
         frame-ancestors 'none'; \
         base-uri 'self'; \
         form-action 'self'; \
         object-src 'none'"
    )
}

/// Hash every distinct inline `<script>` (no `src`) in the built SPA under
/// `static_dir`, returning CSP sources like `'sha256-<base64>'`.
///
/// Content is HTML-entity-decoded before hashing — that is the text a
/// browser actually parses and hashes (see module docs).
///
/// Errors when `index.html` is missing/unreadable or contains no inline
/// script — the caller falls back to `'unsafe-inline'` + warning.
pub fn inline_script_hashes(static_dir: &Path) -> Result<Vec<String>, String> {
    let index = static_dir.join("index.html");
    let html =
        std::fs::read(&index).map_err(|e| format!("could not read {}: {e}", index.display()))?;

    let scripts = extract_inline_scripts(&html);
    if scripts.is_empty() {
        return Err("no inline <script> found in index.html".to_string());
    }

    let mut seen = HashSet::new();
    let mut hashes = Vec::new();
    for script in scripts {
        // Browsers hash the entity-decoded script text, not the raw bytes.
        let decoded = decode_html_entities(&script);
        if !seen.insert(decoded.clone()) {
            continue; // one hash per distinct inline script
        }
        let digest = Sha256::digest(&decoded);
        hashes.push(format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(digest)
        ));
    }
    Ok(hashes)
}

/// Extract the raw byte content of every inline `<script>` element (opening
/// tag without a `src` attribute), in document order. The opening-tag scan
/// consumes quoted-or-bare attribute values, so value contents (including
/// `src=`-looking text or `>`) are never misread as attribute names.
///
/// Returns an empty slice-vector when there are none. A `<script>` without a
/// closing tag (or an unterminated opening tag) makes the extraction
/// unfaithful to browser parsing, so the whole result is discarded (caller
/// falls back).
fn extract_inline_scripts(html: &[u8]) -> Vec<Vec<u8>> {
    let lower = html.to_ascii_lowercase();
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut pos = 0usize;

    while let Some(rel) = find_subslice(&lower[pos..], b"<script") {
        let tag_name_end = pos + rel + "<script".len();
        // `<script` must be a complete tag name — not e.g. `<scriptx`.
        match html.get(tag_name_end) {
            Some(&b) if b.is_ascii_whitespace() || b == b'>' || b == b'/' => {}
            _ => {
                pos = tag_name_end;
                continue;
            }
        }

        // Scan the opening tag: find the unquoted `>`, detect a `src`
        // attribute (external script → nothing to hash). Attribute values
        // (quoted or bare) are consumed whole so their contents are never
        // parsed as attribute names — `<script data-x=src=1>` has no `src`
        // attribute, and a `>` inside a quoted value does not end the tag.
        let mut i = tag_name_end;
        let mut has_src = false;
        let mut tag_end = None;
        while i < html.len() {
            let c = html[i];
            if c.is_ascii_whitespace() {
                i += 1;
            } else if c == b'>' {
                tag_end = Some(i);
                break;
            } else if c.is_ascii_alphabetic() {
                // Attribute name.
                let name_start = i;
                while i < html.len() && (html[i].is_ascii_alphanumeric() || html[i] == b'-') {
                    i += 1;
                }
                let name = &lower[name_start..i];

                // Optional whitespace, then `=` → a value follows.
                let mut j = i;
                while j < html.len() && html[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < html.len() && html[j] == b'=' {
                    if name == b"src" {
                        has_src = true;
                    }
                    // Consume the value: quoted (until the matching quote,
                    // `>` inside allowed) or bare (until whitespace or `>`).
                    j += 1;
                    while j < html.len() && html[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < html.len() && (html[j] == b'"' || html[j] == b'\'') {
                        let quote = html[j];
                        j += 1;
                        while j < html.len() && html[j] != quote {
                            j += 1;
                        }
                        j += 1; // past the closing quote (or end of input)
                    } else {
                        while j < html.len() && html[j] != b'>' && !html[j].is_ascii_whitespace() {
                            j += 1;
                        }
                    }
                    i = j;
                }
                // No `=` → boolean attribute (e.g. `defer`); `i` is already
                // past the name.
            } else {
                i += 1; // `/` or other punctuation
            }
        }

        let Some(tag_end) = tag_end else {
            return Vec::new(); // unterminated tag — do not guess
        };

        if has_src {
            pos = tag_end + 1;
            continue;
        }

        // Inline script: content runs to the closing `</script`.
        let search_from = tag_end + 1;
        let Some(close_rel) = find_subslice(&lower[search_from..], b"</script") else {
            return Vec::new(); // unterminated script — do not guess
        };
        let content_start = search_from;
        let content_end = search_from + close_rel;
        out.push(html[content_start..content_end].to_vec());
        pos = content_end + "</script".len();
    }

    out
}

/// Decode the pragmatic HTML-entity subset that applies to inline script
/// content before a browser parses it: named `amp lt gt quot apos` plus
/// numeric decimal (`&#65;`) and hex (`&#x41;`) references. Anything else
/// (unknown names, malformed refs, out-of-range code points) is left
/// literal — single pass, no double-decoding.
///
/// Limitation (documented in the module docs and docs/DEPLOY.md): this is
/// not the full HTML5 entity table (~2200 legacy names). The SvelteKit boot
/// script is machine-generated and contains no entities; if that ever
/// changes, the real-build CSP integration test fails loudly.
fn decode_html_entities(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] != b'&' {
            out.push(input[i]);
            i += 1;
            continue;
        }
        match match_entity(input, i) {
            Some((decoded, consumed)) => {
                out.extend_from_slice(&decoded);
                i += consumed;
            }
            None => {
                out.push(b'&');
                i += 1;
            }
        }
    }
    out
}

/// Try to match an entity reference at `input[start] == b'&'`. Returns the
/// replacement bytes and the total consumed length (including `&` and `;`).
fn match_entity(input: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    let mut j = start + 1; // past '&'

    if j < input.len() && input[j] == b'#' {
        // Numeric reference: &#<digits>; or &#x<hex>; (x may be uppercase).
        j += 1;
        let radix = if j < input.len() && (input[j] | 0x20) == b'x' {
            j += 1;
            16
        } else {
            10
        };
        let digits_start = j;
        while j < input.len() && input[j].is_ascii_hexdigit() {
            j += 1;
        }
        if j == digits_start || j >= input.len() || input[j] != b';' {
            return None;
        }
        let digits = std::str::from_utf8(&input[digits_start..j]).ok()?;
        let code_point = u32::from_str_radix(digits, radix).ok()?;
        let ch = char::from_u32(code_point)?;
        let mut buf = [0u8; 4];
        return Some((ch.encode_utf8(&mut buf).as_bytes().to_vec(), j + 1 - start));
    }

    // Named reference: &name; — the pragmatic subset only (case-sensitive,
    // as in the HTML5 spec for these five).
    let name_start = j;
    while j < input.len() && input[j].is_ascii_alphanumeric() {
        j += 1;
    }
    if j == name_start || j >= input.len() || input[j] != b';' {
        return None;
    }
    let replacement: &[u8] = match &input[name_start..j] {
        b"amp" => b"&",
        b"lt" => b"<",
        b"gt" => b">",
        b"quot" => b"\"",
        b"apos" => b"'",
        _ => return None,
    };
    Some((replacement.to_vec(), j + 1 - start))
}

/// Byte-substring search (no external crate needed for this scale).
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&i| &haystack[i..i + needle.len()] == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_inline_scripts_only() {
        let html = br#"<html><head>
            <script src="/_app/immutable/entry/start.js"></script>
            <script>console.log("boot")</script>
            <script type="module">let x = 1 > 0;</script>
        </head></html>"#;
        let scripts = extract_inline_scripts(html);
        assert_eq!(scripts.len(), 2);
        assert_eq!(scripts[0], b"console.log(\"boot\")");
        assert_eq!(scripts[1], b"let x = 1 > 0;");
    }

    #[test]
    fn src_inside_quoted_value_is_not_a_src_attribute() {
        let html = b"<script data-note=\"use src= later\">x()</script>";
        let scripts = extract_inline_scripts(html);
        assert_eq!(
            scripts.len(),
            1,
            "quoted src= must not mark the tag external"
        );
    }

    #[test]
    fn src_inside_bare_value_is_not_a_src_attribute() {
        // Review finding 1: a bare attribute value that looks like `src=`
        // must not be misread as a src attribute — otherwise the hash would
        // be silently dropped and the browser would block the boot script.
        let html = b"<script data-x=src=1>alert(1)</script>";
        let scripts = extract_inline_scripts(html);
        assert_eq!(scripts.len(), 1, "bare src= value must stay inline");
        assert_eq!(scripts[0], b"alert(1)");

        // The quoted form of the same trap.
        let html = b"<script data-x=\"src=1\">alert(1)</script>";
        let scripts = extract_inline_scripts(html);
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0], b"alert(1)");
    }

    #[test]
    fn gt_inside_quoted_value_does_not_end_the_tag() {
        // A `>` inside a quoted attribute value must not terminate the
        // opening tag — otherwise the content bounds are wrong and the
        // hash would not match what the browser executes.
        let html = b"<script data-note=\"a > b\">alert(1)</script>";
        let scripts = extract_inline_scripts(html);
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0], b"alert(1)");
    }

    #[test]
    fn unterminated_script_discards_extraction() {
        let html = b"<html><script>oops no closing tag";
        assert!(extract_inline_scripts(html).is_empty());
    }

    #[test]
    fn hashes_are_sha256_base64_of_exact_content() {
        let dir = std::env::temp_dir().join(format!("prepass-csp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let content = b"\n\t\t\tconsole.log('hi');\n\t\t";
        let html = format!(
            "<html><body><script>{}</script></body></html>",
            String::from_utf8_lossy(content)
        );
        std::fs::write(dir.join("index.html"), html).unwrap();

        let hashes = inline_script_hashes(&dir).unwrap();
        assert_eq!(hashes.len(), 1);
        let expected = format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(Sha256::digest(content))
        );
        assert_eq!(hashes[0], expected);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn entities_are_decoded_before_hashing() {
        // Review finding 2: browsers hash the entity-DECODED script text.
        // `&amp;&amp;` executes as `&&` — the hash must cover `&&`.
        let dir = std::env::temp_dir().join(format!("prepass-csp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<html><body><script>if (a &amp;&amp; b) { x(); }</script></body></html>",
        )
        .unwrap();

        let hashes = inline_script_hashes(&dir).unwrap();
        assert_eq!(hashes.len(), 1);
        let expected = format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD
                .encode(Sha256::digest(b"if (a && b) { x(); }"))
        );
        assert_eq!(hashes[0], expected);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn entity_decoder_subset() {
        // Named refs (the five supported), numeric decimal + hex, and the
        // literal-passthrough rules (unknown names, malformed, bare &).
        assert_eq!(decode_html_entities(b"a &amp; b"), b"a & b");
        assert_eq!(decode_html_entities(b"&lt;script &gt;"), b"<script >");
        assert_eq!(
            decode_html_entities(b"&quot;q&quot; &apos;a&apos;"),
            b"\"q\" 'a'"
        );
        assert_eq!(decode_html_entities(b"&#65;&#x42;&#X43;"), b"ABC");
        // Unknown / malformed / out-of-range stay literal; no double-decode,
        // no backtracking into shorter references (single pass).
        assert_eq!(
            decode_html_entities(b"&nbsp; &foo; &#; &#x; &amp"),
            b"&nbsp; &foo; &#; &#x; &amp"
        );
        assert_eq!(decode_html_entities(b"&ampamp;"), b"&ampamp;");
        assert_eq!(decode_html_entities(b"&#1114112;"), b"&#1114112;"); // > U+10FFFF
    }
}
