'use strict';
// zecnero.de pool page (German at /pool/, English at /en/pool/): reads the pool's
// JSON API under /pool/api/ (no external requests, no inline code, so that the
// CSP default-src 'self' holds). A miner's stats open from ?addr=N1… or #N1….
const API = '/pool/api/';
const NEROS = 1e8;
const EN = document.documentElement.lang === 'en';
const LOC = EN ? 'en-GB' : 'de-DE';
const T = EN ? {
  ago: (n, u) => n + ' ' + u + ' ago', days: 'days',
  st: {pending: 'pending', confirmed: 'confirmed', mature: 'mature', orphaned: 'orphaned'},
  waiting: 'waiting for node', splitBad: 'split failing', nodata: 'no data',
  workers: ' workers', mature: ' mature · ', orphaned: ' orphaned', none: 'none found yet',
  inWindow: ' miners in the window', miners: ' miners', reward: 'Reward ', fee: 'of which fee ', nofee: 'no pool fee (promotion)',
  ph: 'N1YOURADDRESS.rig1', noBlocks: 'No blocks found yet.', noShares: 'No shares in the last 24 hours.',
  noPayouts: 'No payouts yet.', ofWhich: 'of which mature ', badAddr: "That's not a transparent Zecnero address (N1…).",
  noData: 'No data', enter: 'Please enter a transparent address (N1…), without a worker name.'
} : {
  ago: (n, u) => 'vor ' + n + ' ' + u, days: 'Tagen',
  st: {pending: 'ausstehend', confirmed: 'bestätigt', mature: 'reif', orphaned: 'verwaist'},
  waiting: 'wartet auf Node', splitBad: 'Aufteilung gestört', nodata: 'keine Daten',
  workers: ' Worker', mature: ' reif · ', orphaned: ' verwaist', none: 'noch kein Block gefunden',
  inWindow: ' Miner im Fenster', miners: ' Miner', reward: 'Belohnung ', fee: 'davon Gebühr ', nofee: 'keine Pool-Gebühr (Aktion)',
  ph: 'N1DEINEADRESSE.rechner1', noBlocks: 'Noch keine Blöcke gefunden.', noShares: 'Keine Shares in den letzten 24 Stunden.',
  noPayouts: 'Noch keine Auszahlungen.', ofWhich: 'davon reif ', badAddr: 'Das ist keine transparente Zecnero-Adresse (N1…).',
  noData: 'Keine Daten', enter: 'Bitte eine transparente Adresse (N1…) eingeben, ohne Worker-Namen.'
};

const $ = (id) => document.getElementById(id);
const fmt = (n, d = 0) => n == null ? '–' : Number(n).toLocaleString(LOC, {maximumFractionDigits: d});
const zmr = (neros) => neros == null ? '–' : fmt(neros / NEROS, 8) + ' ZMR';
function hs(h) {
  if (h == null) return '–';
  const u = ['H/s', 'kH/s', 'MH/s', 'GH/s'];
  let i = 0;
  while (h >= 1000 && i < 3) { h /= 1000; i++; }
  return fmt(h, i || h < 10 ? 2 : 1) + ' ' + u[i];
}
function ago(t) {
  if (!t) return '–';
  const s = Math.max(0, Math.round(Date.now() / 1000 - t));
  if (s < 90) return T.ago(s, 's');
  if (s < 5400) return T.ago(Math.round(s / 60), 'min');
  if (s < 172800) return T.ago(Math.round(s / 3600), 'h');
  return T.ago(Math.round(s / 86400), T.days);
}
const STATUS = T.st;
function status(b) {
  let t = STATUS[b.status] || b.status;
  if (b.status === 'confirmed') t += ' (' + b.confirmations + '/100)';
  return t;
}
const EXPLORER = 'https://explorer.zecnero.org/block/';
// Höhe als Link zum Explorer; verwaiste Blöcke ohne Link (an der Höhe steht ein anderer Block).
function heightCell(tr, b) {
  const td = cell(tr, '');
  td.title = b.hash;
  if (b.status === 'orphaned') { td.textContent = fmt(b.height); return td; }
  const a = document.createElement('a');
  a.href = EXPLORER + b.height; a.rel = 'noopener'; a.textContent = fmt(b.height);
  td.appendChild(a);
  return td;
}
const short = (s, n = 10) => s && s.length > 2 * n + 1 ? s.slice(0, n) + '…' + s.slice(-n) : (s || '–');

function cell(tr, text, cls) {
  const td = document.createElement('td');
  td.textContent = text;
  if (cls) td.className = cls;
  tr.appendChild(td);
  return td;
}
function fill(tbody, rows, cols, empty) {
  tbody.replaceChildren();
  if (!rows.length) {
    const tr = document.createElement('tr');
    cell(tr, empty, 'small').colSpan = cols;
    tbody.appendChild(tr);
  }
  return tbody;
}
async function get(path) {
  const r = await fetch(API + path, {cache: 'no-store'});
  const d = await r.json();
  if (!r.ok) throw new Error(d.error || ('HTTP ' + r.status));
  return d;
}

async function loadStats() {
  try {
    const d = await get('stats');
    const p = d.pool, n = d.network, w = d.window, t = d.template;
    const b = $('badge');
    if (!n) { b.textContent = T.waiting; b.className = 'badge warn'; }
    else if (t && !t.split) { b.textContent = T.splitBad; b.className = 'badge warn'; }
    else { b.textContent = 'online'; b.className = 'badge ok'; }

    $('hash10').textContent = hs(p.hashrate_10m);
    $('hash60').textContent = '1 h: ' + hs(p.hashrate_1h);
    $('miners').textContent = fmt(p.miners);
    $('workers').textContent = fmt(p.workers) + T.workers;
    $('height').textContent = n ? fmt(n.height) : '–';
    $('algo').textContent = n ? n.algorithm : '';
    $('diff').textContent = n ? fmt(n.difficulty) : '–';
    const counts = p.blocks || {};
    const total = Object.values(counts).reduce((a, c) => a + c, 0);
    $('found').textContent = fmt(total);
    $('found2').textContent = fmt(counts.mature || 0) + T.mature + fmt(counts.orphaned || 0) + T.orphaned;
    if (d.last_block) {
      $('last').replaceChildren();
      if (d.last_block.status === 'orphaned') $('last').textContent = fmt(d.last_block.height);
      else { const a = document.createElement('a'); a.href = EXPLORER + d.last_block.height; a.rel = 'noopener'; a.textContent = fmt(d.last_block.height); $('last').appendChild(a); }
      $('last').classList.remove('txt');
      $('last2').textContent = ago(d.last_block.time) + ' · ' + status(d.last_block);
    } else {
      $('last').textContent = T.none;
      $('last').classList.add('txt');
      $('last2').textContent = '';
    }
    if (w.size) {
      $('window').textContent = fmt(Math.min(100, 100 * w.filled / w.size), 0) + ' %';
      $('window2').textContent = fmt(w.miners) + T.inWindow;
    }
    if (t && t.split) {
      $('next').textContent = fmt(t.paid.length) + T.miners;
      $('next2').replaceChildren(
        document.createTextNode(T.reward + zmr(t.reward)),
        document.createElement('br'),
        document.createTextNode(p.fee_ppm === 0 ? T.nofee : T.fee + zmr(t.fee) + ' (' + fmt(t.fee * 100 / t.reward, 0) + ' %)'));
    } else {
      $('next').textContent = '–';
      $('next2').replaceChildren();
    }
    const fee = fmt(p.fee_ppm / 10000, 2) + ' %';
    $('fee').textContent = fee;
    $('fee2').textContent = fee;
    $('factor').textContent = fmt(p.window_factor_percent) + ' %';
    $('minpay').textContent = zmr(p.min_payout);
    $('maxout').textContent = fmt(p.max_outputs);
    if (n) $('cmd').textContent = './xmrig-zecnero -o zecnero.de:3334 --tls -a ' + n.algorithm + ' -u ' + T.ph + ' -p x';
    $('upd').textContent = ago(d.time);
  } catch (e) {
    const b = $('badge');
    b.textContent = T.nodata;
    b.className = 'badge bad';
  }
}

async function loadBlocks() {
  try {
    const d = await get('blocks');
    const tb = fill($('blocks'), d.blocks, 7, T.noBlocks);
    for (const b of d.blocks) {
      const tr = document.createElement('tr');
      heightCell(tr, b);
      cell(tr, ago(b.time)).title = new Date(b.time * 1000).toLocaleString(LOC);
      cell(tr, short(b.finder.split('.')[0], 6), 'mono').title = b.finder;
      cell(tr, zmr(b.reward), 'r');
      cell(tr, fmt(b.miners), 'r');
      cell(tr, b.effort_percent != null ? fmt(b.effort_percent) + ' %' : '–', 'r');
      cell(tr, status(b), 'st-' + b.status);
      tb.appendChild(tr);
    }
  } catch (e) { /* keep the last table */ }
}

const ADDRESS = /^[A-Za-z0-9]{20,64}$/;
let address = '';

async function loadMiner() {
  if (!address) return;
  const err = $('minererr');
  try {
    const d = await get('miner/' + encodeURIComponent(address));
    err.hidden = true;
    $('miner').hidden = false;
    $('m-hash10').textContent = hs(d.hashrate_10m);
    $('m-hash60').textContent = '1 h: ' + hs(d.hashrate_1h);
    $('m-share').textContent = fmt(d.window.percent, 3) + ' %';
    $('m-next').textContent = zmr(d.next_block);
    $('m-credit').textContent = zmr(d.credit);
    const paid = d.paid || {};
    $('m-paid').textContent = zmr((paid.confirmed || 0) + (paid.mature || 0) + (paid.pending || 0));
    $('m-paid2').textContent = T.ofWhich + zmr(paid.mature || 0);

    if (window.zmrChart && d.history) window.zmrChart($('m-chart'), d.history.points, d.history.step);
    const wt = fill($('m-workers'), d.workers, 4, T.noShares);
    for (const w of d.workers) {
      const tr = document.createElement('tr');
      cell(tr, w.name);
      cell(tr, hs(w.hashrate_10m), 'r');
      cell(tr, hs(w.hashrate_1h), 'r');
      cell(tr, ago(w.last_share), 'r');
      wt.appendChild(tr);
    }
    const pt = fill($('m-payouts'), d.payouts, 4, T.noPayouts);
    for (const p of d.payouts) {
      const tr = document.createElement('tr');
      heightCell(tr, p);
      cell(tr, ago(p.time)).title = new Date(p.time * 1000).toLocaleString(LOC);
      cell(tr, zmr(p.amount), 'r');
      cell(tr, status(p), 'st-' + p.status);
      pt.appendChild(tr);
    }
  } catch (e) {
    $('miner').hidden = true;
    err.textContent = e.message === 'invalid address'
      ? T.badAddr
      : T.noData + ' (' + e.message + ').';
    err.hidden = false;
  }
}

function show(byHand) {
  const a = $('addr').value.trim();
  const err = $('minererr');
  if (!ADDRESS.test(a)) {
    $('miner').hidden = true;
    err.textContent = T.enter;
    err.hidden = false;
    return;
  }
  address = a;
  // Mit Adresse steht „Deine Statistik“ ganz oben; nach Eingabe von Hand dorthin springen.
  const sec = $('mystats'), main = sec && sec.parentElement;
  if (main && main.firstElementChild !== sec) {
    main.prepend(sec);
    if (byHand) window.scrollTo(0, 0);
  }
  const want = location.pathname + '?addr=' + encodeURIComponent(a);
  if (location.pathname + location.search + location.hash !== want) history.replaceState(null, '', want);
  document.querySelectorAll('a[data-lang-link]').forEach((l) => { l.href = l.getAttribute('href').split(/[?#]/)[0] + '?addr=' + encodeURIComponent(a); });
  loadMiner();
}

$('show').addEventListener('click', () => show(true));
$('addr').addEventListener('keydown', (e) => { if (e.key === 'Enter') show(true); });
// ?addr=N1… (Link von der Startseite), alte Links mit #N1…, sonst die im Browser gemerkte Adresse.
let start = new URLSearchParams(location.search).get('addr') || '';
if (!start && location.hash.length > 1) start = decodeURIComponent(location.hash.slice(1));
if (!start) { try { start = localStorage.getItem('zecnero.addr') || ''; } catch (e) { start = ''; } }
if (start) {
  $('addr').value = start.split('.')[0];
  show();
}
loadStats();
loadBlocks();
setInterval(() => { loadStats(); loadBlocks(); loadMiner(); }, 30000);
