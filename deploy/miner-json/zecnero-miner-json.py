#!/usr/bin/python3 -I
# miner.json für zecnero.de: welche offizielle xmrig-zecnero-Version die Startskripte
# (start.sh, start.ps1) laden, mit Dateiname und SHA256 je Plattform.
#
# Ablauf: mainnet/LATEST auf downloads.zecnero.org lesen, SHA256SUMS dieses Releases
# mit dem fest hinterlegten Release-Key (Fingerabdruck unten) per GPG prüfen, RELEASE
# muss denselben Namen tragen und in SHA256SUMS stehen. Erst dann wird miner.json
# geschrieben (atomar). Schlägt etwas fehl, bleibt die letzte gute miner.json stehen,
# der Fehler geht ins Journal und der Dienst endet mit Status 1.
# Läuft als Benutzer zecnero per zecnero-miner-json.timer und schreibt nur OUT.
import datetime, hashlib, json, os, re, shutil, subprocess, sys, tempfile, urllib.request

OUT = "/var/www/zecnero/miner.json"
BASE = "https://downloads.zecnero.org"
KEY_FILE = "/usr/local/lib/zecnero-status/zecnero-release-key.asc"
KEY_FPR = "FFFC8AC02BF7B4B450B43B1F653209A344E75767"
POOL = "zecnero.de:3333"
ALGO = "rx/zecnero2"
# Plattform -> Dateiname im Release. Reihenfolge = Reihenfolge in miner.json.
FILES = [
    ("linux-x86_64", "xmrig-zecnero-linux-x86_64.tar.xz"),
    ("macos", "xmrig-zecnero-macos.tar.gz"),
    ("windows-x86_64", "xmrig-zecnero-windows-x86_64.zip"),
]
NAME_RE = re.compile(r"^mainnet-v(\d+)\.(\d+)\.(\d+)$")
UA = {"User-Agent": "zecnero.de-miner-json/1"}


def get(url, limit=1 << 20):
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=30) as r:
        data = r.read(limit + 1)
    if len(data) > limit:
        raise RuntimeError(f"{url}: Antwort zu groß")
    return data


def exists(url):
    req = urllib.request.Request(url, headers=UA, method="HEAD")
    with urllib.request.urlopen(req, timeout=30) as r:
        return r.status == 200


def version(name):
    m = NAME_RE.match(name)
    return tuple(int(x) for x in m.groups()) if m else None


def verify_signature(sums, sig, tmp):
    home = os.path.join(tmp, "gnupg")
    os.mkdir(home, 0o700)
    gpg = ["gpg", "--homedir", home, "--batch", "--no-tty", "--quiet"]
    subprocess.run(gpg + ["--import", KEY_FILE], check=True, capture_output=True)
    fprs = subprocess.run(gpg + ["--with-colons", "--fingerprint"], check=True, capture_output=True, text=True).stdout
    primary = [l.split(":")[9] for l in fprs.splitlines() if l.startswith("fpr:")][:1]
    if primary != [KEY_FPR]:
        raise RuntimeError(f"Schlüsseldatei {KEY_FILE} hat nicht den Fingerabdruck {KEY_FPR}")
    p_sums, p_sig = os.path.join(tmp, "SHA256SUMS"), os.path.join(tmp, "SHA256SUMS.asc")
    open(p_sums, "wb").write(sums)
    open(p_sig, "wb").write(sig)
    r = subprocess.run(gpg + ["--status-fd", "1", "--verify", p_sig, p_sums], capture_output=True, text=True)
    valid = [l.split() for l in r.stdout.splitlines() if l.startswith("[GNUPG:] VALIDSIG ")]
    # VALIDSIG <fpr des Signaturschlüssels> … <fpr des Hauptschlüssels>
    if r.returncode != 0 or not valid or valid[0][-1] != KEY_FPR:
        raise RuntimeError("Signatur von SHA256SUMS ungültig oder nicht vom Release-Key " + KEY_FPR)


def main():
    old = None
    try:
        old = json.load(open(OUT))
    except FileNotFoundError:
        pass
    except Exception as e:
        print(f"WARNUNG: vorhandene {OUT} nicht lesbar ({e}), wird ersetzt", file=sys.stderr)

    name = get(f"{BASE}/mainnet/LATEST", 100).decode("ascii").strip()
    if not version(name):
        raise RuntimeError(f"mainnet/LATEST nennt keinen Release-Namen: {name!r}")
    if old and old.get("release") == name:
        return  # nichts Neues
    if old and version(old.get("release", "")) and version(name) < version(old["release"]):
        raise RuntimeError(f"mainnet/LATEST ({name}) ist älter als die veröffentlichte Version {old['release']}, nicht übernommen")

    rel = f"{BASE}/{name}"
    sums, sig, release = get(f"{rel}/SHA256SUMS"), get(f"{rel}/SHA256SUMS.asc"), get(f"{rel}/RELEASE", 1000)
    tmp = tempfile.mkdtemp(prefix="miner-json.")
    try:
        verify_signature(sums, sig, tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    listed = {}
    for line in sums.decode("utf-8").splitlines():
        m = re.match(r"^([0-9a-f]{64}) [ *]?(\S+)$", line.strip())
        if m:
            listed[m.group(2)] = m.group(1)
    if release.decode("ascii", "replace").strip() != name:
        raise RuntimeError(f"RELEASE in {name} nennt einen anderen Namen")
    if listed.get("RELEASE") != hashlib.sha256(release).hexdigest():
        raise RuntimeError(f"RELEASE in {name} passt nicht zur signierten SHA256SUMS")

    files = []
    for plat, fname in FILES:
        h = listed.get(fname)
        if not h:
            raise RuntimeError(f"{fname} fehlt in SHA256SUMS von {name}")
        if not exists(f"{rel}/{fname}"):
            raise RuntimeError(f"{rel}/{fname} nicht abrufbar")
        files.append((plat, fname, h))

    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    # Bewusst eine Plattform je Zeile: start.sh liest die Datei ohne JSON-Parser.
    lines = [
        "{",
        f'  "release": "{name}",',
        f'  "base": "{rel}/",',
        f'  "algo": "{ALGO}",',
        f'  "pool": "{POOL}",',
        f'  "signed_by": "{KEY_FPR}",',
        f'  "verified": "{now}",',
        '  "files": {',
    ]
    for i, (plat, fname, h) in enumerate(files):
        comma = "," if i < len(files) - 1 else ""
        lines.append(f'    "{plat}": {{"name": "{fname}", "sha256": "{h}"}}{comma}')
    lines += ["  }", "}", ""]
    text = "\n".join(lines)
    json.loads(text)  # muss gültiges JSON sein

    fd, part = tempfile.mkstemp(prefix=".miner.json.", dir=os.path.dirname(OUT))
    with os.fdopen(fd, "w") as f:
        f.write(text)
    os.chmod(part, 0o644)
    os.replace(part, OUT)
    print(f"miner.json: {name} veröffentlicht (vorher {old.get('release') if old else 'keine'})")


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        print(f"FEHLER: {e}. Die bisherige miner.json bleibt stehen.", file=sys.stderr)
        sys.exit(1)
