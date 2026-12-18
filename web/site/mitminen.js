// zecnero.de – „Mitminen in 1 Minute“ / “Start mining in 1 minute”: Tabs, Kopieren,
// Adresse und Gerätename in die Befehle, Link zur eigenen Statistik, Thread-Rechner.
// Eigenes Skript ohne fremde Quellen (CSP default-src 'self'). Die Adresse wird nur
// gespeichert, wenn der Haken „merken“ gesetzt ist, und dann nur im Browser (localStorage).
(function () {
  const $ = id => document.getElementById(id);
  const sec = $('start');
  if (!sec) return;
  sec.classList.add('js');
  const EN = document.documentElement.lang === 'en';
  const T = EN ? {
    copy: 'Copy', copied: 'Copied ✓', select: 'Select it',
    hello: 'Enter your address and the commands below are filled in, plus a link to your stats.',
    shielded: "That's a shielded address. The pool needs a transparent one (N1…).",
    length: 'An N1 address has 35 characters.',
    checksum: "The checksum doesn't match. Typo?",
    worker: 'Device name: up to 32 characters, A–Z a–z 0–9 _ -',
    ok: 'Address filled in below.',
    saved: 'Address filled in below and remembered in this browser.',
    threads: n => n + (n === 1 ? ' thread' : ' threads'),
    why: (mb, c, n, cpu, t) => mb + ' MB → max. ' + c + ' (2 MB each), ' + n + ' cores → max. ' + cpu + ' (one stays free) → ' + t,
    numbers: 'Please enter two whole numbers from 1.',
    ph: 'N1YOURADDRESS', rig: 'rig1', pool: '/en/pool/'
  } : {
    copy: 'Kopieren', copied: 'Kopiert ✓', select: 'Bitte markieren',
    hello: 'Trag deine Adresse ein, dann stehen unten fertige Befehle und der Link zu deiner Statistik.',
    shielded: 'Das ist eine abgeschirmte Adresse. Der Pool braucht eine transparente (N1…).',
    length: 'Eine N1-Adresse hat 35 Zeichen.',
    checksum: 'Prüfsumme stimmt nicht. Tippfehler?',
    worker: 'Gerätename: bis 32 Zeichen, A–Z a–z 0–9 _ -',
    ok: 'Adresse unten eingesetzt.',
    saved: 'Adresse unten eingesetzt und in diesem Browser gemerkt.',
    threads: n => n + (n === 1 ? ' Thread' : ' Threads'),
    why: (mb, c, n, cpu, t) => mb + ' MB → max. ' + c + ' (2 MB je Thread), ' + n + ' Kerne → max. ' + cpu + ' (einer bleibt frei) → ' + t,
    numbers: 'Bitte zwei ganze Zahlen ab 1 eingeben.',
    ph: 'N1DEINEADRESSE', rig: 'rechner1', pool: '/pool/'
  };

  // --- Tabs ---
  const tabs = Array.from(sec.querySelectorAll('[role="tab"]'));
  function select(tab, focus) {
    tabs.forEach(t => {
      const on = t === tab;
      t.setAttribute('aria-selected', on ? 'true' : 'false');
      t.tabIndex = on ? 0 : -1;
      $(t.getAttribute('aria-controls')).hidden = !on;
    });
    if (focus) tab.focus();
  }
  tabs.forEach((t, i) => {
    t.addEventListener('click', () => select(t));
    t.addEventListener('keydown', e => {
      const d = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
      if (d) { e.preventDefault(); select(tabs[(i + d + tabs.length) % tabs.length], true); }
    });
  });
  const ua = navigator.userAgent;
  let def = 'tab-win';
  if (/Macintosh|Mac OS X/.test(ua) && !/iPhone|iPad/.test(ua)) def = 'tab-mac';
  else if (/Linux|X11|CrOS/.test(ua) && !/Android/.test(ua)) def = 'tab-linux';
  select($(def));

  // --- Kopieren ---
  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) return navigator.clipboard.writeText(text);
    return new Promise((ok, fail) => {
      const ta = document.createElement('textarea');
      ta.value = text; ta.setAttribute('readonly', ''); ta.className = 'offscreen';
      document.body.appendChild(ta); ta.select();
      try { document.execCommand('copy') ? ok() : fail(); } catch (e) { fail(e); }
      ta.remove();
    });
  }
  sec.querySelectorAll('button.copy').forEach(b => {
    b.addEventListener('click', () => {
      const text = $(b.dataset.copy).textContent;
      copyText(text).then(() => { b.textContent = T.copied; }, () => { b.textContent = T.select; })
        .finally(() => setTimeout(() => { b.textContent = T.copy; }, 2000));
    });
  });

  // --- Adresse und Gerätename ---
  const B58 = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
  const WORKER = /^[A-Za-z0-9_-]{1,32}$/;
  const KEY_A = 'zecnero.addr', KEY_W = 'zecnero.worker';

  // Base58Check, 22 Byte, Mainnet-Präfix N1 (0x0bd3) oder N3 (0x0bd8). null = Browser kann es nicht prüfen.
  async function checksumOk(a) {
    if (!(window.crypto && crypto.subtle && window.BigInt)) return null;
    let n = 0n;
    for (const c of a) n = n * 58n + BigInt(B58.indexOf(c));
    const b = new Uint8Array(26);
    for (let i = 25; i >= 0; i--) { b[i] = Number(n & 255n); n >>= 8n; }
    if (n !== 0n) return false;
    const h1 = await crypto.subtle.digest('SHA-256', b.slice(0, 22));
    const h2 = new Uint8Array(await crypto.subtle.digest('SHA-256', h1));
    for (let i = 0; i < 4; i++) if (h2[i] !== b[22 + i]) return false;
    return b[0] === 0x0b && (b[1] === 0xd3 || b[1] === 0xd8);
  }

  function build(kind, addr, worker, el) {
    const a = addr || T.ph;
    switch (kind) {
      case 'sh': return 'curl -fsSL https://zecnero.de/start.sh | sh -s -- ' + a + (worker ? '.' + worker : '');
      case 'win': return '& ([scriptblock]::Create((irm https://zecnero.de/start.ps1))) -Address ' + a + (worker ? ' -Worker ' + worker : '');
      case 'manual': return './xmrig-zecnero -o zecnero.de:3334 --tls -a rx/zecnero2 -u ' + a + '.' + (worker || el.dataset.rig) + ' -p x -t 4';
    }
    return el.textContent;
  }
  const cmds = Array.from(sec.querySelectorAll('[data-cmd]'));
  cmds.forEach(el => {
    if (el.dataset.cmd === 'manual') el.dataset.rig = (el.textContent.match(/\.([A-Za-z0-9_-]+) -p/) || [0, T.rig])[1];
  });

  const inp = $('myaddr'), wrk = $('myworker'), msg = $('myaddr-msg');
  const stat = $('statbtn'), rem = $('remember'), forget = $('forget');
  let store = null;
  try { store = window.localStorage; } catch (e) { store = null; }
  if (!store) rem.parentNode.hidden = true;

  // Mit gültiger Adresse braucht man die Anleitung zum Erzeugen nicht mehr: ausblenden,
  // dafür in jedem Tab ein Link „Noch keine Adresse? Anleitung anzeigen“.
  let haveAddr = false, guideForced = /^#(adresse|address)$/.test(location.hash);
  function guide() {
    const hide = haveAddr && !guideForced;
    document.querySelectorAll('.needaddr').forEach(e => { e.hidden = hide; });
    document.querySelectorAll('.guidelink').forEach(e => { e.hidden = !hide; });
  }
  document.querySelectorAll('[data-showguide]').forEach(a => a.addEventListener('click', () => { guideForced = true; guide(); }));

  function setMsg(text, cls) { msg.textContent = text; msg.className = 'small' + (cls ? ' ' + cls : ''); }
  function apply(addr, worker) {
    haveAddr = !!addr; guide();
    cmds.forEach(el => { el.textContent = build(el.dataset.cmd, addr, worker, el); });
    if (addr) { stat.href = T.pool + '?addr=' + addr; stat.hidden = false; }
    else { stat.href = T.pool; stat.hidden = true; }
  }
  function save(addr, worker) {
    if (!store) return;
    if (rem.checked && addr) { store.setItem(KEY_A, addr); worker ? store.setItem(KEY_W, worker) : store.removeItem(KEY_W); }
    forget.hidden = !store.getItem(KEY_A);
  }

  let seq = 0;
  async function update() {
    const my = ++seq;
    let raw = inp.value.trim();
    let worker = wrk.value.trim();
    const dot = raw.indexOf('.');
    if (dot > 0) { if (!worker) worker = raw.slice(dot + 1); raw = raw.slice(0, dot); }
    if (worker && !WORKER.test(worker)) { setMsg(T.worker, 'err'); worker = ''; }
    if (!raw) { setMsg(T.hello); apply('', ''); return; }
    if (/^(nu1|u1)/.test(raw)) { setMsg(T.shielded, 'err'); apply('', ''); return; }
    if (!/^N[13][1-9A-HJ-NP-Za-km-z]{33}$/.test(raw)) { setMsg(T.length, 'err'); apply('', ''); return; }
    const ok = await checksumOk(raw);
    if (my !== seq) return;
    if (ok === false) { setMsg(T.checksum, 'err'); apply('', ''); return; }
    if (wrk.value.trim() && !WORKER.test(wrk.value.trim())) { setMsg(T.worker, 'err'); }
    else setMsg(rem.checked ? T.saved : T.ok, 'okc');
    apply(raw, worker);
    save(raw, worker);
  }
  inp.addEventListener('input', update);
  wrk.addEventListener('input', update);
  rem.addEventListener('change', () => {
    if (!store) return;
    if (!rem.checked) { store.removeItem(KEY_A); store.removeItem(KEY_W); forget.hidden = true; }
    update();
  });
  forget.addEventListener('click', () => {
    if (store) { store.removeItem(KEY_A); store.removeItem(KEY_W); }
    rem.checked = false; forget.hidden = true;
    inp.value = ''; wrk.value = '';
    update();
  });

  // Vorbelegen: ?addr= im Link, sonst gemerkte Adresse.
  const q = new URLSearchParams(location.search).get('addr');
  const savedA = store ? store.getItem(KEY_A) : null;
  if (q) inp.value = q;
  else if (savedA) { inp.value = savedA; wrk.value = store.getItem(KEY_W) || ''; rem.checked = true; }
  if (store) forget.hidden = !savedA;
  if (inp.value) update();

  // --- Aktuelle Version für den manuellen Weg ---
  fetch('/miner.json', { cache: 'no-cache' }).then(r => r.ok ? r.json() : null).then(d => {
    if (!d || !/^mainnet-v\d+\.\d+\.\d+$/.test(d.release || '')) return;
    document.querySelectorAll('.dl-rel').forEach(e => { e.textContent = d.release; });
    document.querySelectorAll('a.dl-base').forEach(e => { e.href = 'https://downloads.zecnero.org/' + d.release + '/'; });
  }).catch(() => {});

  // --- Thread-Rechner: 1 Thread je 2 MB L3, höchstens Kerne − 1, mindestens 1 ---
  const l3 = $('c-l3'), cpu = $('c-cpu'), out = $('c-out'), why = $('c-why');
  function calc() {
    const mb = Math.floor(Number(l3.value)), n = Math.floor(Number(cpu.value));
    if (!(mb >= 1) || !(n >= 1)) { out.textContent = '–'; why.textContent = T.numbers; return; }
    const byCache = Math.max(1, Math.floor(mb / 2)), byCpu = Math.max(1, n - 1);
    const t = Math.min(byCache, byCpu);
    out.textContent = T.threads(t);
    why.textContent = T.why(mb, byCache, n, byCpu, t);
  }
  l3.addEventListener('input', calc);
  cpu.addEventListener('input', calc);
  calc();
})();
