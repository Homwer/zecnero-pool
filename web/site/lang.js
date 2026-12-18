// zecnero.de: Sprachumschalter. Behält ?addr=… und #… beim Wechsel. Keine Umleitung, nichts gespeichert.
(function () {
  const keep = location.search + location.hash;
  if (keep) document.querySelectorAll('a[data-lang-link]').forEach(a => { a.href = a.getAttribute('href').split(/[?#]/)[0] + keep; });
  const hint = document.getElementById('en-hint');
  const first = ((navigator.languages && navigator.languages[0]) || navigator.language || '').toLowerCase();
  if (hint && first.startsWith('en')) hint.hidden = false;
})();
