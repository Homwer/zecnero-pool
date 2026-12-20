#!/bin/sh
# zecnero.de – Mitminen im Pool zecnero.de (Linux und macOS)
# zecnero.de – mine on the pool zecnero.de (Linux and macOS)
#
# Unabhängiger Pool, nicht vom Zecnero-Projekt (https://zecnero.org) betrieben.
# Independent pool, not run by the Zecnero project.
#
# Aufruf / usage:
#   curl -fsSL https://zecnero.de/start.sh | sh -s -- N1DEINEADRESSE
# oder erst ansehen, dann starten / or read it first:
#   curl -fsSLO https://zecnero.de/start.sh && less start.sh && sh start.sh N1DEINEADRESSE
#
# Optionen / options:
#   N1…ADRESSE[.worker]   deine transparente Zecnero-Adresse (sonst wird gefragt)
#   -t, --threads N       Anzahl Mining-Threads (sonst aus dem L3-Cache berechnet)
#   -w, --worker NAME     Worker-Name (sonst der Rechnername)
#   --dir PFAD            Ordner für Miner und Konfig (Standard: ~/zecnero-miner)
#   --lang de|en          Sprache der Meldungen (sonst nach LANG/LC_ALL/LC_MESSAGES)
#   --yes                 Huge Pages ohne Rückfrage per sudo einschalten (bis zum Neustart)
#   --no-hugepages        nicht nach Huge Pages fragen
#   --no-tls              ohne TLS verbinden (Port 3333 statt 3334)
#   --dry-run             alles vorbereiten, Konfig nur prüfen, nicht minen
#   -h, --help            Hilfe
# Umgebungsvariablen statt Optionen: ZMR_ADDRESS, ZMR_THREADS, ZMR_WORKER, ZMR_DIR, ZMR_LANG.
#
# Was das Skript tut:
#   1. liest https://zecnero.de/miner.json: die aktuelle offizielle Version von
#      xmrig-zecnero mit SHA256 (vom Server gegen die GPG-Signatur des Zecnero-
#      Release-Keys geprüft),
#   2. gleicht den Hash mit der offiziellen SHA256SUMS auf downloads.zecnero.org ab
#      (und prüft deren Signatur selbst, wenn gpg installiert ist),
#   3. lädt den Miner von downloads.zecnero.org und prüft den Hash der Datei,
#   4. schreibt ~/zecnero-miner/config.json und startet den Miner im Vordergrund
#      (beenden mit Strg+C).
# Es braucht kein root und richtet keinen Autostart ein. Einzige mögliche Systemänderung:
# Unter Linux fragt es, ob Huge Pages per sudo eingeschaltet werden sollen (nur mit
# deiner Zustimmung, sonst nur ein Hinweis). Entfernen: Ordner ~/zecnero-miner löschen.

set -eu

POOL_TLS="zecnero.de:3334"   # Stratum über TLS (Standard)
POOL_PLAIN="zecnero.de:3333" # ohne TLS (--no-tls)
POOL="$POOL_TLS"; TLS=true
INFO_URL="https://zecnero.de/miner.json"
OFFICIAL="https://downloads.zecnero.org"
KEY_URL="https://zecnero.org/zecnero.asc"
KEY_FPR="FFFC8AC02BF7B4B450B43B1F653209A344E75767"
B58="123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
# ZMR_TEST_*: nur für Tests mit Attrappen (eigene /sys- und /proc-Dateien, sysctl-Ersatz)
SYSDIR="${ZMR_TEST_SYS:-/sys/devices/system}"
MEMINFO="${ZMR_TEST_MEMINFO:-/proc/meminfo}"

# Sprache: Deutsch, wenn die Systemsprache mit "de" beginnt, sonst Englisch.
L=en
lang_from_env() {
  v="${LC_ALL:-}"; [ -n "$v" ] || v="${LC_MESSAGES:-}"; [ -n "$v" ] || v="${LANG:-}"
  case "$v" in de* | DE*) L=de ;; *) L=en ;; esac
}
set_lang() { case "$1" in de | DE | de_* | de-*) L=de ;; en | EN | en_* | en-*) L=en ;; *) L=en ;; esac; }

t() { if [ "$L" = de ]; then printf '%s' "$1"; else printf '%s' "$2"; fi; }
say() { printf '%s\n' "$*"; }
die() { printf '\n%s %s\n' "$(t 'FEHLER:' 'ERROR:')" "$*" >&2; exit 1; }
site() { if [ "$L" = de ]; then printf 'https://zecnero.de/%s' "$1"; else printf 'https://zecnero.de/en/%s' "$1"; fi; }

usage() {
  if [ "$L" = de ]; then
    cat <<'EOF'
Mitminen im Pool zecnero.de (unabhängiger Pool)

  curl -fsSL https://zecnero.de/start.sh | sh -s -- N1DEINEADRESSE [Optionen]

  N1…ADRESSE[.worker]   deine transparente Zecnero-Adresse (sonst wird gefragt)
  -t, --threads N       Anzahl Mining-Threads (sonst aus dem L3-Cache berechnet)
  -w, --worker NAME     Worker-Name (sonst der Rechnername)
  --dir PFAD            Ordner für Miner und Konfig (Standard: ~/zecnero-miner)
  --lang de|en          Sprache der Meldungen
  --yes                 Huge Pages ohne Rückfrage per sudo einschalten (bis zum Neustart)
  --no-hugepages        nicht nach Huge Pages fragen
  --no-tls              ohne TLS verbinden (Port 3333 statt 3334)
  --dry-run             alles vorbereiten, Konfig nur prüfen, nicht minen

Kein root nötig, kein Autostart. Huge Pages nur nach Rückfrage. Anleitung: https://zecnero.de/#start
EOF
  else
    cat <<'EOF'
Mine on the pool zecnero.de (independent pool)

  curl -fsSL https://zecnero.de/start.sh | sh -s -- N1YOURADDRESS [options]

  N1…ADDRESS[.worker]   your transparent Zecnero address (asked for if missing)
  -t, --threads N       number of mining threads (default: worked out from the L3 cache)
  -w, --worker NAME     worker name (default: this computer's name)
  --dir PATH            folder for the miner and its config (default: ~/zecnero-miner)
  --lang de|en          language of the messages
  --yes                 turn on huge pages with sudo without asking (until the next reboot)
  --no-hugepages        don't ask about huge pages
  --no-tls              connect without TLS (port 3333 instead of 3334)
  --dry-run             set everything up and check the config, but don't mine

No root needed, no autostart. Huge pages only if you say yes. Guide: https://zecnero.de/en/#start
EOF
  fi
}

have() { command -v "$1" >/dev/null 2>&1; }

fetch() { # URL ZIEL
  if have curl; then
    curl -fsSL --proto '=https' --tlsv1.2 --retry 2 --connect-timeout 15 -o "$2" "$1"
  elif have wget; then
    wget -q --https-only -O "$2" "$1"
  else
    die "$(t 'Weder curl noch wget gefunden.' 'Neither curl nor wget is installed.')"
  fi
}

sha256() {
  if have sha256sum; then set -- $(sha256sum "$1")
  elif have shasum; then set -- $(shasum -a 256 "$1")
  elif have openssl; then set -- $(openssl dgst -sha256 -r "$1")
  else die "$(t 'Kein Programm für SHA256 gefunden (sha256sum, shasum oder openssl).' 'No SHA256 tool found (sha256sum, shasum or openssl).')"
  fi
  printf '%s' "$1"
}

tty_ok() { [ -t 0 ] || { [ -r /dev/tty ] && (: </dev/tty) 2>/dev/null; }; }

ask() { # FRAGE -> Antwort auf stdout
  printf '%s' "$1" >/dev/tty
  IFS= read -r a </dev/tty || a=""
  printf '%s' "$a"
}

addr_ok() {
  case "$1" in N1* | N3*) ;; *) return 1 ;; esac
  [ "${#1}" -eq 35 ] || return 1
  case "$1" in *[!$B58]*) return 1 ;; esac
  return 0
}

addr_hint() {
  case "$1" in
    nu1* | u1*) say "  $(t 'Das ist eine abgeschirmte Adresse. Der Pool kann nur an transparente Adressen (N1…) auszahlen.' \
                           "That's a shielded address. The pool can only pay transparent addresses (N1…).")" ;;
    t1* | t3* | tm*) say "  $(t 'Das ist keine Zecnero-Mainnet-Adresse.' "That's not a Zecnero mainnet address.")" ;;
    *) say "  $(t 'Erwartet: N1… mit 35 Zeichen (Base58, ohne 0, O, I, l).' 'Expected: N1… with 35 characters (Base58, no 0, O, I or l).')" ;;
  esac
  if [ "$(uname -s)" = Darwin ]; then
    say "  $(t 'Auf dem Mac gibt es kein offizielles zecnero-keygen. So erzeugst du die Adresse unter Windows oder Linux:' \
               "There's no official zecnero-keygen for macOS. Here's how to make the address on Windows or Linux:") $(site "$(t '#adresse' '#address')")"
  else
    say "  $(t 'Eine N1-Adresse bekommst du mit zecnero-keygen:' 'Get an N1 address with zecnero-keygen:') $(site "$(t '#adresse' '#address')")"
  fi
}

# --- Threads: RandomX braucht 2 MB L3-Cache je Thread ---------------------------

ncpu() {
  if [ "$OS" = Darwin ]; then sysctl -n hw.logicalcpu 2>/dev/null || echo 1
  elif [ -n "${ZMR_TEST_SYS:-}" ]; then set -- "$SYSDIR"/cpu/cpu[0-9]*; echo $#
  else getconf _NPROCESSORS_ONLN 2>/dev/null || nproc 2>/dev/null || echo 1
  fi
}

# Setzt CACHE_MB (0 = unbekannt), CACHE_SLOTS (Threads, für die der L3 reicht) und CACHE_TXT.
# Jede L3-Instanz zählt für sich (bei mehreren Sockeln mindestens eine je Sockel) und wird
# für sich abgerundet: 4 × 25 MB ergeben 4 × 12 = 48 Threads, nicht 100 / 2 = 50.
cache_linux() {
  CACHE_MB=0; CACHE_SLOTS=0; CACHE_TXT=""
  seen=" "; kb=0; n=0
  for d in "$SYSDIR"/cpu/cpu[0-9]*/cache/index[0-9]*; do
    [ -r "$d/level" ] && [ "$(cat "$d/level")" = 3 ] || continue
    # Kennung der Instanz: id, sonst die CPUs, die sie teilen, sonst der Sockel der CPU.
    key=$(cat "$d/id" 2>/dev/null || cat "$d/shared_cpu_list" 2>/dev/null ||
          cat "${d%/cache/*}/topology/physical_package_id" 2>/dev/null | sed 's/^/pkg/' | grep . || echo "$d")
    case "$seen" in *" $key "*) continue ;; esac
    seen="$seen$key "
    sz=$(cat "$d/size" 2>/dev/null || echo 0)
    case "$sz" in
      *K) sz=${sz%K} ;;
      *M) sz=$((${sz%M} * 1024)) ;;
      *) sz=$((sz / 1024)) ;;
    esac
    kb=$((kb + sz)); n=$((n + 1)); CACHE_SLOTS=$((CACHE_SLOTS + sz / 2048))
  done
  if [ "$kb" -eq 0 ]; then
    # getconf nennt die Größe einer Instanz, also mit der Zahl der Sockel malnehmen.
    b=$(getconf LEVEL3_CACHE_SIZE 2>/dev/null || echo 0)
    case "$b" in '' | *[!0-9]*) b=0 ;; esac
    n=$(cat "$SYSDIR"/cpu/cpu[0-9]*/topology/physical_package_id 2>/dev/null | sort -u | wc -l | tr -d ' ')
    case "$n" in '' | *[!0-9]* | 0) n=1 ;; esac
    kb=$((b / 1024 * n)); CACHE_SLOTS=$((b / 1024 / 2048 * n))
  fi
  CACHE_MB=$((kb / 1024))
  [ "$n" -gt 1 ] && CACHE_TXT="L3 ${CACHE_MB} MB (${n} $(t 'Teile' 'slices'))" || CACHE_TXT="L3 ${CACHE_MB} MB"
}

cache_macos() {
  CACHE_MB=0; CACHE_SLOTS=0; CACHE_TXT=""
  b=$(sysctl -n hw.l3cachesize 2>/dev/null || echo 0)
  case "$b" in '' | *[!0-9]*) b=0 ;; esac
  if [ "$b" -gt 0 ]; then
    CACHE_MB=$((b / 1048576)); CACHE_SLOTS=$((CACHE_MB / 2)); CACHE_TXT="L3 $CACHE_MB MB"
    return
  fi
  # Apple Silicon hat keinen klassischen L3. Maßgeblich ist der L2 der Leistungskerne.
  p=$(sysctl -n hw.perflevel0.physicalcpu 2>/dev/null || echo 0)
  l2=$(sysctl -n hw.perflevel0.l2cachesize 2>/dev/null || echo 0)
  per=$(sysctl -n hw.perflevel0.cpusperl2 2>/dev/null || echo 0)
  for v in p l2 per; do eval "case \$$v in '' | *[!0-9]*) $v=0 ;; esac"; done
  [ "$p" -gt 0 ] && [ "$l2" -gt 0 ] || return 0
  cl=1; [ "$per" -gt 0 ] && cl=$(((p + per - 1) / per))
  CACHE_MB=$((l2 / 1048576 * cl))
  [ "$((CACHE_MB / 2))" -gt "$p" ] && CACHE_MB=$((p * 2))
  CACHE_SLOTS=$((CACHE_MB / 2))
  CACHE_TXT="$(t "Apple Silicon: kein L3, L2 der $p Leistungskerne $((l2 / 1048576 * cl)) MB" \
                 "Apple Silicon: no L3, L2 of the $p performance cores $((l2 / 1048576 * cl)) MB")"
}

pick_threads() {
  cpus=$(ncpu); case "$cpus" in '' | *[!0-9]*) cpus=1 ;; esac
  if [ "$OS" = Darwin ]; then cache_macos; else cache_linux; fi
  by_cpu=$((cpus - 1)); [ "$by_cpu" -lt 1 ] && by_cpu=1
  if [ "$CACHE_MB" -ge 2 ]; then
    by_cache=$CACHE_SLOTS
    rec=$by_cpu; [ "$by_cache" -lt "$rec" ] && rec=$by_cache
    per="$(t '2 MB je Thread' '2 MB each')"
    [ "$by_cache" -ne "$((CACHE_MB / 2))" ] && per="$(t '2 MB je Thread, je Teil abgerundet' '2 MB each, rounded down per slice')"
    calc="$CACHE_TXT → $(t "max. $by_cache Threads (${per}), $cpus logische Kerne → max. $by_cpu (einer bleibt frei) → $rec" \
                          "max. $by_cache threads (${per}), $cpus logical cores → max. $by_cpu (one stays free) → $rec")"
  else
    rec=$((cpus / 2)); [ "$rec" -lt 1 ] && rec=1
    calc="$(t "Cache-Größe nicht ermittelbar, $cpus logische Kerne → die Hälfte: $rec" \
              "Couldn't read the cache size, $cpus logical cores → half of them: $rec")"
  fi
  if [ -n "$THREADS" ]; then
    case "$THREADS" in '' | *[!0-9]* | 0*) die "$(t '--threads braucht eine ganze Zahl ab 1.' '--threads needs a whole number from 1.')" ;; esac
    say "Threads:  $THREADS ($(t 'selbst gewählt; Empfehlung' 'your choice; suggested'): $calc)"
    THREADS_WHY="$(t "selbst gewählt, Empfehlung $rec" "your choice, suggested $rec")"
  else
    THREADS=$rec
    say "Threads:  $calc"
    if [ "$CACHE_MB" -ge 2 ]; then
      THREADS_WHY="$CACHE_TXT → max. $by_cache, $cpus $(t 'Kerne' 'cores') → max. $by_cpu"
    else
      THREADS_WHY="$(t "die Hälfte von $cpus Kernen" "half of $cpus cores")"
    fi
  fi
}

# --- NUMA (Server mit mehreren Sockeln) ------------------------------------------
# xmrig legt mit "numa": true auf jedem NUMA-Knoten einen eigenen RandomX-Datensatz an.
# Ein Thread nutzt den Datensatz seines Knotens nur, wenn er fest an eine CPU gebunden ist;
# ungebundene Threads nehmen alle den Datensatz von Knoten 0 (langsam über die Sockel hinweg).
# Setzt NODES/NN (Knoten mit Speicher), HP_FIRST (Knoten mit dem Cache), T_<k> (Threads je
# Knoten), HPN_<k> (Huge Pages je Knoten), HP_NEED (Summe), RX (Liste für config.json), PINNED.

expand_cpus() { # "0-3,8" -> " 0 1 2 3 8"
  ex=""; ex_ifs=$IFS; IFS=,
  for ex_p in $1; do
    case "$ex_p" in
      *-*) ex_a=${ex_p%-*}; ex_z=${ex_p#*-}
           while [ "$ex_a" -le "$ex_z" ]; do ex="$ex $ex_a"; ex_a=$((ex_a + 1)); done ;;
      *[0-9]*) ex="$ex $ex_p" ;;
    esac
  done
  IFS=$ex_ifs; printf '%s' "$ex"
}

numa_plan() {
  NODES=""; NN=0; RX=""; PINNED=0; SPLIT=""
  for d in "$SYSDIR"/node/node[0-9]*; do
    [ -d "$d/hugepages/hugepages-2048kB" ] || continue
    NODES="$NODES ${d##*/node}"; NN=$((NN + 1))
  done
  [ "$NN" -gt 0 ] || { NODES=" 0"; NN=1; }
  HP_FIRST=$(printf '%s\n' $NODES | sort -n | head -n 1)
  # CPUs je Knoten: erst eine je Kern, dann die zweiten Hyperthreads
  cn=""; m=0
  if [ "$NN" -gt 1 ]; then
    for nd in $NODES; do
      first=""; second=""
      for c in $(expand_cpus "$(cat "$SYSDIR/node/node$nd/cpulist" 2>/dev/null || true)"); do
        sib=$(cat "$SYSDIR/cpu/cpu$c/topology/thread_siblings_list" 2>/dev/null || echo "$c")
        if [ "${sib%%[,-]*}" = "$c" ]; then first="$first $c"; else second="$second $c"; fi
      done
      [ -n "$first$second" ] || continue
      eval "CPUS_$nd=\"\$first\$second\""
      cn="$cn $nd"; m=$((m + 1))
    done
  fi
  for nd in $NODES; do eval "T_$nd=0"; done
  if [ "$m" -le 1 ]; then
    eval "T_$HP_FIRST=$THREADS"
    i=0; while [ "$i" -lt "$THREADS" ]; do RX="$RX${RX:+, }-1"; i=$((i + 1)); done
  else
    # Threads gleichmäßig auf die Knoten, jeder fest an eine CPU seines Knotens
    PINNED=1; k=0
    for nd in $cn; do
      cnt=$((THREADS / m)); [ "$k" -lt "$((THREADS % m))" ] && cnt=$((cnt + 1))
      eval "T_$nd=$cnt; cpus=\$CPUS_$nd"
      SPLIT="$SPLIT${SPLIT:+/}$cnt"
      left=$cnt
      while [ "$left" -gt 0 ]; do
        for c in $cpus; do
          [ "$left" -gt 0 ] || break
          RX="$RX${RX:+, }$c"; left=$((left - 1))
        done
      done
      k=$((k + 1))
    done
  fi
  # Huge Pages je Knoten: Datensatz 1040 Seiten (2080 MB) + 1 je Thread, Cache 128 Seiten nur einmal
  HP_NEED=0
  for nd in $NODES; do
    eval "tn=\$T_$nd"
    need=$((1040 + tn)); [ "$nd" = "$HP_FIRST" ] && need=$((need + 128))
    eval "HPN_$nd=$need"; HP_NEED=$((HP_NEED + need))
  done
  if [ "$PINNED" -eq 1 ]; then
    say "NUMA:     $(t "$NN Knoten, je Knoten ein eigener Datensatz, Threads fest verteilt ($SPLIT)" \
                       "$NN nodes, one dataset per node, threads pinned ($SPLIT)")"
  fi
}

# --- Ausgabe: Farben nur im Terminal und ohne NO_COLOR ---------------------------

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-}" != dumb ]; then
  C_B=$(printf '\033[1m'); C_G=$(printf '\033[32m'); C_Y=$(printf '\033[33m'); C_A=$(printf '\033[1;33m'); C_0=$(printf '\033[0m')
else
  C_B=""; C_G=""; C_Y=""; C_A=""; C_0=""
fi
b() { printf '%s%s%s' "$C_B" "$*" "$C_0"; }
line() { printf '%s\n' "  ────────────────────────────────────────────────────────────────"; }
row() { printf '  %-12s %s\n' "$1" "$2"; }

summary() {
  say ""
  say "  $C_A$(t 'zecnero.de Pool – alles bereit' 'zecnero.de pool – ready to go')$C_0"
  line
  row "$(t 'Adresse' 'Address')" "$(b "$ADDR")"
  row "Worker" "$WORKER"
  row "Pool" "$POOL  ($(if [ "$TLS" = true ]; then t 'TLS' 'TLS'; else t 'ohne TLS' 'no TLS'; fi), $(t 'PPLNS, 0 % Gebühr (Aktion)' 'PPLNS, 0 % fee (promotion)'))"
  row "Threads" "$THREADS  ($THREADS_WHY)"
  [ "${PINNED:-0}" -eq 1 ] && row "NUMA" "$(t "$NN Knoten, Threads je Knoten $SPLIT, fest an CPUs gebunden" "$NN nodes, threads per node $SPLIT, pinned to CPUs")"
  row "Huge Pages" "$HP_STATE"
  row "Miner" "xmrig-zecnero $REL, SHA256 $(t 'geprüft' 'checked') ${C_G}✓$C_0"
  row "$(t 'Konfig' 'Config')" "$DIR/config.json"
  line
  say "  ${C_A}▶ $(t 'Deine Statistik' 'Your stats'):$C_0 $(b "$STAT")"
  line
  say "  $(t 'Beenden mit' 'Stop with') $(b "$(t 'Strg+C' 'Ctrl+C')")$(t '. Später wieder starten:' '. Start again later:') cd $DIR && ./xmrig-zecnero -c config.json"
  if [ "$OS" = Linux ] && [ "$(id -u)" -ne 0 ]; then
    say "  $(t 'Die Meldung „FAILED TO APPLY MSR MOD“ ohne root ist normal. Mit sudo gestartet stellt xmrig die CPU' \
               'The message "FAILED TO APPLY MSR MOD" is normal without root. Started with sudo, xmrig tunes the CPU')"
    say "  $(t 'für RandomX ein und schafft ein paar Prozent mehr:' 'for RandomX and gets a few percent more:') cd $DIR && sudo ./xmrig-zecnero -c config.json"
  fi
  say ""
}

# --- Huge Pages (Linux): je NUMA-Knoten Datensatz 1040 Seiten à 2 MB + 1 je Thread, Cache 128 einmal ---

HP_RES=4   # Reserve je Knoten, wenn das Skript Seiten anfordert
hp_read() {
  HP_TOTAL=$(awk '/^HugePages_Total:/ { print $2 }' "$MEMINFO" 2>/dev/null); HP_TOTAL=${HP_TOTAL:-0}
  HP_FREE=$(awk '/^HugePages_Free:/ { print $2 }' "$MEMINFO" 2>/dev/null); HP_FREE=${HP_FREE:-0}
  HP_SIZE=$(awk '/^Hugepagesize:/ { print $2 }' "$MEMINFO" 2>/dev/null); HP_SIZE=${HP_SIZE:-0}
}
# Prüft jeden Knoten einzeln. Setzt HP_FREE (Summe), HP_SHORT (Knoten mit Mangel, Text leer = alles gut)
# und HP_DEF (größter Fehlbetrag eines Knotens samt Reserve).
hp_check() {
  hp_read
  HP_SHORT=""; HP_DEF=0; sum=0
  for nd in $NODES; do
    if [ "$NN" -gt 1 ]; then
      f=$(cat "$SYSDIR/node/node$nd/hugepages/hugepages-2048kB/free_hugepages" 2>/dev/null || echo 0)
      case "$f" in '' | *[!0-9]*) f=0 ;; esac
    else
      f=$HP_FREE
    fi
    eval "need=\$HPN_$nd"
    sum=$((sum + f))
    if [ "$f" -lt "$need" ]; then
      HP_SHORT="$HP_SHORT${HP_SHORT:+, }$(t Knoten node) $nd: $f/$need"
      d=$((need + HP_RES - f)); [ "$d" -gt "$HP_DEF" ] && HP_DEF=$d
    fi
  done
  HP_FREE=$sum
}
hp_sysctl() { # Wert -> vm.nr_hugepages setzen (mit sudo, außer als root)
  if [ -n "${ZMR_TEST_SYSCTL:-}" ]; then "$ZMR_TEST_SYSCTL" "$1"; return; fi
  if [ "$(id -u)" -eq 0 ]; then sysctl -w "vm.nr_hugepages=$1" >/dev/null
  else sudo sysctl -w "vm.nr_hugepages=$1" >/dev/null </dev/tty; fi
}
hp_persist() { # Wert -> /etc/sysctl.d/80-zecnero-hugepages.conf
  if [ -n "${ZMR_TEST_PERSIST:-}" ]; then "$ZMR_TEST_PERSIST" "$1"; return; fi
  if [ "$(id -u)" -eq 0 ]; then printf 'vm.nr_hugepages = %s\n' "$1" >/etc/sysctl.d/80-zecnero-hugepages.conf
  else printf 'vm.nr_hugepages = %s\n' "$1" | sudo tee /etc/sysctl.d/80-zecnero-hugepages.conf >/dev/null; fi
}
yes_no() { # FRAGE STANDARD(j/n) -> 0 = ja
  a=$(ask "$1")
  case "$a" in '') [ "$2" = j ] ;; [JjYy]*) return 0 ;; *) return 1 ;; esac
}

hugepages() {
  hp_check
  if [ "$HP_SIZE" -ne 2048 ]; then
    HP_STATE="$(t 'unbekannt (keine 2-MB-Seiten)' 'unknown (no 2 MB pages)')"; return 0
  fi
  on="$C_G$(t 'aktiv' 'on')$C_0 ($HP_FREE $(t 'frei, gebraucht' 'free, needed') $HP_NEED"
  [ "$NN" -gt 1 ] && on="$on, $NN $(t 'Knoten' 'nodes')"
  if [ -z "$HP_SHORT" ]; then
    HP_STATE="$on)"; return 0
  fi
  # Der Kernel verteilt vm.nr_hugepages gleichmäßig auf die Knoten. Darum je Knoten so viel
  # anfordern, wie dem knappsten fehlt; dann reicht es auf jedem.
  target=$((HP_TOTAL + NN * HP_DEF))
  off="$C_Y$(t 'aus' 'off')$C_0 – $(t 'kostet etwa 20 % Leistung' 'costs about 20 % speed')"
  cmd="sudo sysctl -w vm.nr_hugepages=$target"
  say ""
  say "$(b "Huge Pages"): $(t "$HP_FREE von $HP_NEED nötigen 2-MB-Seiten frei." "$HP_FREE of the $HP_NEED 2 MB pages needed are free.")"
  if [ "$NN" -gt 1 ]; then
    say "$(t "$NN NUMA-Knoten, jeder braucht seinen eigenen Datensatz. Zu wenig frei auf $HP_SHORT." \
             "$NN NUMA nodes, each needs its own dataset. Not enough free on $HP_SHORT.")"
  fi
  if [ "$NOHP" -eq 1 ]; then HP_STATE="$off"; return 0; fi
  if [ "$YES" -ne 1 ]; then
    if ! tty_ok; then
      say "$(t 'Ohne Huge Pages ist der Miner etwa 20 % langsamer. Einschalten (bis zum Neustart):' 'Without huge pages the miner is about 20 % slower. To turn them on (until the next reboot):') $cmd"
      HP_STATE="$off"; return 0
    fi
    if ! yes_no "$(t "Jetzt mit sudo einschalten ($cmd, gilt bis zum Neustart)? Überspringen kostet etwa 20 % Leistung. [J/n] " \
                     "Turn them on now with sudo ($cmd, lasts until the next reboot)? Skipping costs about 20 % speed. [Y/n] ")" j; then
      say "$(t 'Übersprungen. Später:' 'Skipped. Later:') $cmd"
      HP_STATE="$off"; return 0
    fi
  fi
  if ! hp_sysctl "$target"; then
    say "$(t 'Hat nicht geklappt. Von Hand:' "That didn't work. By hand:") $cmd"
    HP_STATE="$off"; return 0
  fi
  hp_check
  on="$C_G$(t 'aktiv' 'on')$C_0 ($HP_FREE $(t 'frei, gebraucht' 'free, needed') $HP_NEED"
  [ "$NN" -gt 1 ] && on="$on, $NN $(t 'Knoten' 'nodes')"
  if [ -z "$HP_SHORT" ]; then
    say "${C_G}✓${C_0} $(t "Huge Pages aktiv: $HP_FREE frei." "Huge pages on: $HP_FREE free.")"
    HP_STATE="$on)"
    if [ "$YES" -ne 1 ] && tty_ok && yes_no "$(t 'Auch nach Neustarts behalten (Datei /etc/sysctl.d/80-zecnero-hugepages.conf)? [j/N] ' \
                                                'Keep them after reboots too (file /etc/sysctl.d/80-zecnero-hugepages.conf)? [y/N] ')" n; then
      if hp_persist "$target"; then
        say "${C_G}✓${C_0} $(t 'Gespeichert. Rückgängig:' 'Saved. To undo:') sudo rm /etc/sysctl.d/80-zecnero-hugepages.conf && sudo sysctl -w vm.nr_hugepages=0"
      else
        say "$(t 'Konnte die Datei nicht anlegen.' "Couldn't create the file.")"
      fi
    fi
  else
    say "$(t "Nicht genug Seiten frei ($HP_SHORT; Speicher zu knapp oder zu zerstückelt). Ein Neustart hilft oft." \
             "Not enough pages free ($HP_SHORT; memory too short or too fragmented). A reboot often helps.")"
    HP_STATE="$C_Y$(t 'teilweise' 'partly')$C_0 ($HP_SHORT)"
  fi
  return 0
}

# --- Hauptteil ------------------------------------------------------------------

main() {
  lang_from_env
  [ -n "${ZMR_LANG:-}" ] && set_lang "$ZMR_LANG"
  # --lang zuerst, damit auch Fehler beim Lesen der Optionen in der richtigen Sprache kommen.
  prev=""
  for a in "$@"; do
    case "$a" in --lang=*) set_lang "${a#*=}" ;; esac
    [ "$prev" = --lang ] && set_lang "$a"
    prev=$a
  done

  ADDR="${ZMR_ADDRESS:-}"; THREADS="${ZMR_THREADS:-}"; WORKER="${ZMR_WORKER:-}"
  DIR="${ZMR_DIR:-${HOME:?HOME}/zecnero-miner}"; DRY=0; YES=0; NOHP=0
  while [ $# -gt 0 ]; do
    case "$1" in
      -t | --threads) [ $# -ge 2 ] || die "$1 $(t 'braucht eine Zahl.' 'needs a number.')"; THREADS=$2; shift 2 ;;
      --threads=*) THREADS=${1#*=}; shift ;;
      -w | --worker) [ $# -ge 2 ] || die "$1 $(t 'braucht einen Namen.' 'needs a name.')"; WORKER=$2; shift 2 ;;
      --worker=*) WORKER=${1#*=}; shift ;;
      --dir) [ $# -ge 2 ] || die "--dir $(t 'braucht einen Pfad.' 'needs a path.')"; DIR=$2; shift 2 ;;
      --dir=*) DIR=${1#*=}; shift ;;
      --lang) [ $# -ge 2 ] || die "--lang de|en"; shift 2 ;;
      --lang=*) shift ;;
      --dry-run) DRY=1; shift ;;
      -y | --yes) YES=1; shift ;;
      --no-hugepages) NOHP=1; shift ;;
      --no-tls) POOL="$POOL_PLAIN"; TLS=false; shift ;;
      -h | --help) usage; exit 0 ;;
      -*) die "$(t 'Unbekannte Option:' 'Unknown option:') $1 (--help)" ;;
      *) [ -z "$ADDR" ] || die "$(t 'Mehr als eine Adresse angegeben.' 'More than one address given.')"; ADDR=$1; shift ;;
    esac
  done

  say "$(t 'zecnero.de – Mitminen im Pool' 'zecnero.de – mining on the pool') $POOL ($(t 'unabhängiger Pool, PPLNS, 0 % Gebühr' 'independent pool, PPLNS, 0 % fee'))"
  say ""

  OS=$(uname -s); ARCH=$(uname -m)
  case "$OS" in
    Linux)
      case "$ARCH" in
        x86_64 | amd64) PLAT=linux-x86_64 ;;
        *) die "$(t "Für Linux auf $ARCH gibt es keinen offiziellen Miner (nur x86_64)." "There's no official miner for Linux on $ARCH (x86_64 only).")" ;;
      esac ;;
    Darwin) PLAT=macos ;;
    *) die "$(t "$OS wird nicht unterstützt. Unter Windows: PowerShell-Befehl auf" "$OS isn't supported. On Windows use the PowerShell command on") $(site '#start')" ;;
  esac
  [ "$(id -u)" -eq 0 ] && say "$(t 'Hinweis: Du startest als root. Das ist nicht nötig, ein normaler Benutzer reicht.' "Note: you're running this as root. No need, a normal user is enough.")"

  # Adresse, optional mit .worker
  case "$ADDR" in *.*) [ -n "$WORKER" ] || WORKER=${ADDR#*.}; ADDR=${ADDR%%.*} ;; esac
  while ! addr_ok "$ADDR"; do
    [ -n "$ADDR" ] && { say "$(t 'Ungültige Adresse:' 'Invalid address:') $ADDR"; addr_hint "$ADDR"; }
    tty_ok || die "$(t 'Keine gültige Adresse. Aufruf:' 'No valid address. Usage:') curl -fsSL https://zecnero.de/start.sh | sh -s -- $(t N1DEINEADRESSE N1YOURADDRESS)"
    ADDR=$(ask "$(t 'Deine transparente Zecnero-Adresse (N1…): ' 'Your transparent Zecnero address (N1…): ')")
    ADDR=$(printf '%s' "$ADDR" | tr -d ' \t\r')
    case "$ADDR" in *.*) [ -n "$WORKER" ] || WORKER=${ADDR#*.}; ADDR=${ADDR%%.*} ;; esac
    [ -n "$ADDR" ] || die "$(t 'Abgebrochen.' 'Cancelled.')"
  done

  # Worker-Name: A–Z a–z 0–9 _ -, höchstens 32 Zeichen
  [ -n "$WORKER" ] || { WORKER=$(hostname 2>/dev/null || uname -n); WORKER=${WORKER%%.*}; }
  WORKER=$(printf '%s' "$WORKER" | tr -c 'A-Za-z0-9_-' '_' | cut -c1-32)
  [ -n "$WORKER" ] || WORKER=rig

  say "$(t 'Adresse: ' 'Address: ') $ADDR"
  say "Worker:   $WORKER"
  pick_threads
  numa_plan

  TMP=$(mktemp -d 2>/dev/null || mktemp -d -t zecnero)
  trap 'rm -rf "$TMP"' EXIT
  trap 'exit 130' INT TERM

  # 1. Version und Hash von zecnero.de
  fetch "$INFO_URL" "$TMP/miner.json" || die "$INFO_URL $(t 'nicht erreichbar. Manueller Weg:' "can't be reached. Manual setup:") $(site '#start')"
  REL=$(sed -n 's/^ *"release": *"\(mainnet-v[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)".*/\1/p' "$TMP/miner.json" | head -n 1)
  line=$(grep "\"$PLAT\":" "$TMP/miner.json" | head -n 1 || true)
  NAME=$(printf '%s\n' "$line" | sed -n 's/.*"name": *"\(xmrig-zecnero-[A-Za-z0-9._-]*\)".*/\1/p')
  HASH=$(printf '%s\n' "$line" | sed -n 's/.*"sha256": *"\([0-9a-f]\{64\}\)".*/\1/p')
  [ -n "$REL" ] && [ -n "$NAME" ] && [ -n "$HASH" ] || die "$(t 'miner.json unvollständig oder unbekanntes Format.' 'miner.json is incomplete or in an unknown format.')"
  BASE="$OFFICIAL/$REL"
  say "Miner:    xmrig-zecnero $(t 'aus' 'from') $REL ($NAME)"

  latest=""
  fetch "$OFFICIAL/mainnet/LATEST" "$TMP/LATEST" 2>/dev/null && latest=$(tr -d ' \r\n' <"$TMP/LATEST")
  if [ -n "$latest" ] && [ "$latest" != "$REL" ]; then
    say "$(t "Hinweis: Offiziell gibt es schon $latest. zecnero.de hat bisher $REL geprüft," \
             "Note: $latest is already out. zecnero.de has checked $REL so far,")"
    say "$(t "         das Skript nimmt $REL. Spätestens in einer Stunde ist die neue Version dran." \
             "      so this run uses $REL. The new version follows within an hour.")"
  fi

  # 2. Zweite Quelle: offizielle SHA256SUMS
  fetch "$BASE/SHA256SUMS" "$TMP/SHA256SUMS" || die "$BASE/SHA256SUMS $(t 'nicht erreichbar.' "can't be reached.")"
  OFFHASH=$(awk -v n="$NAME" '$2 == n || $2 == "*" n { print $1; exit }' "$TMP/SHA256SUMS")
  [ "$OFFHASH" = "$HASH" ] || die "$(t 'Hash aus zecnero.de/miner.json und offizieller SHA256SUMS stimmen nicht überein. Abbruch.' \
                                       "The hash in zecnero.de/miner.json doesn't match the official SHA256SUMS. Stopping.")"
  if have gpg; then
    fetch "$BASE/SHA256SUMS.asc" "$TMP/SHA256SUMS.asc" && fetch "$KEY_URL" "$TMP/key.asc" ||
      die "$(t 'Signatur oder Schlüssel nicht abrufbar.' "Couldn't download the signature or the key.")"
    mkdir -m 700 "$TMP/gnupg"
    gpg --homedir "$TMP/gnupg" --batch --quiet --import "$TMP/key.asc" 2>/dev/null || die "$(t 'Release-Key nicht lesbar.' "Couldn't read the release key.")"
    st=$(gpg --homedir "$TMP/gnupg" --batch --status-fd 1 --verify "$TMP/SHA256SUMS.asc" "$TMP/SHA256SUMS" 2>/dev/null || true)
    printf '%s\n' "$st" | grep -q "^\[GNUPG:\] VALIDSIG .* $KEY_FPR\$" ||
      die "$(t 'GPG: SHA256SUMS ist nicht vom Zecnero-Release-Key signiert. Abbruch.' "GPG: SHA256SUMS isn't signed by the Zecnero release key. Stopping.")"
    say "$(t 'Prüfung:  Hash in zecnero.de/miner.json = offizielle SHA256SUMS, Signatur gut' \
             'Check:    hash in zecnero.de/miner.json = official SHA256SUMS, good signature') ($KEY_FPR)"
  else
    say "$(t 'Prüfung:  Hash in zecnero.de/miner.json = offizielle SHA256SUMS (ohne gpg keine eigene Signaturprüfung)' \
             'Check:    hash in zecnero.de/miner.json = official SHA256SUMS (no gpg, so no signature check here)')"
  fi

  # 3. Herunterladen und prüfen
  say "$(t 'Lade    ' 'Download') $BASE/$NAME …"
  fetch "$BASE/$NAME" "$TMP/$NAME" || die "$(t 'Download fehlgeschlagen.' 'Download failed.')"
  got=$(sha256 "$TMP/$NAME")
  [ "$got" = "$HASH" ] || die "$(t "SHA256 der Datei stimmt nicht (erwartet $HASH, bekommen $got). Abbruch." \
                                   "The file's SHA256 is wrong (expected $HASH, got $got). Stopping.")"
  say "SHA256:   $got  ok"

  mkdir -p "$TMP/x"
  tar -xf "$TMP/$NAME" -C "$TMP/x" 2>/dev/null ||
    die "$(t 'Entpacken fehlgeschlagen. Unter Linux fehlt eventuell xz (Paket xz-utils bzw. xz).' \
             "Couldn't unpack. On Linux, xz may be missing (package xz-utils or xz).")"
  [ -f "$TMP/x/xmrig-zecnero" ] || die "$(t 'Im Archiv fehlt xmrig-zecnero.' 'xmrig-zecnero is missing from the archive.')"
  mkdir -p "$DIR"
  chmod 755 "$TMP/x/xmrig-zecnero"
  mv -f "$TMP/x/xmrig-zecnero" "$DIR/xmrig-zecnero"
  # Per curl geladen hat die Datei keine Quarantäne-Markierung. Falls doch: nur von dieser Datei entfernen.
  [ "$OS" = Darwin ] && { xattr -d com.apple.quarantine "$DIR/xmrig-zecnero" 2>/dev/null || true; }
  printf '%s\n' "$REL" >"$DIR/VERSION"

  # 4. Konfiguration
  [ -f "$DIR/config.json" ] && cp -f "$DIR/config.json" "$DIR/config.json.alt"
  cat >"$DIR/config.json" <<EOF
{
    "autosave": false,
    "background": false,
    "colors": true,
    "donate-level": 0,
    "donate-over-proxy": 0,
    "print-time": 60,
    "health-print-time": 0,
    "retries": 5,
    "retry-pause": 5,
    "http": { "enabled": false },
    "randomx": { "init": -1, "mode": "auto", "1gb-pages": false, "numa": true },
    "cpu": {
        "enabled": true,
        "huge-pages": true,
        "hw-aes": null,
        "priority": null,
        "max-threads-hint": 100,
        "yield": true,
        "rx": [$RX]
    },
    "opencl": false,
    "cuda": false,
    "pools": [
        { "url": "$POOL", "algo": "rx/zecnero2", "user": "$ADDR.$WORKER", "pass": "x", "keepalive": true, "tls": $TLS }
    ]
}
EOF
  say "$(t 'Konfig:  ' 'Config:  ') $DIR/config.json"
  say ""

  if [ "$OS" = Linux ]; then hugepages; else HP_STATE="$(t 'gibt es auf macOS nicht' "not available on macOS")"; fi

  STAT="$(site "pool/?addr=$ADDR")"
  summary

  cd "$DIR"
  rm -rf "$TMP"; trap - EXIT
  # Strg+C beendet den Miner; danach zeigt das Skript noch einmal die Statistik-Adresse.
  trap 'STOPPED=1' INT TERM
  rc=0
  if [ "$DRY" -eq 1 ]; then
    say "$(t '--dry-run: Konfig wird nur geprüft, es wird nicht gemint.' '--dry-run: only checking the config, not mining.')"
    ./xmrig-zecnero -c config.json --dry-run || rc=$?
  elif tty_ok && [ ! -t 0 ]; then
    ./xmrig-zecnero -c config.json </dev/tty || rc=$?
  else
    ./xmrig-zecnero -c config.json || rc=$?
  fi
  say ""
  say "$(t 'Miner beendet.' 'Miner stopped.') $(t 'Deine Statistik:' 'Your stats:') $(b "$STAT")"
  say "$(t 'Wieder starten:' 'Start again:') cd $DIR && ./xmrig-zecnero -c config.json"
  return 0
}

[ -n "${ZMR_TEST_NOMAIN:-}" ] || main "$@"
