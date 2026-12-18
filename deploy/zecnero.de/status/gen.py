#!/usr/bin/python3 -I
# Statusdaten für zecnero.de: liest zecnerod-RPC (lokal) und xmrig-API (lokal), schreibt status.json.
# Läuft als Benutzer zecnero per systemd-Timer (zecnero-status.timer).
import json, os, time, urllib.request, base64

OUT = "/var/www/zecnero/status.json"
RPC = "http://127.0.0.1:8732"
COOKIE = "/var/lib/zecnero/.cookie"
XMRIG = "http://127.0.0.1:18080/2/summary"


def rpc(method, params=None):
    auth = base64.b64encode(open(COOKIE).read().strip().encode()).decode()
    req = urllib.request.Request(RPC, json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params or []}).encode(),
                                 {"Content-Type": "application/json", "Authorization": "Basic " + auth})
    return json.load(urllib.request.urlopen(req, timeout=10))["result"]


s = {"updated": int(time.time()), "node_ok": False}
try:
    info = rpc("getinfo")
    bc = rpc("getblockchaininfo")
    mi = rpc("getmininginfo")
    peers = rpc("getpeerinfo")
    tip = rpc("getblock", [bc["bestblockhash"], 1])
    s.update({
        "node_ok": True,
        "version": info.get("subversion", "").strip("/"),
        "height": bc.get("blocks"),
        "estimated_height": bc.get("estimatedheight"),
        "synced": bc.get("blocks", 0) >= bc.get("estimatedheight", 0) - 10,
        "difficulty": info.get("difficulty"),
        "network_hashps": mi.get("networkhashps"),
        "peers_in": sum(1 for p in peers if p.get("inbound")),
        "peers_out": sum(1 for p in peers if not p.get("inbound")),
        "tip_hash": bc.get("bestblockhash"),
        "tip_time": tip.get("time"),
        "supply": (bc.get("chainSupply") or {}).get("chainValue"),
    })
except Exception as e:
    s["node_error"] = type(e).__name__
try:
    x = json.load(urllib.request.urlopen(XMRIG, timeout=5))
    hr = x.get("hashrate", {}).get("total", [None, None, None])
    s["miner_hashps"] = hr[1] or hr[0]
except Exception:
    s["miner_hashps"] = None

tmp = OUT + ".tmp"
with open(tmp, "w") as f:
    json.dump(s, f)
os.chmod(tmp, 0o644)
os.replace(tmp, OUT)
