// zecnero.de: Zustand des Pool-Nodes (status.json) und Live-Werte zur Verteilung. Deutsch oder Englisch nach <html lang>.
// Die Pool-Kacheln und den Verlauf füllt dash.js.
(function () {
const EN = document.documentElement.lang === 'en';
const T = EN
  ? { down: 'down', sync: 'syncing …', online: 'online', nodata: 'no data', net: '% of the network', last: 'last block ', workers: n => n + (n === '1' ? ' worker' : ' workers'), noblock: 'none found yet', st: {pending: 'pending', confirmed: 'confirmed', mature: 'mature', orphaned: 'orphaned'} }
  : { down: 'gestört', sync: 'synchronisiert …', online: 'online', nodata: 'keine Daten', net: '% des Netzes', last: 'letzter Block ', workers: n => n + ' Worker', noblock: 'noch kein Block gefunden', st: {pending: 'ausstehend', confirmed: 'bestätigt', mature: 'reif', orphaned: 'verwaist'} };
const LOC = EN ? 'en-GB' : 'de-DE';
const $ = id => document.getElementById(id);
const fmt = (n, d = 0) => n == null ? '–' : Number(n).toLocaleString(LOC, {maximumFractionDigits: d});
function ago(t) {
  if (!t) return '–';
  const s = Math.max(0, Math.round(Date.now() / 1000 - t));
  const v = s < 90 ? s + ' s' : s < 5400 ? Math.round(s / 60) + ' min' : s < 172800 ? Math.round(s / 3600) + ' h' : Math.round(s / 86400) + (EN ? ' days' : ' Tagen');
  return EN ? v + ' ago' : 'vor ' + v;
}
async function load() {
  if (!$('badge')) return;
  try {
    const r = await fetch('/status.json', {cache: 'no-store'}); const d = await r.json();
    const stale = Date.now() / 1000 - d.updated > 300;
    const b = $('badge');
    if (!d.node_ok || stale) { b.textContent = T.down; b.className = 'badge bad'; }
    else if (!d.synced) { b.textContent = T.sync; b.className = 'badge warn'; }
    else { b.textContent = T.online; b.className = 'badge ok'; }
    $('tip').textContent = d.tip_time ? T.last + ago(d.tip_time) : '–';
    $('peers').textContent = fmt((d.peers_in || 0) + (d.peers_out || 0));
    $('ver').textContent = d.version || '–';
    $('upd').textContent = ago(d.updated);
  } catch (e) { const b = $('badge'); b.textContent = T.nodata; b.className = 'badge bad'; }
}

// „So wird verteilt“: Werte aus der laufenden Pool-Konfiguration und der aktuellen Vorlage
// (aus derselben Abfrage wie dash.js, Ereignis zmr:stats).
function poolStats(d) {
  const ex = $('pv-example');
  try {
    const p = d.pool, t = d.template;
    if (!ex) return;
    const zmr = n => fmt(n / 1e8, 4) + ' ZMR';
    const set = (k, v) => document.querySelectorAll('[data-pv="' + k + '"]').forEach(e => { e.textContent = v; });
    set('factor', fmt(p.window_factor_percent) + ' %');
    set('fee', fmt(p.fee_ppm / 10000, 2) + ' %');
    set('minpay', fmt(p.min_payout / 1e8, 8) + ' ZMR');
    set('maxout', fmt(p.max_outputs));
    if (t && t.reward) {
      const fee = t.fee != null ? t.fee : Math.floor(t.reward * p.fee_ppm / 1e6), rest = t.reward - fee;
      const pct = fmt(p.fee_ppm / 10000, 2) + ' %';
      if (p.fee_ppm === 0) {
        // Aktion ohne Gebühr: der ganze Miner-Anteil geht an die Miner (nur Rundungsreste von wenigen neros bleiben übrig).
        ex.textContent = EN
          ? 'Example with the current block: it brings ' + zmr(t.reward) + ' miner share. There is no pool fee right now, so all of it goes to the miners. If you have 10 % of the share difficulty in the window, you get ' + zmr(t.reward / 10) + '.'
          : 'Rechenbeispiel mit dem aktuellen Block: Er bringt ' + zmr(t.reward) + ' Miner-Anteil. Derzeit gibt es keine Pool-Gebühr, alles geht an die Miner. Hast du 10 % der Share-Schwierigkeit im Fenster, bekommst du ' + zmr(t.reward / 10) + '.';
        return;
      }
      ex.textContent = EN
        ? 'Example with the current block: it brings ' + zmr(t.reward) + ' miner share. ' + pct + ' = ' + zmr(fee) + ' goes to the fee and ' + zmr(rest) + ' to the miners. If you have 10 % of the share difficulty in the window, you get ' + zmr(rest / 10) + '.'
        : 'Rechenbeispiel mit dem aktuellen Block: Er bringt ' + zmr(t.reward) + ' Miner-Anteil. ' + pct + ' = ' + zmr(fee) + ' gehen als Gebühr ab, ' + zmr(rest) + ' an die Miner. Hast du 10 % der Share-Schwierigkeit im Fenster, bekommst du ' + zmr(rest / 10) + '.';
    }
  } catch (e) { /* statischer Text bleibt */ }
}
load(); setInterval(load, 30000);
document.addEventListener('zmr:stats', e => poolStats(e.detail));
})();
