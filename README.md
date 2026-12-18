# zecnero.de pool

Source code, website and operating files of the **unofficial PPLNS mining pool for Zecnero (ZMR)** running at
**[zecnero.de](https://zecnero.de)**. Everything that runs there is in this repository, so you can read what the
pool does with your shares and what the start scripts do on your computer before you run them.

The pool is run by Async Brain Cube UG (haftungsbeschränkt), Germany ([legal notice](https://zecnero.de/impressum.html)).
It is **not** part of the Zecnero project; the official project is at [zecnero.org](https://zecnero.org).

> **Deutsch:** Quellcode, Webseite und Betriebsdateien des inoffiziellen PPLNS-Pools auf zecnero.de. Alles, was dort
> läuft, steht in diesem Repository: die Pool-Software, die Startskripte und die Server-Konfiguration.

## How the pool pays

- **PPLNS, paid straight from the coinbase.** Every block the pool finds pays each miner in the PPLNS window with an
  output of its own to their transparent `N1…` address. There is no pool wallet; the pool never holds your coins.
- **Window:** the newest shares whose difficulties add up to 200 % of the network difficulty. Every share is checked
  with RandomX before it counts.
- **Fee:** currently **0 %** (promotion since 18 Dec 2026, normally 1 %), configured as `fee_ppm` in
  [`deploy/zecnero.de/config/zecnero-bridge.toml`](deploy/zecnero.de/config/zecnero-bridge.toml). The founder share
  of the protocol (3 %) goes out unchanged.
- **Small amounts** below 0.001 ZMR are kept as a credit and paid with a later block. If the pool shuts down, open
  credit is lost.
- **Check it yourself:** every block on [zecnero.de/pool](https://zecnero.de/pool/) links to the official
  [explorer](https://explorer.zecnero.org/), where the coinbase shows every payout.

## What is in here

| Path | What |
|---|---|
| `src/` | The pool: a fork of the official [zecnero-bridge](https://gitlab.com/zecnero/zecnero-bridge) 0.2.0 (`5d6a69a`) with PPLNS, coinbase split, vardiff, ledger (SQLite), statistics API, stratum over TLS |
| `web/site/`, `web/pool/` | The website zecnero.de and zecnero.de/pool (static, no external requests, CSP `default-src 'self'`) |
| `web/start.sh`, `web/start.ps1` | The one-line start scripts for Linux/macOS and Windows |
| `deploy/miner-json/` | Generator for `zecnero.de/miner.json`: follows the official release, checks `SHA256SUMS` against the Zecnero release key |
| `deploy/zecnero.de/` | The live configuration: zecnerod, pool and miner config, systemd units, nginx, status page generator, log retention, certificate hook |
| `docs/config.md` | Every configuration key and the statistics API |
| `scripts/regtest.sh` | Acceptance test: a real zecnerod on Regtest, three miners, one block paying all of them |

## What the start scripts do

1. Read [`zecnero.de/miner.json`](https://zecnero.de/miner.json): the latest official miner and its checksum.
   zecnero.de only publishes a version whose `SHA256SUMS` carries a valid signature of the Zecnero release key
   (`FFFC 8AC0 2BF7 B4B4 50B4 3B1F 6532 09A3 44E7 5767`).
2. Compare that checksum with the official `SHA256SUMS` on downloads.zecnero.org (and check its signature if `gpg` is
   installed), download the official `xmrig-zecnero` from there and check the file. Anything that doesn't match stops
   the script.
3. Pick the threads from the L3 cache, check huge pages (Linux: asks before using `sudo`), write
   `~/zecnero-miner/config.json` and start the miner in the foreground, connected over TLS to `zecnero.de:3334`.

No root needed, no autostart. To read before running:

```bash
curl -fsSLo start.sh https://zecnero.de/start.sh && less start.sh && sh start.sh N1YOURADDRESS
```

The files served by zecnero.de are the ones in `web/` of this repository.

## Build and test

```bash
cargo build --release            # binary: target/release/zecnero-bridge
cargo test --release
scripts/regtest.sh               # needs network for the zecnerod download, runs Regtest only
```

## Security and contact

Please report security issues privately to **hallo@flexitag.de** before posting anywhere public. Issues and pull
requests are welcome.

## License and credits

MIT OR Apache-2.0, like upstream ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
Based on [zecnero-bridge](https://gitlab.com/zecnero/zecnero-bridge) by the Zecnero developers (its original README is
in [docs/upstream-bridge-README.md](docs/upstream-bridge-README.md)). The coinbase rewrite follows the approach of
[hempy420/fkfc-zecnero-bridge](https://github.com/hempy420/fkfc-zecnero-bridge) (MIT/Apache).
