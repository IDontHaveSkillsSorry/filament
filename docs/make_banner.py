"""Genere docs/banniere.svg (README, animee) et docs/partage.html (image de partage, fixe).
Les textes sont convertis en traces : le rendu est le meme sans la police Bahnschrift."""
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen

OUT = Path(__file__).parent
SRC = r'C:\Windows\Fonts\bahnschrift.ttf'
FONTS = {w: instantiateVariableFont(TTFont(SRC), {'wght': w, 'wdth': 100}) for w in (400, 600, 700)}
TEXT, DIM, BG = '#eceee9', '#a3afac', '#101415'


def text(s, x, y, size, weight=400, fill=TEXT, anchor='start'):
    f = FONTS[weight]
    gs, cmap, k = f.getGlyphSet(), f.getBestCmap(), size / f['head'].unitsPerEm
    names = [cmap[ord(c)] for c in s]
    width = sum(gs[n].width for n in names) * k
    x -= width / 2 if anchor == 'middle' else 0
    pen = SVGPathPen(gs, ntos=lambda v: f'{v:.1f}'.rstrip('0').rstrip('.'))
    for n in names:
        gs[n].draw(TransformPen(pen, (k, 0, 0, -k, x, y)))
        x += gs[n].width * k
    return f'<path fill="{fill}" d="{pen.getCommands()}"/>'


# element, effet, couleurs (None : non pilote)
TUBES = [
    ('Carte mère', 'Fixe', ['#ff3b1a']),
    ('GPU', 'Respiration', ['#ffa41c']),
    ('RAM', 'Vague', ['#00d6a8', '#1f6bff', '#00d6a8']),
    ('Boîtier', 'Non piloté', None),
    ('Clavier', 'Arc-en-ciel', ['#ff2d3c', '#ffb02e', '#5fe03a', '#00c8d8', '#5a4cff', '#ff3fa0', '#ff2d3c']),
    ('Souris', 'Fixe', ['#ff3f8f']),
]
TW = 46


def scene(x0, step, y, h, animate):
    defs, out = [], []
    for i, (name, effect, cols) in enumerate(TUBES):
        cx = x0 + i * step
        x = cx - TW / 2
        ends = ''.join(f'<rect x="{cx - 15}" y="{yy}" width="30" height="13" rx="5" fill="#414c4c"/>' for yy in (y - 5, y + h - 8))
        if cols:
            defs.append(f'<clipPath id="k{i}"><rect x="{x}" y="{y}" width="{TW}" height="{h}" rx="{TW / 2}"/></clipPath>')
            if len(cols) > 1:
                # Deux periodes du motif : le defilement d'une hauteur boucle sans saut.
                n = len(cols) - 1
                stops = ''.join(f'<stop offset="{(p + j / n) / 2:.4f}" stop-color="{c}"/>' for p in (0, 1) for j, c in enumerate(cols))
                defs.append(f'<linearGradient id="g{i}" x1="0" y1="0" x2="0" y2="1">{stops}</linearGradient>')
                paint = f'<rect class="flow" x="{x}" y="{y - h}" width="{TW}" height="{2 * h}" fill="url(#g{i})"/>'
            else:
                paint = f'<rect x="{x}" y="{y}" width="{TW}" height="{h}" fill="{cols[0]}"/>'
            body = f'<g clip-path="url(#k{i})">{paint}</g>'
            light = (f'<g filter="url(#far)">{body}</g><g filter="url(#near)" opacity=".75">{body}</g>{body}'
                     f'<rect x="{cx - 7}" y="{y + 22}" width="14" height="{h - 44}" rx="7" fill="#fff" opacity=".78"/>')
            if effect == 'Respiration':
                light = f'<g class="breath">{light}</g>'
            glass = f'<rect x="{x}" y="{y}" width="{TW}" height="{h}" rx="{TW / 2}" fill="#1d2425"/>'
            out.append(f'{glass}<g class="on" style="animation-delay:{.25 + i * .16:.2f}s">{light}</g>{ends}')
        else:
            out.append(f'<rect x="{x + 1}" y="{y}" width="{TW - 2}" height="{h}" rx="{TW / 2 - 1}" fill="#161c1d" stroke="#465252" stroke-width="2"/>'
                       f'<rect x="{cx - 7}" y="{y + 22}" width="14" height="{h - 44}" rx="7" fill="#232b2c"/>{ends}')
        out.append(text(name, cx, y + h + 42, 20, 600, TEXT, 'middle'))
        out.append(text(effect, cx, y + h + 67, 17, 400, DIM, 'middle'))
    css = f'''
@keyframes on{{0%{{opacity:0}}8%{{opacity:.8}}16%{{opacity:.08}}30%{{opacity:.9}}42%{{opacity:.3}}100%{{opacity:1}}}}
@keyframes flow{{to{{transform:translateY({h}px)}}}}
@keyframes breath{{50%{{opacity:.28}}}}
@media (prefers-reduced-motion:no-preference){{
.on{{animation:on .9s ease-out both}}
.flow{{animation:flow 7s linear infinite}}
.breath{{animation:breath 4.5s ease-in-out 1.6s infinite}}
}}''' if animate else ''
    return defs, ''.join(out), css


def banner(H, h, animate, radius):
    y = (H - h - 67) / 2 + 4
    defs, tubes, css = scene(694, 101, y, h, animate)
    m = H / 2
    left = ''.join([
        text('Filament', 60, m - 48, 124, 700),
        text('Tout le RGB de votre PC,', 64, m + 14, 36, 600),
        text('sans le poids.', 64, m + 58, 36, 600),
        text("Vous choisissez ce qui s'allume.", 64, m + 112, 23, 400, DIM),
        text('Le reste, Filament n\'y touche pas.', 64, m + 142, 23, 400, DIM),
    ])
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 {H}" width="1280" height="{H}" role="img" aria-label="Filament. Tout le RGB de votre PC, sans le poids. Vous choisissez ce qui s'allume, le reste, Filament n'y touche pas.">
<style>{css}</style><defs>{''.join(defs)}<filter id="far" filterUnits="userSpaceOnUse" x="560" y="-60" width="780" height="{H + 120}"><feGaussianBlur stdDeviation="34"/><feComponentTransfer><feFuncA type="linear" slope="1.5"/></feComponentTransfer></filter><filter id="near" filterUnits="userSpaceOnUse" x="560" y="-60" width="780" height="{H + 120}"><feGaussianBlur stdDeviation="9"/></filter><clipPath id="page"><rect width="1280" height="{H}" rx="{radius}"/></clipPath></defs>
<g clip-path="url(#page)"><rect width="1280" height="{H}" fill="{BG}"/>{tubes}{left}</g></svg>'''


(OUT / 'banniere.svg').write_text(banner(440, 270, True, 20), encoding='utf8')
(OUT / 'partage.html').write_text('<!doctype html><meta charset=utf-8><style>body{margin:0}svg{display:block}</style>' + banner(640, 420, False, 0), encoding='utf8')
