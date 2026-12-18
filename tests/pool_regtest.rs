//! The pool against a real `zecnerod` on Regtest: the bridge binary with
//! `[pool]` enabled, three miners with their own addresses, a block whose
//! coinbase pays all of them, and the statistics API checked against the
//! node's chain.
//!
//! Ignored by default, because it needs a `zecnerod` binary. Run it with
//! `scripts/regtest.sh`, which downloads and verifies one, or:
//!
//! ```sh
//! ZECNEROD=/path/to/zecnerod cargo test --release --test pool_regtest -- --ignored --nocapture
//! ```
//!
//! The node and the bridge run as child processes in a directory of their
//! own (`POOL_REGTEST_DIR`, or a temporary one) on ports the operating system
//! picks, and are killed when the test ends. A Regtest block costs about two
//! RandomX hashes, so every share at the network target is a block
//! candidate: the pool submits the first on each parent and counts the rest
//! as shares.

#![allow(
    clippy::print_stderr,
    reason = "progress and the result for whoever runs this ignored test"
)]

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use zecnero_bridge::config::Network;
use zecnero_bridge::pool::coinbase::script_address;
use zecnero_bridge::pow::{build_cache, build_vm, pow_value};
use zecnero_bridge::stratum::messages::Algorithm;

/// The pool fee in ppm: `POOL_REGTEST_FEE_PPM`, by default 10000 (1 %). 0 checks that the node
/// takes a coinbase whose fee output holds only the rounding remainder, possibly zero.
fn fee_ppm() -> u32 {
    std::env::var("POOL_REGTEST_FEE_PPM").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000)
}

/// The node's miner address, and so the pool's fee address. Its key was
/// discarded: Regtest coins are worth nothing.
const FEE_ADDRESS: &str = "nmC73WvtQTnZrZZRp7yVAVutVprDNEGVPpy";

/// How many miners take part.
const MINERS: usize = 3;

/// Accepted shares each miner sends before the block that must pay them all.
const WARMUP_SHARES: usize = 4;

/// A Regtest address over a hash of `tag` bytes, without a key.
fn address(tag: u8) -> String {
    let mut script = vec![0x76, 0xa9, 0x14];
    script.extend_from_slice(&[tag; 20]);
    script.extend_from_slice(&[0x88, 0xac]);
    script_address(&script, Network::Regtest).unwrap()
}

/// The node and the bridge, killed when dropped.
struct Processes {
    dir: PathBuf,
    keep_dir: bool,
    children: Vec<Child>,
}

impl Drop for Processes {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        if !self.keep_dir {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl Processes {
    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn logs(&self) -> String {
        format!(
            "--- zecnerod.log (tail)\n{}\n--- bridge.log (tail)\n{}",
            tail(&self.log("zecnerod.log"), 30),
            tail(&self.log("bridge.log"), 60),
        )
    }

    fn spawn(&mut self, name: &str, command: &mut Command) {
        let log = std::fs::File::create(self.dir.join(format!("{name}.log"))).unwrap();
        let child = command
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap_or_else(|error| panic!("{name} does not start: {error}"));
        self.children.push(child);
    }
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<_> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// An address on the loopback interface with a port nothing listens on.
fn free_addr() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

/// The node's JSON-RPC, with the cookie it wrote.
struct Rpc {
    url: String,
    cookie: PathBuf,
    client: reqwest::Client,
}

impl Rpc {
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let cookie = std::fs::read_to_string(&self.cookie).map_err(|e| e.to_string())?;
        let (user, password) = cookie.trim().split_once(':').ok_or("bad cookie")?;
        let reply: Value = self
            .client
            .post(&self.url)
            .basic_auth(user, Some(password))
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        if !reply["error"].is_null() {
            return Err(reply["error"].to_string());
        }
        Ok(reply["result"].clone())
    }

    async fn height(&self) -> u64 {
        self.call("getblockchaininfo", json!([])).await.unwrap()["blocks"]
            .as_u64()
            .unwrap()
    }

    /// The outputs of the coinbase of the block at `height`: address and
    /// value, and the block's hash.
    async fn coinbase_outputs(&self, height: u64) -> (String, Vec<(String, i64)>) {
        let hash = self.call("getblockhash", json!([height])).await.unwrap();
        let hash = hash.as_str().unwrap().to_string();
        let block = self.call("getblock", json!([hash, 1])).await.unwrap();
        let txid = block["tx"][0].as_str().unwrap().to_string();
        let tx = self.call("getrawtransaction", json!([txid, 1])).await.unwrap();
        let outputs = tx["vout"]
            .as_array()
            .unwrap()
            .iter()
            .map(|out| {
                (
                    out["scriptPubKey"]["addresses"][0]
                        .as_str()
                        .unwrap_or("?")
                        .to_string(),
                    out["valueZat"].as_i64().unwrap(),
                )
            })
            .collect();
        (hash, outputs)
    }
}

/// The pool's statistics API.
struct Api {
    base: String,
    client: reqwest::Client,
}

impl Api {
    async fn get(&self, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{path}: {}", response.status());
        response.json().await.unwrap()
    }
}

/// A minimal stratum miner that keeps the newest job it was sent.
struct Miner {
    reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
    next_id: u64,
    session: String,
    job: Value,
    login: String,
    /// A line read in part, kept across reads that timed out.
    partial: Vec<u8>,
}

impl Miner {
    async fn connect(addr: SocketAddr, login: &str) -> Self {
        let mut stream = None;
        for _ in 0..300 {
            if let Ok(s) = TcpStream::connect(addr).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (reader, writer) = stream
            .unwrap_or_else(|| panic!("the bridge never listened on {addr}"))
            .into_split();
        let mut miner = Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 0,
            session: String::new(),
            job: Value::Null,
            login: login.to_string(),
            partial: Vec::new(),
        };

        for _ in 0..300 {
            let reply = miner
                .call(
                    "login",
                    json!({"login": login, "pass": "x", "agent": "pool-regtest/1"}),
                )
                .await;
            assert!(reply["error"].is_null(), "login {login}: {reply}");
            if reply["result"]["job"].is_object() {
                miner.session = reply["result"]["id"].as_str().unwrap().to_string();
                miner.job = reply["result"]["job"].clone();
                return miner;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the bridge never had any work");
    }

    /// The next message, or `None` if none came within `timeout`. A job
    /// notification is kept as the current job.
    async fn read(&mut self, timeout: Duration) -> Option<Value> {
        // `read_until` keeps what it read in `partial` when it times out.
        let read = tokio::time::timeout(timeout, self.reader.read_until(b'\n', &mut self.partial)).await;
        let read = read.ok()?.unwrap();
        assert!(read > 0 || !self.partial.is_empty(), "the bridge closed the connection of {}", self.login);
        let line = std::mem::take(&mut self.partial);
        let message: Value = serde_json::from_slice(&line).unwrap();
        if message["method"] == "job" {
            self.job = message["params"].clone();
        }
        Some(message)
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({"id": id, "jsonrpc": "2.0", "method": method, "params": params});
        self.writer
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();

        loop {
            let message = self
                .read(Duration::from_secs(60))
                .await
                .expect("the bridge answers within a minute");
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    /// Takes the jobs the bridge sent in the meantime.
    async fn refresh(&mut self) {
        while self.read(Duration::from_millis(50)).await.is_some() {}
    }

    /// Sends hashes of the current job, from `nonce` on, until one is
    /// accepted. Returns the next nonce to try.
    async fn mine_one(&mut self, vms: &mut Vms, mut nonce: u32) -> u32 {
        for _ in 0..200 {
            let job = self.job.clone();
            let algorithm = Algorithm::from_name(job["algo"].as_str().unwrap_or("rx/zecnero")).unwrap();
            let mut input = hex::decode(job["blob"].as_str().unwrap()).unwrap();
            input[108..112].copy_from_slice(&nonce.to_le_bytes());
            let vm = vms.get(algorithm, job["seed_hash"].as_str().unwrap());
            let result = pow_value(algorithm, vm, &input).unwrap();
            nonce = nonce.wrapping_add(1);

            let reply = self
                .call(
                    "submit",
                    json!({
                        "id": self.session,
                        "job_id": job["job_id"],
                        "nonce": hex::encode((nonce - 1).to_le_bytes()),
                        "result": hex::encode(result),
                        "algo": algorithm.name(),
                    }),
                )
                .await;

            match reply["error"]["message"].as_str() {
                None => return nonce,
                Some("Low difficulty share") => continue,
                // A job of a tip that is gone: take the new one.
                Some("Job not found" | "Invalid job id") => {
                    self.refresh().await;
                }
                Some(_) => panic!("{} got {reply}", self.login),
            }
        }
        panic!("{} found no share in 200 hashes", self.login);
    }
}

/// RandomX machines by algorithm and seed.
#[derive(Default)]
struct Vms(Vec<(Algorithm, String, randomx_rs::RandomXVM)>);

impl Vms {
    fn get(&mut self, algorithm: Algorithm, seed: &str) -> &randomx_rs::RandomXVM {
        let index = match self.0.iter().position(|(a, s, _)| *a == algorithm && s == seed) {
            Some(index) => index,
            None => {
                let cache = build_cache(&hex::decode(seed).unwrap()).unwrap();
                self.0.push((algorithm, seed.to_string(), build_vm(algorithm, cache).unwrap()));
                self.0.len() - 1
            }
        };
        &self.0[index].2
    }
}

async fn wait_for(what: &str, timeout: Duration, mut done: impl AsyncFnMut() -> bool, logs: impl Fn() -> String) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}\n{}", logs());
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn write_config(dir: &Path, rpc_addr: SocketAddr, p2p_addr: SocketAddr, stratum: SocketAddr, api: SocketAddr) {
    std::fs::write(
        dir.join("zecnerod.toml"),
        format!(
            r#"[network]
network = "Regtest"
listen_addr = "{p2p_addr}"
cache_dir = false

[state]
cache_dir = "{state}"
ephemeral = true

[rpc]
listen_addr = "{rpc_addr}"
cookie_dir = "{dir}"
enable_cookie_auth = true

[mining]
miner_address = "{FEE_ADDRESS}"

[tracing]
use_color = false
"#,
            state = dir.join("state").display(),
            dir = dir.display(),
        ),
    )
    .unwrap();

    // The window is 1000 times Regtest's difficulty of about 2, so that
    // every share of the test counts; a refresh every second, so that the
    // coinbase follows the shares at once.
    std::fs::write(
        dir.join("zecnero-bridge.toml"),
        format!(
            r#"[node]
rpc_url = "http://{rpc_addr}"
cookie_path = "{cookie}"
timeout_secs = 30

[mining]
long_poll = true
poll_interval_secs = 1
retry_interval_secs = 1

[stratum]
listen_addr = "{stratum}"

[pool]
enabled = true
fee_address = "{FEE_ADDRESS}"
fee_ppm = {fee_ppm}
min_payout = 100000
max_outputs = 200
window_factor_percent = 100000
refresh_secs = 1
db_path = "{db}"
api_listen = "{api}"
"#,
            fee_ppm = fee_ppm(),
            cookie = dir.join(".cookie").display(),
            db = dir.join("pool.sqlite").display(),
        ),
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "needs a zecnerod binary in ZECNEROD (scripts/regtest.sh)"]
async fn the_pool_pays_three_miners_from_one_coinbase() {
    let Some(zecnerod) = std::env::var_os("ZECNEROD") else {
        eprintln!("skipped: set ZECNEROD to a zecnerod binary, or run scripts/regtest.sh");
        return;
    };

    let (dir, keep_dir) = match std::env::var_os("POOL_REGTEST_DIR") {
        Some(dir) => (PathBuf::from(dir), true),
        None => (
            std::env::temp_dir().join(format!("zecnero-pool-regtest-{}", std::process::id())),
            false,
        ),
    };
    let _ = std::fs::remove_dir_all(dir.join("state"));
    std::fs::create_dir_all(&dir).unwrap();

    let (rpc_addr, p2p_addr, stratum_addr, api_addr) = (free_addr(), free_addr(), free_addr(), free_addr());
    write_config(&dir, rpc_addr, p2p_addr, stratum_addr, api_addr);

    let mut processes = Processes {
        dir: dir.clone(),
        keep_dir,
        children: Vec::new(),
    };
    processes.spawn(
        "zecnerod",
        Command::new(&zecnerod)
            .arg("-c")
            .arg(dir.join("zecnerod.toml"))
            .arg("start"),
    );

    let rpc = Rpc {
        url: format!("http://{rpc_addr}"),
        cookie: dir.join(".cookie"),
        client: reqwest::Client::new(),
    };
    let logs = || processes.logs();
    wait_for(
        "zecnerod's RPC and first template",
        Duration::from_secs(120),
        async || rpc.call("getblocktemplate", json!([])).await.is_ok(),
        &logs,
    )
    .await;

    processes.spawn(
        "bridge",
        Command::new(env!("CARGO_BIN_EXE_zecnero-bridge"))
            .env("RUST_LOG", "info")
            .arg("-c")
            .arg(dir.join("zecnero-bridge.toml")),
    );
    let logs = || processes.logs();

    let api = Api {
        base: format!("http://{api_addr}"),
        client: reqwest::Client::new(),
    };

    // Three miners, each with its own address and worker.
    let addresses: Vec<String> = (1..=MINERS as u8).map(address).collect();
    let mut miners = Vec::new();
    for (i, address) in addresses.iter().enumerate() {
        miners.push(Miner::connect(stratum_addr, &format!("{address}.w{}", i + 1)).await);
    }
    let mut vms = Vms::default();
    let mut nonces = vec![1u32; MINERS];

    // Every miner sends shares; some of them are blocks, the first ones with
    // an empty window, all of them to the fee address.
    let start_height = rpc.height().await;
    for _ in 0..WARMUP_SHARES {
        for (i, miner) in miners.iter_mut().enumerate() {
            miner.refresh().await;
            nonces[i] = miner.mine_one(&mut vms, nonces[i]).await;
        }
    }
    eprintln!(
        "warm-up: {} shares, chain {start_height} -> {}",
        WARMUP_SHARES * MINERS,
        rpc.height().await
    );

    // The window now holds all three, and a refresh splits the coinbase
    // among them.
    wait_for(
        "a template that pays all three miners",
        Duration::from_secs(30),
        async || {
            let stats = api.get("/api/stats").await;
            let paid = stats["template"]["paid"].as_array().cloned().unwrap_or_default();
            addresses
                .iter()
                .all(|a| paid.iter().any(|p| p["address"] == json!(a)))
        },
        &logs,
    )
    .await;
    let stats = api.get("/api/stats").await;
    eprintln!("template: {}", stats["template"]);

    // Mine until the node takes a block of that split.
    let before = rpc.height().await;
    let mut found = None;
    for round in 0..20 {
        let miner = &mut miners[round % MINERS];
        miner.refresh().await;
        nonces[round % MINERS] = miner.mine_one(&mut vms, nonces[round % MINERS]).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let height = rpc.height().await;
        if height > before {
            for h in before + 1..=height {
                let (hash, outputs) = rpc.coinbase_outputs(h).await;
                let paid_miners = outputs.iter().filter(|(a, _)| addresses.contains(a)).count();
                if paid_miners >= MINERS {
                    found = Some((h, hash, outputs));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
    }
    let Some((height, hash, outputs)) = found else {
        panic!("no block paid all three miners\n{}", logs());
    };

    let total: i64 = outputs.iter().map(|(_, v)| v).sum();
    let fee: i64 = outputs
        .iter()
        .filter(|(a, _)| a == FEE_ADDRESS)
        .map(|(_, v)| v)
        .sum();
    let miner_sum: i64 = outputs
        .iter()
        .filter(|(a, _)| addresses.contains(a))
        .map(|(_, v)| v)
        .sum();

    // The ledger, through the API, says what the chain says.
    let blocks = api.get("/api/blocks").await;
    let block = blocks["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["hash"] == json!(hash))
        .cloned()
        .unwrap_or_else(|| panic!("block {hash} not in /api/blocks: {blocks}"));
    assert_eq!(block["height"], json!(height));
    assert_eq!(block["miners"], json!(MINERS));
    assert_eq!(block["reward"], json!(total), "the split reward is the whole coinbase on Regtest");
    assert_eq!(block["fee"], json!(fee));
    // The fee is fee_ppm of the miner reward, plus the rounding remainder of a few neros.
    let expected_fee = total * i64::from(fee_ppm()) / 1_000_000;
    assert!((expected_fee..=expected_fee + MINERS as i64).contains(&fee), "fee {fee}, expected about {expected_fee}");
    assert_eq!(fee + miner_sum, total);
    // The block ended a round: its effort is known, and the next round starts at zero.
    assert!(block["effort_percent"].as_f64().is_some_and(|e| e > 0.0), "{block}");

    for (address, value) in outputs.iter().filter(|(a, _)| addresses.contains(a)) {
        let miner = api.get(&format!("/api/miner/{address}")).await;
        let payout = miner["payouts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["hash"] == json!(hash))
            .cloned()
            .unwrap_or_else(|| panic!("no payout of {hash} for {address}: {miner}"));
        assert_eq!(payout["amount"], json!(value), "{address}");
        assert_eq!(miner["workers"].as_array().unwrap().len(), 1, "{miner}");
        assert!(miner["hashrate_10m"].as_f64().unwrap() > 0.0, "{miner}");
        assert!(miner["window"]["percent"].as_f64().unwrap() > 0.0, "{miner}");
    }

    let stats = api.get("/api/stats").await;
    assert!(stats["pool"]["luck"]["blocks"].as_u64().is_some_and(|n| n >= 1), "{stats}");
    assert!(stats["pool"]["luck"]["effort_percent"].as_f64().is_some(), "{stats}");
    assert!(stats["network"]["hashrate"].as_f64().is_some(), "{stats}");
    let history = api.get("/api/history/24h").await;
    assert!(history["points"].is_array(), "{history}");
    assert_eq!(stats["pool"]["miners"], json!(MINERS), "{stats}");
    assert_eq!(stats["pool"]["workers"], json!(MINERS), "{stats}");
    assert_eq!(stats["window"]["miners"], json!(MINERS), "{stats}");

    // Two more blocks on top (the node's own, to the fee address), then the
    // tracker, which looks every minute, confirms the pool's block.
    rpc.call("generate", json!([2])).await.unwrap();
    let tip = rpc.height().await;
    let expected = tip - height + 1;
    wait_for(
        "the tracker to confirm the block",
        Duration::from_secs(150),
        async || {
            let blocks = api.get("/api/blocks").await;
            blocks["blocks"].as_array().unwrap().iter().any(|b| {
                b["hash"] == json!(hash) && b["status"] == "confirmed" && b["confirmations"] == json!(expected)
            })
        },
        &logs,
    )
    .await;

    let all = api.get("/api/blocks").await;
    let stats = api.get("/api/stats").await;
    let counts = stats["pool"]["blocks"].clone();

    eprintln!("RESULT block accepted: height {height}, hash {hash}");
    eprintln!("RESULT coinbase outputs: {} ({} miners, 1 fee)", outputs.len(), MINERS);
    for (address, value) in &outputs {
        let role = if address == FEE_ADDRESS { "fee" } else { "miner" };
        eprintln!("RESULT   {role:5} {address} {value}");
    }
    eprintln!("RESULT sum {total} = fee {fee} + miners {miner_sum}");
    eprintln!("RESULT tracker: confirmed with {expected} confirmations (tip {tip})");
    eprintln!(
        "RESULT pool blocks in the ledger: {} {counts}",
        all["blocks"].as_array().unwrap().len()
    );
    eprintln!("RESULT stats: {}", serde_json::to_string(&stats["pool"]).unwrap());

    // To look at the pool page against a live API: the processes stay up
    // this long, without miners.
    drop(miners);
    if let Some(secs) = std::env::var("POOL_REGTEST_HOLD_SECS").ok().and_then(|s| s.parse().ok()) {
        eprintln!("holding node and bridge for {secs} s, API on http://{api_addr}/api/");
        std::fs::write(dir.join("api_addr"), api_addr.to_string()).unwrap();
        tokio::time::sleep(Duration::from_secs(secs)).await;
    }
}
