#!/usr/bin/env python3
"""Phase 13 review — WCAG 2.x contrast ratios for the design-token pairs.

Parses the token blocks out of apps/web/src/app.css, computes contrast for
the key pairs in BOTH themes. Thresholds: 4.5:1 body text, 3:1 large text /
UI components (borders, focus rings, graphical objects).
"""
import re, sys

CSS = open('apps/web/src/app.css').read()

def parse_block(selector_re):
    m = re.search(selector_re + r'\s*\{(.*?)\}', CSS, re.S)
    assert m, selector_re
    tokens = {}
    for name, value in re.findall(r'(--[\w-]+):\s*([^;]+);', m.group(1)):
        tokens[name.strip()] = value.strip()
    return tokens

light = parse_block(r":root,\s*\[data-theme='light'\]")
dark = parse_block(r"\[data-theme='dark'\]")
# code tokens live in :root (shared)
root = parse_block(r':root(?![-,\w])')

def hex_to_rgb(h):
    h = h.lstrip('#')
    if len(h) == 3:
        h = ''.join(c * 2 for c in h)
    return tuple(int(h[i:i+2], 16) for i in (0, 2, 4))

def parse_color(v):
    v = v.strip()
    if v.startswith('#'):
        return (*hex_to_rgb(v), 1.0)
    m = re.match(r'rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)', v)
    if m:
        return (float(m.group(1)), float(m.group(2)), float(m.group(3)),
                float(m.group(4)) if m.group(4) else 1.0)
    raise ValueError(f'unparsed color: {v!r}')

def composite(fg, bg):
    """Alpha-composite fg over opaque bg."""
    r1, g1, b1, a1 = fg
    r2, g2, b2, _ = bg
    return (r1 * a1 + r2 * (1 - a1), g1 * a1 + g2 * (1 - a1), b1 * a1 + b2 * (1 - a1), 1.0)

def lum(rgb):
    def ch(c):
        c = c / 255.0
        return c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4
    r, g, b, _ = rgb
    return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)

def ratio(fg, bg):
    l1, l2 = sorted((lum(fg), lum(bg)), reverse=True)
    return (l1 + 0.05) / (l2 + 0.05)

# (label, fg-token, bg-token, category)
PAIRS = [
    ('body text on bg',            '--color-text',        '--color-bg',          'body'),
    ('body text on surface',       '--color-text',        '--color-surface',     'body'),
    ('muted text on bg',           '--color-text-muted',  '--color-bg',          'body'),
    ('muted text on surface',      '--color-text-muted',  '--color-surface',     'body'),
    ('accent link on bg',          '--color-accent',      '--color-bg',          'body'),
    ('accent link on surface',     '--color-accent',      '--color-surface',     'body'),
    ('primary btn label on accent', '--color-accent-contrast', '--color-accent', 'ui'),
    ('danger btn label on danger', '--color-danger-contrast', '--color-danger',  'ui'),
    ('danger text on danger-bg',   '--color-danger-text',  '--color-danger-bg',  'body'),
    ('success text on success-bg', '--color-success-text', '--color-success-bg', 'body'),
    ('warning text on warning-bg', '--color-warning-text', '--color-warning-bg', 'body'),
    ('info text on info-bg',       '--color-info-text',   '--color-info-bg',     'body'),
    ('spoiler text on spoiler-bg', '--color-spoiler-text', '--color-spoiler-bg', 'body'),
    ('code text on code bg',       '--color-code-text',   '--color-code-bg',     'body'),
    ('border on surface (UI 3:1)', '--color-border',      '--color-surface',     'ui'),
    ('focus ring on bg (UI 3:1)',  '--color-focus',       '--color-bg',          'ui'),
    ('badge neutral text/bg',      '--color-text-muted',  '--color-subtle-bg',   'body'),
    ('badge accent text/bg',       '--color-accent',      '--color-accent-soft', 'body'),
]

def render(theme_name, tokens):
    print(f'\n=== {theme_name} ===')
    fails = []
    surface = (255, 255, 255, 1.0) if theme_name == 'LIGHT' else parse_color(tokens['--color-surface'])
    for label, fg_t, bg_t, cat in PAIRS:
        fg = parse_color(tokens.get(fg_t) or root[fg_t])
        bg = parse_color(tokens.get(bg_t) or root[bg_t])
        # Translucent backgrounds (accent-soft, backdrop) render over the
        # surface — composite before measuring, like a browser does.
        if bg[3] < 1.0:
            bg = composite(bg, surface)
        if fg[3] < 1.0:
            fg = composite(fg, bg)
        r = ratio(fg, bg)
        threshold = 4.5 if cat == 'body' else 3.0
        mark = 'PASS' if r >= threshold else 'FAIL'
        if r < threshold:
            fails.append((label, r, threshold))
        print(f'  {mark} {r:5.2f}:1 (need {threshold})  {label}  [{fg_t} on {bg_t}]')
    return fails

lf = render('LIGHT', light)
df = render('DARK', dark)

print('\n=== SUMMARY ===')
if not lf and not df:
    print('all pairs meet their thresholds')
for label, r, t in lf:
    print(f'LIGHT FAIL: {label} {r:.2f}:1 < {t}')
for label, r, t in df:
    print(f'DARK FAIL: {label} {r:.2f}:1 < {t}')
sys.exit(0)