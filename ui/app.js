'use strict';
const T = window.__TAURI__, $ = id => document.getElementById(id);
const FX = { static: 'Fixe', breathing: 'Respiration', wave: 'Vague', rainbow: 'Arc-en-ciel', cycle: 'Spectre', sweep: 'Balayage', blink: 'Clignotant', off: 'Noir' };
const SCENES = [
  ['Braise', ['#ff2d12', '#ff5a14', '#ff8a1e', '#ffb02e', '#ff4a1a']],
  ['Lagon', ['#00d6a8', '#00b4c8', '#0a84e0', '#5cf0cf', '#0fc4b4']],
  ['Verger', ['#7ed321', '#d2dc28', '#ffb62a', '#ff6a3d', '#a6d81f']],
  ['Bonbon', ['#ff3f86', '#ff6f91', '#ff9a6b', '#ffd36e', '#ff5aa0']],
  ['Grand large', ['#0a2dff', '#1f6bff', '#36a4ff', '#8fd6ff', '#1546ff']],
  ['Lampe de bureau', ['#ffd9a0', '#ffcf8a', '#ffe3b8', '#ffc67a', '#ffdca8']],
];
const calm = matchMedia('(prefers-reduced-motion: reduce)');

// Donnees fictives, utilisees uniquement hors de l'application (apercu navigateur).
function demo() {
  const all = ['static', 'breathing', 'wave', 'rainbow', 'cycle', 'sweep', 'blink', 'off'], m = ['static', 'breathing', 'blink', 'off'];
  const E = [['msi-board', 'MSI B550-A PRO', 'Carte', m], ['msi-jrgb', 'MSI B550-A PRO', 'JRGB', m], ['msi-rb1', 'MSI B550-A PRO', 'ARGB 1', m], ['msi-rb2', 'MSI B550-A PRO', 'ARGB 2', m],
    ['gpu', 'RTX 3060', 'GPU', ['static', 'breathing', 'rainbow', 'blink', 'off']], ...[1, 2, 3, 4].map(i => ['ram-' + i, 'Vengeance RGB PRO', 'RAM ' + i, all]),
    ['corsair-1', 'Lighting Node PRO', 'Canal 1', all], ['corsair-2', 'Lighting Node PRO', 'Canal 2', all], ['apex', 'Apex Pro TKL', 'Clavier', all], ['g502-0', 'G502 HERO', 'DPI', ['static', 'breathing', 'cycle', 'off']], ['g502-1', 'G502 HERO', 'Logo', ['static', 'breathing', 'cycle', 'off']]];
  return { elements: E.map(([id, device, name, effects]) => ({ id, device, name, effects })), config: { looks: {}, corsairLeds: 60, power: true }, autostart: false, admin: false, adminStart: false, bridge: '', openrgbInstalled: false, errors: { 'RAM Corsair': 'nécessite de lancer Filament en administrateur.' } };
}
const call = (c, a) => T ? T.core.invoke(c, a) : Promise.resolve(c === 'snapshot' ? demo() : c === 'errors' ? {} : c === 'count' || c === 'rescan' ? els.length : null);

// ---------- couleurs
const hex = c => '#' + c.map(v => Math.round(v).toString(16).padStart(2, '0')).join('');
const rgb = h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16));
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * Math.max(0, Math.min(1, t)));
function hsv2rgb(h, s, v) { const f = n => { const k = (n + h / 60) % 6; return 255 * (v - v * s * Math.max(0, Math.min(k, 4 - k, 1))); }; return [f(5), f(3), f(1)]; }
function rgb2hsv([r, g, b]) {
  const M = Math.max(r, g, b), d = M - Math.min(r, g, b);
  const h = !d ? 0 : M === r ? ((g - b) / d + 6) % 6 : M === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [h * 60, M ? d / M : 0, M / 255];
}
const osc = v => .5 - .5 * Math.cos(v * 2 * Math.PI), wheel = h => hsv2rgb((((h % 1) + 1) % 1) * 360, 1, 1);
function sample(l, c1, c2, x, t) {
  const p = t / (8 - 6.5 * l.speed / 100);
  switch (l.effect) {
    case 'breathing': return c1.map(v => v * (.04 + .96 * osc(p)));
    case 'blink': return p % 1 < .5 ? c1 : [0, 0, 0];
    case 'wave': return mix(c1, c2, osc(x - p));
    case 'rainbow': return wheel(x - p);
    case 'cycle': return wheel(p);
    case 'sweep': return mix(c2, c1, 1 - Math.abs(x - osc(p)) * 5);
    case 'off': return [0, 0, 0];
    default: return c1;
  }
}

// ---------- etat
let els = [], cfg, sel = 0, all = false, well = 'color', hsv = [20, 1, 1], preview = null, errs = {}, admin = false, adminStart = false, bridge = '', orgb = false;
const look = i => cfg.looks[els[i].id];
const targets = () => all ? els.map((_, i) => i).filter(i => look(i).managed) : [sel];
const active = () => all ? targets().length > 0 : look(sel).managed;

let timer, last = 0;
function push(save) {
  clearTimeout(timer);
  const go = () => { last = performance.now(); call('update', { config: cfg, save }).catch(e => toast('Réglage non enregistré : ' + e)); };
  const left = 35 - (performance.now() - last);
  save || left <= 0 ? go() : timer = setTimeout(go, left);
}
function change(o, save) {
  if (!active()) return;
  for (const i of targets()) Object.assign(look(i), o);
  push(save); paint();
}
let toastT;
function toast(m) { const t = $('toast'); t.textContent = m; t.classList.add('on'); clearTimeout(toastT); toastT = setTimeout(() => t.classList.remove('on'), 3200); }

// ---------- scene lumineuse
const glow = $('glow'), gx = glow.getContext('2d'), cv = $('tubes'), cx = cv.getContext('2d');
let rt = [], box = [], W = 0, H = 0, dpr = 1;
function measure() {
  const s = $('stage').getBoundingClientRect();
  W = s.width; H = s.height; dpr = devicePixelRatio;
  cv.width = W * dpr; cv.height = H * dpr;
  glow.width = Math.ceil(W / 8); glow.height = Math.ceil((H + 142) / 8);
  box = [...document.querySelectorAll('.tube')].map(b => { const r = b.getBoundingClientRect(); return { x: r.left - s.left + r.width / 2, top: 26, bottom: H - 78, w: Math.min(40, r.width * .42) }; });
}
const SEG = 14;
// Amorcage facon tube fluorescent : trois eclats, puis pleine lumiere.
const ignite = a => a > .62 ? 1 : a < .06 ? .7 : a < .15 ? .05 : a < .22 ? .85 : a < .36 ? .12 : a < .42 ? .95 : .45 + (a - .42) * 2.75;
function frame(now) {
  requestAnimationFrame(frame);
  if (document.hidden || !cfg) return;
  if (!document.hasFocus() && now - frame.t < 60) return;
  const dt = Math.min(.05, (now - (frame.t || now)) / 1000); frame.t = now;
  const t = calm.matches ? 1.2 : now / 1000;
  gx.clearRect(0, 0, glow.width, glow.height);
  cx.setTransform(dpr, 0, 0, dpr, 0, 0); cx.clearRect(0, 0, W, H);
  rt.forEach((r, i) => {
    const l = look(i), b = box[i], P = preview && l.managed ? preview[i] : null;
    const on = l.managed && cfg.power;
    if (on && !r.on) r.born = now;
    r.on = on;
    const k = 1 - Math.exp(-dt * 9), aim = on ? .12 + .88 * l.brightness / 100 : 0;
    r.lvl += (aim - r.lvl) * k;
    r.c1 = mix(r.c1, P || l.color, k); r.c2 = mix(r.c2, l.color2, k);
    // Ressort : le tube choisi se souleve.
    r.v += ((i === sel || (all && l.managed) ? 1 : 0) - r.y) * 260 * dt; r.v *= Math.exp(-dt * 20); r.y += r.v * dt;
    if (calm.matches) r.y = i === sel ? 1 : 0;
    const lv = r.lvl * (on && !calm.matches ? ignite((now - r.born) / 900) : 1);
    const top = b.top + 14 - r.y * 14, bot = b.bottom - r.y * 8, h = bot - top, x = b.x - b.w / 2;
    const L = P ? { effect: 'static', speed: 0 } : l;
    const g = cx.createLinearGradient(0, bot, 0, top), core = cx.createLinearGradient(0, bot, 0, top);
    for (let s = 0; s <= SEG; s++) {
      const c = sample(L, r.c1, r.c2, s / SEG, t), lum = Math.max(...c) / 255;
      const q = mix([30, 36, 37], c, lv * Math.min(1, lum * 1.4 + .02)), w = mix(q, [255, 255, 255], .8 * lv * lum);
      g.addColorStop(s / SEG, `rgb(${q})`); core.addColorStop(s / SEG, `rgb(${w})`);
      if (s < SEG && lv * lum > .01) {
        const y = bot - (s + 1) / SEG * h;
        gx.fillStyle = `rgba(${c.map(Math.round)},${.95 * lv})`;
        gx.fillRect((x - 12) / 8, (y + 52) / 8, (b.w + 24) / 8, h / SEG / 8 + .6);
        if (s === 0) { gx.fillStyle = `rgba(${c.map(Math.round)},${.8 * lv})`; gx.fillRect((x - 46) / 8, (b.bottom + 62) / 8, (b.w + 92) / 8, 3.4); }
      }
    }
    cx.beginPath(); cx.roundRect(x, top, b.w, h, b.w / 2); cx.fillStyle = g; cx.fill();
    cx.lineWidth = 1; cx.strokeStyle = `rgba(236,238,233,${.13 + .3 * r.y * (1 - lv * .6)})`; cx.stroke();
    if (lv > .01) { cx.globalAlpha = Math.min(1, lv * 1.2); cx.beginPath(); cx.roundRect(x + b.w * .34, top + b.w * .5, b.w * .32, h - b.w, b.w * .16); cx.fillStyle = core; cx.fill(); cx.globalAlpha = 1; }
    // Embouts metalliques
    cx.fillStyle = '#343d3d'; for (const y of [top - 3, bot - 7]) { cx.beginPath(); cx.roundRect(b.x - b.w * .32, y, b.w * .64, 10, 4); cx.fill(); }
  });
}

// ---------- interface
function build() {
  const rack = $('rack'); rack.replaceChildren(); rack.classList.toggle('many', els.length > 9); rack.classList.toggle('dense', els.length > 14); rack.style.setProperty('--n', els.length);
  let g, dev;
  els.forEach((e, i) => {
    if (e.device !== dev) {
      dev = e.device; g = document.createElement('div'); g.className = 'group';
      g.innerHTML = '<div class="row"></div><div class="dev"></div>'; g.lastChild.textContent = g.lastChild.title = dev; g.style.setProperty('--k', 0); rack.append(g);
    }
    const b = document.createElement('button'), n = document.createElement('span');
    b.className = 'tube'; if (els.length < 7) b.classList.add('wide'); n.textContent = e.name; b.title = `${e.name}, ${e.device}`; b.append(n); g.firstChild.append(b); g.style.setProperty('--k', g.firstChild.children.length);
    // Clic : choisir. Glisser verticalement : regler la luminosite.
    let y0, b0, moved;
    b.onpointerdown = ev => { if (ev.button) return; y0 = ev.clientY; b0 = look(i).brightness; moved = false; b.setPointerCapture(ev.pointerId); pick(i); };
    b.onpointermove = ev => {
      if (y0 == null || !look(i).managed) return;
      const d = y0 - ev.clientY; if (!moved && Math.abs(d) < 5) return;
      moved = true; change({ brightness: Math.round(Math.max(0, Math.min(100, b0 + d / (H - 110) * 100))) });
    };
    b.onpointerup = b.onpointercancel = () => { if (moved) push(true); y0 = null; };
    b.onclick = ev => { if (ev.detail === 0) pick(i); };
    b.ondblclick = () => manage(!look(i).managed);
  });
  rt = els.map((_, i) => ({ lvl: 0, c1: look(i).color, c2: look(i).color2, y: 0, v: 0, on: false, born: -1e4 }));
  const m = $('scenes');
  SCENES.forEach(([name, cs]) => {
    const b = document.createElement('button'); b.className = 'scene'; b.append(name);
    const s = document.createElement('span'); s.className = 'band';
    cs.forEach((c, i) => { const k = document.createElement('i'); k.style.setProperty('--c', c); k.style.setProperty('--i', i); s.append(k); });
    b.append(s);
    const spread = () => { let n = 0; return els.map((_, i) => look(i).managed ? rgb(cs[n++ % cs.length]) : null); };
    b.onpointerenter = b.onfocus = () => preview = spread();
    b.onpointerleave = b.onblur = () => preview = null;
    b.onclick = () => {
      const p = spread(); preview = null; pop('scenes', false);
      if (!p.some(Boolean)) return toast('Allumez d\'abord un tube pour lui donner une ambiance.');
      p.forEach((c, i) => { if (c) Object.assign(look(i), { color: c, color2: rgb(cs[(i + 2) % cs.length]), effect: look(i).effect === 'breathing' ? 'breathing' : 'static' }); });
      cfg.power = true; push(true); syncColor(); paint(); toast('Ambiance ' + name + ' appliquée');
    };
    m.append(b);
  });
  $('fx').append(...Object.entries(FX).map(([v, n]) => { const b = document.createElement('button'); b.textContent = n; b.dataset.v = v; b.onclick = () => effect(v); return b; }));
}
function pick(i) {
  if (i === sel) return;
  sel = i; const w = $('who-text'); w.classList.add('out');
  setTimeout(() => { names(); w.classList.remove('out'); }, 75);
  well = 'color'; syncColor(); paint();
}
function names() { $('name').textContent = els[sel].name; $('device').textContent = els[sel].device; }
function manage(on) { look(sel).managed = on; if (on && !cfg.power) cfg.power = true; push(true); syncColor(); paint(); }
function effect(v) {
  const miss = targets().filter(i => !els[i].effects.includes(v)).length;
  if (!active()) return;
  for (const i of targets()) look(i).effect = els[i].effects.includes(v) ? v : 'static';
  push(true); paint();
  if (miss) toast(`${miss} élément${miss > 1 ? 's' : ''} sans cet effet : couleur fixe à la place`);
}
function syncColor() { const n = rgb2hsv(look(sel)[well]); if (!n[1]) n[0] = hsv[0]; hsv = n; }
function paint() {
  const l = look(sel), on = active(), two = l.effect === 'wave' || l.effect === 'sweep';
  document.querySelectorAll('.tube').forEach((b, i) => { b.setAttribute('aria-pressed', i === sel || (all && look(i).managed)); b.setAttribute('aria-label', `${els[i].name}, ${els[i].device}, ${look(i).managed ? 'piloté' : 'non piloté'}`); });
  $('manage').setAttribute('aria-checked', l.managed);
  $('controls').classList.toggle('idle', !on); $('controls').inert = !on;
  $('scope').classList.toggle('b', all); for (const b of $('scope').querySelectorAll('button')) b.setAttribute('aria-pressed', (b.dataset.v === 'all') === all);
  if (!two && well === 'color2') { well = 'color'; syncColor(); }
  const [h, s, v] = hsv, c = hex(hsv2rgb(h, s, v)), sv = $('sv'), hu = $('hue');
  sv.style.setProperty('--h', h); sv.style.setProperty('--c', c); hu.style.setProperty('--c', hex(hsv2rgb(h, 1, 1)));
  sv.firstChild.style.transform = `translate(${s * sv.clientWidth}px,${(1 - v) * sv.clientHeight}px)`;
  hu.firstChild.style.transform = `translate(${h / 360 * hu.clientWidth}px,${hu.clientHeight / 2}px)`;
  sv.setAttribute('aria-valuenow', Math.round(s * 100)); sv.setAttribute('aria-valuetext', `Saturation ${Math.round(s * 100)} %, valeur ${Math.round(v * 100)} %`); hu.setAttribute('aria-valuenow', Math.round(h));
  $('w1').style.setProperty('--c', hex(l.color)); $('w2').style.setProperty('--c', hex(l.color2));
  $('w1').setAttribute('aria-pressed', well === 'color'); $('w2').setAttribute('aria-pressed', well === 'color2'); $('w2').classList.toggle('gone', !two); $('w2').inert = !two;
  if (document.activeElement !== $('hex')) { $('hex').value = hex(l[well]); $('hex').removeAttribute('aria-invalid'); }
  const avail = all ? new Set(targets().flatMap(i => els[i].effects)) : new Set(els[sel].effects);
  for (const b of $('fx').children) { b.hidden = !avail.has(b.dataset.v); b.setAttribute('aria-pressed', b.dataset.v === l.effect); }
  for (const [id, k] of [['bri', 'brightness'], ['spd', 'speed']]) { $(id).value = l[k]; $(id).style.setProperty('--p', l[k] + '%'); $(id + '-o').textContent = l[k] + ' %'; }
  const still = l.effect === 'static' || l.effect === 'off'; $('spd').disabled = still; $('spd').classList.toggle('faded', still); $('spd-l').classList.toggle('faded', still);
  // La couleur choisie, eclaircie si besoin, sert d'unique accent.
  const lum = (l.color[0] * .3 + l.color[1] * .59 + l.color[2] * .11) / 255;
  document.documentElement.style.setProperty('--live', on ? hex(mix(l.color, [255, 255, 255], lum < .35 ? .35 : 0)) : '#9aa5a2');
  $('power').setAttribute('aria-pressed', cfg.power); $('power-label').textContent = cfg.power ? 'Tout éteindre' : 'Tout rallumer';
  $('hint').hidden = els.some((_, i) => look(i).managed);
}
const needsAdmin = () => /administrateur/.test(errs['RAM Corsair'] || '');
function notes() {
  const n = $('notes'); n.replaceChildren();
  const add = (b, t, bad) => { const p = document.createElement('p'), s = document.createElement('b'); s.textContent = b; if (bad) p.className = 'bad'; p.append(s, ' ' + t); n.append(p); };
  for (const [k, v] of Object.entries(errs)) add(k, v, true);
  if (!admin && needsAdmin()) {
    const b = document.createElement('button'); b.className = 'btn solid'; b.textContent = 'Relancer en administrateur';
    b.onclick = () => call('elevate').catch(e => toast('Relance impossible : ' + e)); n.append(b);
  }
  $('openrgb').setAttribute('aria-checked', !!cfg.openrgb);
  if (bridge) add('OpenRGB', bridge);
  else if (!orgb) {
    add('Un appareil manque ?', 'OpenRGB, gratuit, en fait reconnaître des centaines de plus. Installez-le, puis activez l\'option ci-dessus.');
    const b = document.createElement('button'); b.className = 'btn solid'; b.textContent = 'Obtenir OpenRGB';
    b.onclick = () => call('get_openrgb').catch(e => toast('Page impossible à ouvrir : ' + e)); n.append(b);
  } else if (!cfg.openrgb) add('Un appareil manque ?', 'Activez l\'option ci-dessus. OpenRGB contacte alors tous les appareils qu\'il trouve, même ceux que vous ne pilotez pas.');
}

// ---------- menus
function pop(id, open) {
  for (const p of ['scenes', 'settings']) {
    const e = $(p), show = p === id && open, btn = $(p + '-btn');
    btn.setAttribute('aria-expanded', show); clearTimeout(e.t);
    if (show) { e.classList.add('off'); e.hidden = false; e.offsetWidth; e.classList.remove('off'); }
    else if (!e.hidden) { e.classList.add('off'); e.t = setTimeout(() => e.hidden = true, 120); preview = null; }
  }
}
for (const p of ['scenes', 'settings']) $(p + '-btn').onclick = () => { if (p === 'settings') notes(); pop(p, $(p + '-btn').getAttribute('aria-expanded') !== 'true'); };
document.addEventListener('pointerdown', e => { if (!e.target.closest('.menu-wrap')) pop(null, false); });
document.addEventListener('keydown', e => { if (e.key === 'Escape') pop(null, false); });

// ---------- commandes
function drag(el, fn, key) {
  const at = e => { const r = el.getBoundingClientRect(); fn(Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)), Math.max(0, Math.min(1, (e.clientY - r.top) / r.height))); setHsv(false); };
  let down = false;
  el.onpointerdown = e => { down = true; el.setPointerCapture(e.pointerId); at(e); };
  el.onpointermove = e => { if (down) at(e); };
  el.onpointerup = el.onpointercancel = () => { if (down) { down = false; setHsv(true); } };
  el.onkeydown = e => { const d = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, 1], ArrowDown: [0, -1] }[e.key]; if (d) { e.preventDefault(); key(...d); setHsv(true); } };
}
const unit = v => Math.max(0, Math.min(1, v));
const setHsv = save => change({ [well]: hsv2rgb(...hsv).map(Math.round) }, save);
drag($('sv'), (x, y) => { hsv[1] = x; hsv[2] = 1 - y; }, (x, y) => { hsv[1] = unit(hsv[1] + x * .02); hsv[2] = unit(hsv[2] + y * .02); });
drag($('hue'), x => { hsv[0] = x * 359.9; }, (x, y) => { hsv[0] = (hsv[0] + (x + y) * 3 + 360) % 360; });
$('w1').onclick = () => { well = 'color'; syncColor(); paint(); };
$('w2').onclick = () => { well = 'color2'; syncColor(); paint(); };
$('hex').oninput = e => { const v = '#' + e.target.value.replace(/^#/, ''), ok = /^#[0-9a-f]{6}$/i.test(v); e.target.setAttribute('aria-invalid', !ok); if (ok) { change({ [well]: rgb(v) }, true); syncColor(); paint(); } };
$('hex').onblur = paint;
$('hex').onkeydown = e => { if (e.key === 'Enter') e.target.blur(); };
for (const [id, k] of [['bri', 'brightness'], ['spd', 'speed']]) { $(id).oninput = e => change({ [k]: +e.target.value }); $(id).onchange = () => push(true); }
$('manage').onclick = () => manage(!look(sel).managed);
$('scope').onclick = e => { const v = e.target.dataset.v; if (v) { all = v === 'all'; paint(); if (all && !targets().length) toast('Aucun élément piloté pour l\'instant.'); } };
$('power').onclick = () => { cfg.power = !cfg.power; push(true); paint(); };
$('leds').onchange = e => { cfg.corsairLeds = Math.max(1, Math.min(204, Math.round(+e.target.value) || 60)); e.target.value = cfg.corsairLeds; push(true); };
$('autostart').onclick = e => { const b = e.currentTarget, on = b.getAttribute('aria-checked') !== 'true'; call('set_autostart', { on }).then(() => b.setAttribute('aria-checked', on)).catch(x => toast('Démarrage automatique impossible : ' + x)); };
async function setAdminStart(on) {
  const b = $('admin-start'); b.disabled = $('consent-yes').disabled = true;
  try {
    if (await call('set_admin_start', { on })) return true;
    adminStart = on; b.setAttribute('aria-checked', on);
  } catch (x) { toast('Réglage impossible : ' + x); }
  b.disabled = $('consent-yes').disabled = false;
}
$('admin-start').onclick = () => setAdminStart(!adminStart);
$('consent-yes').onclick = async () => { await call('admin_asked'); await setAdminStart(true); $('consent').close(); };
$('consent-no').onclick = () => $('consent').close();
$('consent').onclose = () => call('admin_asked');
$('openrgb').onclick = async e => {
  const b = e.currentTarget, on = !cfg.openrgb;
  const s = await call('snapshot'); orgb = s.openrgbInstalled; bridge = s.bridge;
  if (on && !orgb && !bridge) { notes(); return toast('Installez d\'abord OpenRGB.'); }
  b.disabled = true; b.setAttribute('aria-checked', on);
  if (on) toast('Démarrage d\'OpenRGB, quelques secondes.');
  try {
    const n = await call('set_openrgb', { on }); cfg.openrgb = on; bridge = (await call('snapshot')).bridge;
    if (n !== els.length) return location.reload();
    if (on) toast('Aucun nouvel appareil trouvé.');
  } catch (x) { toast('Réglage impossible : ' + x); }
  b.disabled = false; notes();
};
$('rescan').onclick = async e => {
  const b = e.currentTarget; b.disabled = true; b.textContent = 'Recherche en cours';
  try {
    const n = await call('rescan'); bridge = (await call('snapshot')).bridge;
    if (n !== els.length) return location.reload();
    notes(); toast('Aucun nouvel appareil trouvé.');
  } catch (x) { toast('Recherche impossible : ' + x); }
  b.disabled = false; b.textContent = 'Rechercher des appareils';
};
let held = false;
addEventListener('pointerdown', () => held = true, true); for (const t of ['pointerup', 'pointercancel']) addEventListener(t, () => held = false, true);
$('min').onclick = () => T?.window.getCurrentWindow().minimize();
$('close').onclick = () => T?.window.getCurrentWindow().close();
document.addEventListener('contextmenu', e => e.preventDefault());

async function start() {
  const s = await call('snapshot');
  els = s.elements; cfg = s.config; errs = s.errors; admin = s.admin; adminStart = s.adminStart; bridge = s.bridge; orgb = s.openrgbInstalled;
  // Couleurs de depart variees : chaque tube s'allume deja avec un caractere propre.
  const first = SCENES.flatMap(x => x[1].slice(0, 2)).map(rgb);
  els.forEach((e, i) => { cfg.looks[e.id] ??= { managed: false, color: first[i % first.length], color2: first[(i + 3) % first.length], effect: 'static', brightness: 80, speed: 40 }; });
  $('leds').value = cfg.corsairLeds; $('autostart').setAttribute('aria-checked', s.autostart); $('admin-start').setAttribute('aria-checked', adminStart);
  if (els.length) {
    sel = Math.max(0, els.findIndex((_, i) => look(i).managed));
    build(); names(); syncColor(); measure(); paint();
    new ResizeObserver(() => { measure(); paint(); }).observe($('stage'));
    requestAnimationFrame(frame);
  } else { $('hint').hidden = false; $('hint').textContent = 'Aucun appareil RGB détecté. Ouvrez les réglages pour voir le détail.'; $('controls').inert = true; $('manage').inert = true; }
  await call('ready');
  if (!admin && !adminStart && !cfg.adminAsked && needsAdmin()) $('consent').showModal();
  setInterval(async () => {
    if (document.hidden || $('consent').open) return;
    // Un appareil vient d'apparaitre : l'interface se reconstruit, sauf pendant un geste ou un menu ouvert.
    if (!held && $('settings').hidden && $('scenes').hidden && await call('count') !== els.length) return location.reload();
    const n = await call('errors'), k = Object.keys(n).find(x => n[x] !== errs[x]);
    errs = n; if (k) toast(`${k} : ${n[k]}`);
  }, 2500);
}
start();
