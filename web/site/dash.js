'use strict';
// zecnero.de: Live-Werte des Pools für Start- und Pool-Seite (Deutsch oder Englisch nach <html lang>).
// Liest /pool/api/stats und /pool/api/history/<24h|7d|30d>. Füllt jedes Element mit data-d="<schlüssel>"
// (fehlende Elemente werden übersprungen) und zeichnet den Hashrate-Verlauf in #chart.
// Keine fremden Anfragen, kein Inline-Code, keine style-Attribute (CSP default-src 'self').
(function () {
const EN = document.documentElement.lang === 'en';
const LOC = EN ? 'en-GB' : 'de-DE';
const BLOCK_SECS = 75;                 // Zielblockzeit laut Zecnero-Protokoll
const EXPLORER = 'https://explorer.zecnero.org/block/';
const FALLBACK_REWARD = 606250000;     // Miner-Anteil je Block in neros (6,25 ZMR minus 3 % Founder)
const T = EN ? {
  net: '% of the network', workers: n => n + (n === '1' ? ' worker' : ' workers'), none: 'none found yet',
  st: {pending: 'pending', confirmed: 'confirmed', mature: 'mature', orphaned: 'orphaned'},
  since: 'round running for ', noLuck: 'no block yet', blocks: n => 'over ' + n + (n === '1' ? ' block' : ' blocks'),
  ttb: 'on average, varies a lot', perkh: 'per kH/s and day, expected', full: 'full in ', len: 'window covers ',
  atRate: ' at the current pool rate', ago: v => v + ' ago', days: 'days', day: 'day', h: 'h', min: 'min',
  approx: '≈ ', table: 'Values as a table', time: 'Time', pool: 'Pool', miners: 'Miners', netshare: 'of the network',
  noData: 'No data yet.', since2: 'data since ', chartLabel: 'Pool hash rate'
} : {
  net: '% des Netzes', workers: n => n + ' Worker', none: 'noch kein Block gefunden',
  st: {pending: 'ausstehend', confirmed: 'bestätigt', mature: 'reif', orphaned: 'verwaist'},
  since: 'Runde läuft seit ', noLuck: 'noch kein Block', blocks: n => 'über ' + n + (n === '1' ? ' Block' : ' Blöcke'),
  ttb: 'im Mittel, schwankt stark', perkh: 'je kH/s und Tag, Erwartungswert', full: 'voll in ', len: 'Fenster umfasst ',
  atRate: ' bei aktueller Pool-Hashrate', ago: v => 'vor ' + v, days: 'Tagen', day: 'Tag', h: 'h', min: 'min',
  approx: '≈ ', table: 'Werte als Tabelle', time: 'Zeit', pool: 'Pool', miners: 'Miner', netshare: 'des Netzes',
  noData: 'Noch keine Daten.', since2: 'Daten seit ', chartLabel: 'Pool-Hashrate'
};

const fmt = (n, d = 0) => n == null || !isFinite(n) ? '–' : Number(n).toLocaleString(LOC, {maximumFractionDigits: d});
function hs(h) {
  if (h == null) return '–';
  const u = ['H/s', 'kH/s', 'MH/s', 'GH/s'];
  let i = 0;
  while (h >= 1000 && i < 3) { h /= 1000; i++; }
  return fmt(h, i || h < 10 ? 2 : 1) + ' ' + u[i];
}
// Dauer in Sekunden, grob: „3 min“, „5 h“, „4,8 Tage“ (für Schätzungen).
// dative: „in 4,8 Tagen“ statt „4,8 Tage“.
function dur(s, dative) {
  if (!isFinite(s) || s <= 0) return '–';
  if (s < 5400) return fmt(Math.max(1, Math.round(s / 60))) + ' ' + T.min;
  if (s < 172800) return fmt(s / 3600, s < 36000 ? 1 : 0) + ' ' + T.h;
  const d = s / 86400;
  return fmt(d, d < 10 ? 1 : 0) + ' ' + (EN ? 'days' : dative ? 'Tagen' : 'Tage');
}
function age(t) {
  const s = Math.max(0, Math.round(Date.now() / 1000 - t));
  return s < 90 ? s + ' s' : s < 5400 ? Math.round(s / 60) + ' min' : s < 172800 ? Math.round(s / 3600) + ' h' : fmt(s / 86400, 1) + ' ' + (EN ? 'days' : 'Tagen');
}
function ago(t) { return t ? T.ago(age(t)) : '–'; }
function set(key, text) { document.querySelectorAll('[data-d="' + key + '"]').forEach(e => { e.textContent = text; }); }
function setLink(key, text, href) {
  document.querySelectorAll('[data-d="' + key + '"]').forEach(e => {
    e.replaceChildren();
    if (href) {
      const a = document.createElement('a');
      a.href = href; a.rel = 'noopener'; a.textContent = text;
      e.appendChild(a);
    } else e.textContent = text;
  });
}
function cls(key, name, on) { document.querySelectorAll('[data-d="' + key + '"]').forEach(e => e.classList.toggle(name, on)); }

async function stats() {
  let d;
  try {
    const r = await fetch('/pool/api/stats', {cache: 'no-store'});
    if (!r.ok) return;
    d = await r.json();
  } catch (e) { return; }
  const p = d.pool, n = d.network, w = d.window, t = d.template, round = d.round || {};
  const poolRate = p.hashrate_1h || p.hashrate_10m;   // für Schätzungen die ruhigere 1-h-Rate
  const netRate = n && n.hashrate;

  set('poolhash', hs(p.hashrate_10m));
  set('poolhash1h', '1 h: ' + hs(p.hashrate_1h));
  set('poolshare', netRate ? fmt(100 * p.hashrate_10m / netRate, 3) + ' ' + T.net : '');
  set('miners', fmt(p.miners));
  set('workers', T.workers(fmt(p.workers)));
  if (n) {
    set('height', fmt(n.height));
    set('nethash', hs(netRate));
    set('diff', fmt(n.difficulty));
  }

  // Letzter Pool-Block mit Link zum offiziellen Explorer (verwaiste Blöcke ohne Link: an der Höhe steht ein anderer Block).
  const lb = d.last_block;
  setLink('last', lb ? fmt(lb.height) : T.none, lb && lb.status !== 'orphaned' ? EXPLORER + lb.height : null);
  cls('last', 'txt', !lb);
  set('last2', lb ? ago(lb.time) + ' · ' + (T.st[lb.status] || lb.status) + (lb.effort_percent != null ? ' · Effort ' + fmt(lb.effort_percent) + ' %' : '') : '');

  // Effort der laufenden Runde und Luck (Effort aller Runden zusammen; unter 100 % = Glück).
  set('effort', round.effort_percent != null ? fmt(round.effort_percent, 1) + ' %' : '–');
  set('effort2', round.start ? T.since + age(round.start) : '');
  const luck = p.luck || {};
  set('luck', luck.effort_percent != null ? fmt(luck.effort_percent, 0) + ' %' : '–');
  set('luck2', luck.blocks ? T.blocks(fmt(luck.blocks)) : T.noLuck);

  // Erwartete Zeit bis zum nächsten Pool-Block: Netz-Difficulty / Pool-Hashrate.
  if (n && poolRate > 0) {
    set('ttb', T.approx + dur(n.difficulty / poolRate));
    set('ttb2', T.ttb);
  }

  // Erwarteter Ertrag je kH/s und Tag: Anteil am Netz × Blöcke je Tag × Miner-Anteil × (1 − Gebühr).
  if (netRate > 0) {
    const reward = t && t.reward ? t.reward : FALLBACK_REWARD;
    const perDay = 1000 / netRate * (86400 / BLOCK_SECS) * reward * (1 - p.fee_ppm / 1e6) / 1e8;
    set('perkh', fmt(perDay, 4) + ' ZMR');
    set('perkh2', T.perkh);
  }

  // PPLNS-Fenster: Füllstand, Zeit bis voll und Länge bei der aktuellen Pool-Hashrate.
  if (w && w.size) {
    const pct = Math.min(100, 100 * w.filled / w.size);
    set('window', fmt(pct, pct < 10 ? 1 : 0) + ' %');
    if (poolRate > 0) {
      set('window2', pct < 100 ? T.full + T.approx + dur((w.size - w.filled) / poolRate, true) : T.len + T.approx + dur(w.size / poolRate));
      set('windowlen', T.approx + dur(w.size / poolRate));
    }
  }
  document.dispatchEvent(new CustomEvent('zmr:stats', {detail: d}));
}

// ---------- Hashrate-Verlauf (SVG, eine Reihe, Fadenkreuz mit Tooltip) ----------
const SVGNS = 'http://www.w3.org/2000/svg';
function el(name, attrs, parent) {
  const e = document.createElementNS(SVGNS, name);
  for (const k in attrs) e.setAttribute(k, attrs[k]);
  if (parent) parent.appendChild(e);
  return e;
}
function niceMax(v) {
  if (!(v > 0)) return 1;
  const p = Math.pow(10, Math.floor(Math.log10(v)));
  for (const m of [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}
function timeLabel(t, span) {
  const dt = new Date(t * 1000);
  return span <= 2 * 86400
    ? dt.toLocaleTimeString(LOC, {hour: '2-digit', minute: '2-digit'})
    : dt.toLocaleDateString(LOC, {day: '2-digit', month: '2-digit'});
}
function fullTime(t) { return new Date(t * 1000).toLocaleString(LOC, {weekday: 'short', day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit'}); }

// pts: [[unixzeit, hashrate, netz-hashrate|null, miner|undefined], …]; box: Element mit .chart-svg, .chart-tip, optional .chart-table.
function drawChart(box, pts, step) {
  const holder = box.querySelector('.chart-svg');
  const tip = box.querySelector('.chart-tip');
  holder.replaceChildren();
  tip.hidden = true;
  if (!pts.length) { holder.textContent = T.noData; return; }

  const W = Math.max(280, holder.clientWidth || 600), H = 190;
  const m = {l: 64, r: 10, t: 10, b: 24};
  const t0 = pts[0][0], t1 = pts[pts.length - 1][0] + step;
  const span = Math.max(step, t1 - t0);
  const yMax = niceMax(Math.max(...pts.map(p => p[1])) * 1.1);
  const x = t => m.l + (t - t0) / span * (W - m.l - m.r);
  const y = v => m.t + (1 - v / yMax) * (H - m.t - m.b);
  const lo = Math.min(...pts.map(p => p[1])), hi = Math.max(...pts.map(p => p[1]));
  const svg = el('svg', {viewBox: '0 0 ' + W + ' ' + H, width: W, height: H, role: 'img',
    'aria-label': T.chartLabel + ': ' + hs(lo) + ' – ' + hs(hi) + ', ' + timeLabel(t0, span) + ' – ' + timeLabel(t1, span)}, holder);

  // Raster und y-Achse: dezent, 4 Linien.
  for (let i = 0; i <= 4; i++) {
    const v = yMax * i / 4, yy = y(v);
    el('line', {x1: m.l, x2: W - m.r, y1: yy, y2: yy, stroke: '#262a33', 'stroke-width': 1}, svg);
    const lab = el('text', {x: m.l - 8, y: yy + 4, 'text-anchor': 'end', fill: '#9aa1ad', 'font-size': 11}, svg);
    lab.textContent = hs(v);
  }
  // x-Achse: etwa 5 Beschriftungen.
  const n = Math.min(5, pts.length);
  for (let i = 0; i < n; i++) {
    const tt = t0 + span * (i + 0.5) / n;
    const lab = el('text', {x: x(tt), y: H - 6, 'text-anchor': 'middle', fill: '#9aa1ad', 'font-size': 11}, svg);
    lab.textContent = timeLabel(tt, span);
  }

  // Fläche und Linie: Punkt in der Mitte des Intervalls.
  const mid = p => x(p[0] + step / 2);
  let line = '';
  pts.forEach((p, i) => { line += (i ? 'L' : 'M') + mid(p).toFixed(1) + ' ' + y(p[1]).toFixed(1); });
  const base = y(0).toFixed(1);
  el('path', {d: line + 'L' + mid(pts[pts.length - 1]).toFixed(1) + ' ' + base + 'L' + mid(pts[0]).toFixed(1) + ' ' + base + 'Z', fill: '#f2b33d', 'fill-opacity': 0.12}, svg);
  el('path', {d: line, fill: 'none', stroke: '#f2b33d', 'stroke-width': 2, 'stroke-linejoin': 'round', 'stroke-linecap': 'round'}, svg);
  el('line', {x1: m.l, x2: W - m.r, y1: base, y2: base, stroke: '#3d444d', 'stroke-width': 1}, svg);

  // Hover: Fadenkreuz, Punkt mit Ring, Tooltip. Trefferfläche = ganzer Plot.
  const cross = el('line', {y1: m.t, y2: H - m.b, stroke: '#9aa1ad', 'stroke-width': 1, 'stroke-dasharray': '3 3', visibility: 'hidden'}, svg);
  const dot = el('circle', {r: 4, fill: '#f2b33d', stroke: '#181b22', 'stroke-width': 2, visibility: 'hidden'}, svg);
  const hit = el('rect', {x: m.l, y: m.t, width: W - m.l - m.r, height: H - m.t - m.b, fill: 'transparent'}, svg);
  function show(ev) {
    const r = svg.getBoundingClientRect();
    const px = (ev.clientX - r.left) * W / r.width;
    let best = 0;
    pts.forEach((p, i) => { if (Math.abs(mid(p) - px) < Math.abs(mid(pts[best]) - px)) best = i; });
    const p = pts[best], cx = mid(p), cy = y(p[1]);
    cross.setAttribute('x1', cx); cross.setAttribute('x2', cx); cross.setAttribute('visibility', 'visible');
    dot.setAttribute('cx', cx); dot.setAttribute('cy', cy); dot.setAttribute('visibility', 'visible');
    tip.replaceChildren();
    const b = document.createElement('strong'); b.textContent = hs(p[1]); tip.appendChild(b);
    const lines = [fullTime(p[0]) + (step > 600 ? ' (+' + dur(step) + ')' : '')];
    if (p[2]) lines.push(fmt(100 * p[1] / p[2], 3) + ' % ' + T.netshare);
    if (p[3] != null) lines.push(fmt(p[3]) + ' ' + T.miners + (p[4] != null ? ' · ' + T.workers(fmt(p[4])) : ''));
    for (const l of lines) { const s = document.createElement('span'); s.textContent = l; tip.appendChild(s); }
    tip.hidden = false;
    const left = cx / W * r.width;
    tip.style.left = Math.min(Math.max(0, left - tip.offsetWidth / 2), r.width - tip.offsetWidth) + 'px';
  }
  function hide() { cross.setAttribute('visibility', 'hidden'); dot.setAttribute('visibility', 'hidden'); tip.hidden = true; }
  hit.addEventListener('pointermove', show);
  hit.addEventListener('pointerdown', show);
  hit.addEventListener('pointerleave', hide);

  // Tabellenansicht (für Screenreader und zum Nachlesen).
  const tb = box.querySelector('.chart-table tbody');
  if (tb) {
    tb.replaceChildren();
    for (const p of pts.slice().reverse()) {
      const tr = document.createElement('tr');
      for (const [v, c] of [[fullTime(p[0]), ''], [hs(p[1]), 'r'], [p[2] ? fmt(100 * p[1] / p[2], 3) + ' %' : '–', 'r'], [p[3] != null ? fmt(p[3]) : '–', 'r']]) {
        const td = document.createElement('td'); td.textContent = v; if (c) td.className = c; tr.appendChild(td);
      }
      tb.appendChild(tr);
    }
  }
  const note = box.querySelector('.chart-note');
  if (note) note.textContent = T.since2 + fullTime(pts[0][0]);
}

let range = '24h', cache = null;
async function history() {
  const box = document.getElementById('chart');
  if (!box) return;
  try {
    const r = await fetch('/pool/api/history/' + range, {cache: 'no-store'});
    if (!r.ok) return;
    cache = await r.json();
    drawChart(box, cache.points, cache.step);
  } catch (e) { /* letzter Stand bleibt */ }
}
function initChart() {
  const box = document.getElementById('chart');
  if (!box) return;
  box.querySelectorAll('[data-range]').forEach(b => b.addEventListener('click', () => {
    range = b.dataset.range;
    box.querySelectorAll('[data-range]').forEach(o => o.setAttribute('aria-pressed', String(o === b)));
    history();
  }));
  let rt;
  window.addEventListener('resize', () => { clearTimeout(rt); rt = setTimeout(() => { if (cache) drawChart(box, cache.points, cache.step); }, 150); });
  history();
}

window.zmrChart = drawChart;   // für die Miner-Statistik auf der Pool-Seite
window.zmrExplorer = EXPLORER;
stats(); setInterval(stats, 30000);
initChart(); setInterval(history, 300000);
})();
