# zecnero-bridge configuration

The bridge reads one TOML file. Every key is optional: a missing key keeps its
default, and without any file the bridge runs on the defaults. To start from a
complete file with every key and what it does:

```
zecnero-bridge generate -o zecnero-bridge.toml
```

`zecnero-bridge generate` without `-o` prints the same file. It is also
checked in at the root of this repository as `zecnero-bridge.toml`.

## Which file is read

| Command | File |
|---|---|
| `zecnero-bridge -c FILE` | `FILE`. If it does not exist, the bridge stops with one line saying so. |
| `zecnero-bridge` | `zecnero-bridge.toml` in the current directory if it exists, and otherwise the defaults (logged as `No config file at zecnero-bridge.toml, using the defaults`). |

Unknown keys are refused, so a misspelled key stops the bridge instead of being
silently ignored. The one exception is a top-level `network`, described below.

## `[node]`: how to reach zecnerod

| Key | Type | Default | What it does |
|---|---|---|---|
| `rpc_url` | string | `"http://127.0.0.1:18732"` | zecnerod's JSON-RPC endpoint: `[rpc] listen_addr` in `zecnerod.toml`, as a URL. Plain HTTP. Mainnet RPC is 8732, Testnet and Regtest 18732. |
| `cookie_path` | path | unset: zecnerod's default cookie | zecnerod's RPC cookie file, `<[rpc] cookie_dir>/.cookie`. |
| `rpc_user` | string | unset | A user name, instead of the cookie. Set it together with `rpc_password`. |
| `rpc_password` | string | unset | A password, instead of the cookie. Set it together with `rpc_user`. |
| `network` | `"Mainnet"`, `"Testnet"` or `"Regtest"` | unset | The network the node must be on. Unset means use the node's. |
| `timeout_secs` | integer | `10` | Seconds to wait for an ordinary RPC call. |
| `long_poll_timeout_secs` | integer | `3600` | Seconds to let zecnerod hold a long poll open. On a quiet chain it holds one until the template's `maxtime`, so the default outlasts that. |

### Credentials

The bridge picks its credentials in this order, and logs one line saying which:

1. `rpc_user` and `rpc_password`, if both are set:
   `Using rpc_user and rpc_password from the config`.
2. Otherwise the cookie at `cookie_path`, or, if that is unset, at zecnerod's
   default location:

   | Platform | Default cookie |
   |---|---|
   | Linux | `$XDG_CACHE_HOME/zebra/.cookie`, else `~/.cache/zebra/.cookie` |
   | macOS | `~/Library/Caches/zebra/.cookie` |
   | Windows | `%LOCALAPPDATA%\zebra\.cookie` |

   zecnerod writes the cookie to `<[rpc] cookie_dir>/.cookie` when
   `[rpc] listen_addr` is set and `enable_cookie_auth = true` (the default).
   `cookie_dir` defaults to the directory above on every network. If
   `zecnerod.toml` sets `cookie_dir`, set `cookie_path` here to match.

   If the file exists: `Using the node's RPC cookie at <path>`.

   If it does not: `No RPC cookie at <path>, connecting without credentials
   (for a node with enable_cookie_auth = false)`. The bridge then sends no
   credentials at all, which is what a node with cookie authentication off on
   localhost wants.

zecnerod writes a new cookie every time it starts. When the node refuses the
bridge's credentials, the bridge reads the cookie again and retries once, so a
node restarted under a running bridge, or started after it, is picked up. If
the node still refuses, the bridge says what to set, for example:

```
zecnerod refused the bridge's RPC credentials: zecnerod has cookie authentication on and there is no cookie at /home/you/.cache/zebra/.cookie: set node.cookie_path to the .cookie file in the cookie_dir under [rpc] in zecnerod.toml
```

### Network

There is no network setting to get right. The bridge asks zecnerod:
`getblockchaininfo` reports `chain` as `main` or `test`, and zecnerod says
`test` on Regtest too, so for `test` the bridge also asks `getblockhash 0`.
The Testnet's genesis block is
`004aa9ae10c69d42dfba2ecd1485aab0881109c73d49796336a5c976461df0a8`; any
other genesis block is a Regtest chain. The bridge logs, for example:

```
Connected to zecnerod at http://127.0.0.1:18732: Testnet, height 250
```

The network fixes the proof-of-work limit the bridge holds templates to
(specification section 5.2; Regtest's is higher). Setting `node.network`
turns the answer into a check: if the node is on another network the bridge
stops with

```
node.network in the bridge config says Testnet, but zecnerod is on Regtest: remove node.network from the bridge config, or point node.rpc_url at a Testnet node
```

A top-level `network = ...`, as in `zecnerod.toml`, is accepted and ignored:
`Ignoring network in the config: the bridge takes the network from the node`.

## `[mining]`: how to ask for work

| Key | Type | Default | What it does |
|---|---|---|---|
| `long_poll` | bool | `true` | Pass the node's `longpollid` back, so it answers as soon as the tip or the mempool changes instead of on a timer. |
| `poll_interval_secs` | integer | `10` | Seconds between templates with long polling off, and the shortest gap between templates with it on. |
| `retry_interval_secs` | integer | `5` | Seconds to wait after a failed call, and between sync progress checks. |

## `[stratum]`: how to serve miners

| Key | Type | Default | What it does |
|---|---|---|---|
| `listen_addr` | socket address | `"127.0.0.1:3333"` | Where miners connect. `127.0.0.1` accepts miners on this machine only. To mine from other machines, bind to this machine's LAN address, or `0.0.0.0`, and see the warning below. |
| `keep_jobs` | integer | `64` | How many recent jobs to keep, across every connection. Each connection holds `keep_jobs / max_connections` of them, at least 2, so one miner's new jobs never push out another's. Must be larger than `max_connections`; a smaller value is raised to 2 per connection, with a warning. A share for a job that is gone is answered `Job not found`. |
| `max_connections` | integer | `32` | How many miners may be connected at once. |
| `max_connections_per_address` | integer | `8` | How many connections one source address may hold at once, so one address cannot take every slot of `max_connections`. A home rig runs a few miner processes behind one address. |
| `login_timeout_secs` | integer | `30` | Seconds a connection has to send its `login` before it is closed. A miner logs in as soon as it connects. |
| `idle_timeout_secs` | integer | `300` | Seconds a logged-in connection may send nothing before it is closed. The bridge advertises the `keepalive` extension, so XMRig sends a `keepalived` every 60 s; raise this for a miner that does not and mines solo at the network target. |
| `write_timeout_secs` | integer | `30` | Seconds one write to a miner may take before the connection is closed, so a miner that stops reading cannot hold a connection open for good. |
| `ban_after_bad_shares` | integer | `20` | Bad shares (a wrong proof of work, or an unreadable share) one source address may send, across its connections, before it is refused for `ban_secs`. The count survives reconnecting and lapses `ban_secs` after the address's last bad share; an accepted share from the address clears it. `0` turns banning off. |
| `ban_secs` | integer | `600` | Seconds a source address is refused after it reaches `ban_after_bad_shares`. |
| `max_nonces_per_job` | integer | `100000` | The most nonces one job records before it takes no more. A job is retired when the tip changes, so an honest miner records far fewer even at a low share difficulty. |
| `tls_listen_addr` | address | unset | A second listener for miners over TLS (`stratum+ssl`, xmrig `--tls`). Unset means none. It shares `max_connections`, the per-address limit and the bans with `listen_addr`; the handshake has `login_timeout_secs`. |
| `tls_cert` | path | unset | The certificate chain for `tls_listen_addr`, PEM. Required with it. Looked at once a minute and read again when it changes, so a renewed certificate needs no restart; a file that cannot be read keeps the old certificate, with an error in the log. |
| `tls_key` | path | unset | The private key for `tls_cert`, PEM (PKCS#8, PKCS#1 or SEC1). Required with it. |
| `share_difficulty` | integer | unset | An easier target to issue jobs at, as a stratum difficulty `D`: the share target is `2^256 / D`, or the network target if that is easier. A share takes about `D` hashes, so one arrives about every `D / hashrate` seconds (10000 is about 10 s at 1 kH/s). The miner counts these shares as accepted; only shares that also meet the network target are submitted as blocks. Unset means the network target: every share is a block, and a solo miner can show nothing accepted for a long time. |

The bridge has no authentication of its own: every connection that reaches the
listen address is served. Keep it on `127.0.0.1` unless you mine from other
machines; then bind to this machine's LAN address, or `0.0.0.0`, only behind a
firewall that admits just your own machines, and never expose the port to the
internet. The limits above (`max_connections`, `max_connections_per_address`,
the timeouts and the bad-share ban) bound what one address can do, but they are
not a substitute for a firewall.

The job's `target` field is the top 64 bits of the share target,
little-endian, which XMRig shows as difficulty `0xffffffffffffffff / target`:
the configured `share_difficulty`, or the network's when that is unset or
easier.

The job's `algo` field is the node's proof-of-work algorithm for the
template's height: `rx/zecnero` below NU2, `rx/zecnero2` from it. A share
that names an algorithm other than its job's is answered `Wrong algorithm`
and does not count toward `ban_after_bad_shares`.

The block pays the `miner_address` under `[mining]` in `zecnerod.toml`. The
miner's user name (`-u`) is ignored.

## `[pool]`: the PPLNS pool

Off by default, which is the solo bridge described above. On, every found
block pays the miners in its coinbase by their shares in the PPLNS window,
and a miner logs in as `-u N1ADDRESS[.worker][+DIFFICULTY]` (a transparent
address of the node's network; worker up to 32 characters `A-Z a-z 0-9 _ -`;
`+DIFFICULTY` fixes the difficulty instead of variable difficulty). Any other
login is answered `invalid address` and the connection closed.

| Key | Type | Default | What it does |
|---|---|---|---|
| `enabled` | bool | `false` | Run as a pool. |
| `fee_address` | string | unset | Where the fee goes. Must be `miner_address` in `zecnerod.toml`. Required when enabled, checked against the node's network at start. |
| `fee_ppm` | integer | `10000` | Fee in parts per million of the miner reward (1 %). At most `100000`. |
| `min_payout` | integer | `100000` | Smallest miner output in neros; less is kept as credit. |
| `max_outputs` | integer | `200` | Most miner outputs per coinbase, 1 to 1000; the rest is kept as credit. |
| `window_factor_percent` | integer | `200` | PPLNS window in percent of the network difficulty. |
| `refresh_secs` | integer | `30` | Seconds between coinbase rebuilds on an unchanged tip. |
| `db_path` | path | `"/var/lib/zecnero/pool.sqlite"` | SQLite database of shares, blocks and credits. |
| `api_listen` | socket address | `"127.0.0.1:8091"` | Where the statistics API listens. |
| `start_difficulty` | integer | `20000` | Difficulty a connection starts at. Not below `min_difficulty`. |
| `min_difficulty` | integer | `5000` | Lowest difficulty variable difficulty sets. |
| `target_share_secs` | integer | `15` | Seconds between shares variable difficulty aims for. |

Variable difficulty retargets a connection once it has sent at least 4
shares and 60 seconds have passed, or after 4 minutes whatever it sent, by at
most a factor of 4 either way, never below `min_difficulty` nor above the
network difficulty, and only when the change is at least 10 %. A new
difficulty is sent as a new job; shares for older jobs count at the
difficulty of their job. `stratum.share_difficulty` is not used in pool mode.

Every template, and every `refresh_secs` on an unchanged tip, the pool
replaces the coinbase output to `fee_address` with the fee and one output per
miner, and asks the node whether the block is valid (proposal mode) before
any miner gets it. The founder output and every other output stay as the
node made them, and the outputs add up to what the node's did. If the
template does not pay `fee_address` exactly once, the split cannot be made,
or the node rejects it, the node's template goes out unchanged (the whole
miner reward to `fee_address`) and the reason is logged as an error. A
refresh keeps older jobs valid; only a new tip retires them.

A block the node accepts is recorded with what it pays. Every minute the pool
checks its open blocks against the node's chain: `confirmed` while the chain
has them, `mature` after 100 confirmations. A block whose height holds
another block is `pending` until that block is 10 deep (it and 9 on top),
then `orphaned`, which takes back the credits the block paid out or held
back. An orphan whose hash is back at its height before it would have
matured is `confirmed` again and makes its credit changes again; after that
it is no longer followed. Shares older than a day are then deleted, except
those the PPLNS window still needs.

### Statistics API

On `api_listen` the pool answers `GET` (and `HEAD`) with JSON, for a web
server in front to publish (nginx: `location /pool/api/ { proxy_pass
http://127.0.0.1:8091/api/; }`). One request per connection, no body, the
query string ignored, at most 64 connections at once.

| Path | Answer |
|---|---|
| `/api/stats` | `round` (work since the pool's last block, its start, `effort_percent` against the current difficulty), `pool.luck` (blocks with a known effort and their combined effort: all their work over all their difficulties), `network.hashrate` (difficulty / 75 s). Also: pool hash rate (10 min, 1 h), miners and workers with a share in the last 10 min, fee and payout settings, blocks by status; network height, difficulty and algorithm; window size and fill; the last block; what the current template pays (`split: false` if it goes out unsplit). |
| `/api/miner/<address>` | `history`: the address's hash rate over the last 24 h in 30-minute points, from the shares kept (nothing extra is stored per address). Also: hash rate, workers (last share in the last day), weight and percent of the window, credit, what the current template pays it, payout sums by block status, the last 50 payouts. `400` for anything but a transparent address of the node's network. |
| `/api/blocks` | The last 50 blocks: height, hash, time, finder, reward, fee, status, confirmations, number of miners paid, and `effort_percent`: the work of the round the block ended over the network difficulty it was found at (null for blocks from before this was counted). |
| `/api/history/24h`, `/7d`, `/30d` | The pool's hash rate history: `points` of `[time, pool H/s, network H/s or null, miners, workers]`, 10 min, 1 h or 4 h wide (`step`). Pool rate and miners come from the shares (a 10-minute step at a time, kept 31 days in the table `history`, filled once from the shares kept when it is empty); the network rate is the difficulty over 75 s, recorded only for steps that ended while the bridge ran. |

Amounts are in neros (10^8 per ZMR), hash rates in hashes per second, times
in Unix seconds. The static page in `web/pool/` reads the API at `./api/`.

## While the node is not ready

The bridge does not exit while zecnerod is starting or syncing. It retries
every `retry_interval_secs` and says why:

```
Waiting for zecnerod at http://127.0.0.1:18732: Connection refused (os error 111)
Waiting for node to sync: height 1200 / 4000 (30%)
Node synced, waiting for the mempool to start (height 4000)
Node synced, serving work at height 4001
```

zecnerod refuses templates with `mempool is not active` for a minute or two
after it reaches the tip. While it does, and its height is within two blocks
of its estimate, the bridge says so instead of showing a percentage.

In the sync line, the first number is the node's height (`blocks` from
`getblockchaininfo`), the second is the larger of that and the node's estimate
of the network's tip (`estimatedheight`). The percentage stops at 99 until the
node actually serves a template, because the estimate is only an estimate.

A node that has no `miner_address` is reported, and asked again, every
`retry_interval_secs`:

```
The node has no miner address: set miner_address under [mining] in zecnerod.toml (for example miner_address = "nm...") and restart zecnerod
```

## `--check-template`

`zecnero-bridge --check-template` connects to the node, fetches one template,
assembles its block, and asks the node whether that block is well formed,
without mining. It prints exactly one line on standard output (logs, warnings
only, go to standard error) and exits with:

| Exit | Line |
|---|---|
| 0 | `Node OK, template OK, ready to mine` |
| 3 | `Node is still syncing: height X / Y (Z%). Wait, then run --check-template again.` or, once synced but before the mempool starts, `Node synced, waiting for the mempool to start (height X). Wait, then run --check-template again.` |
| 4 | `Can't reach zecnerod at <url>: <reason>. Start it, with listen_addr = "<host:port>" under [rpc] in zecnerod.toml.` (host:port from rpc_url; `127.0.0.1:18732` by default) |
| 1 | Anything else: one line with the reason and what to do, such as the missing miner address above, refused credentials, a config file that does not parse, or a network mismatch. |
| 2 | A command line the bridge does not understand. |

## Other errors

Every error the bridge stops on is one line that says what to do next, such as:

```
could not parse zecnero-bridge.toml at line 4: duplicate key. Fix that line, or compare the file with the output of: zecnero-bridge generate
could not listen for miners on 127.0.0.1:3333: Address already in use (os error 98). Stop whatever is using it (another zecnero-bridge?), or set listen_addr under [stratum] in the bridge config
```
