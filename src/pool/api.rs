//! The pool's statistics as JSON over HTTP:
//!
//! - `GET /api/stats`: the pool, the network, the PPLNS window, the last
//!   block and what the current template pays;
//! - `GET /api/miner/<address>`: one miner's hash rate, workers, share of the
//!   window, credit and payouts;
//! - `GET /api/blocks`: the newest blocks with status, confirmations and the
//!   effort of their round;
//! - `GET /api/history/24h`, `/7d`, `/30d`: the pool's hash rate history, with
//!   the network's where it was recorded.
//!
//! It listens on loopback, and a web server in front publishes it (nginx:
//! `/pool/api/` to `http://<api_listen>/api/`). It speaks just enough HTTP/1.1
//! for that: one request per connection, `GET` and `HEAD`, no body, the query
//! string ignored. Ledger reads take its locks, so they run off the async
//! threads.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

use crate::error::BridgeError;
use crate::job::Work;

use super::coinbase;
use super::ledger::{BlockRecord, Ledger};
use super::session::{unix_now, PoolContext};
use super::vardiff::target_difficulty;

/// The longest request head read, in bytes.
pub const MAX_REQUEST: usize = 8 * 1024;

/// How long a client has to send its request, and to take the answer.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Connections served at once; more are closed at once.
pub const MAX_CONNECTIONS: usize = 64;

/// Blocks in `/api/blocks`.
pub const BLOCKS: usize = 50;

/// Payouts in `/api/miner/<address>`.
pub const PAYOUTS: usize = 50;

/// The short and the long period of the hash rates, in seconds.
pub const PERIODS: (u64, u64) = (600, 3600);

/// The network's target block time, in seconds (Zecnero protocol parameters:
/// 75 seconds). The network hash rate is its difficulty over this.
pub const BLOCK_SECS: u64 = 75;

/// The history ranges: name, span and point width, in seconds.
pub const HISTORY: [(&str, u64, u64); 3] = [
    ("24h", 24 * 3600, 600),
    ("7d", 7 * 24 * 3600, 3600),
    ("30d", 30 * 24 * 3600, 4 * 3600),
];

/// One miner's hash rate history in `/api/miner/<address>`: span and point
/// width, in seconds. It comes from the shares kept, which are at least a day.
pub const MINER_HISTORY: (u64, u64) = (24 * 3600, 1800);

/// The longest address looked up. Transparent addresses are 35 characters.
const MAX_ADDRESS: usize = 64;

/// An answer: HTTP status and JSON body.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    /// The HTTP status code.
    pub status: u16,
    /// The body.
    pub body: Value,
}

impl Response {
    fn ok(body: Value) -> Self {
        Self { status: 200, body }
    }

    fn error(status: u16, message: &str) -> Self {
        Self {
            status,
            body: json!({ "error": message }),
        }
    }

    /// The whole HTTP response; without the body for `HEAD`.
    fn to_http(&self, head_only: bool) -> Vec<u8> {
        let reason = match self.status {
            200 => "OK",
            400 => "Bad Request",
            404 => "Not Found",
            405 => "Method Not Allowed",
            431 => "Request Header Fields Too Large",
            _ => "Internal Server Error",
        };
        let body = self.body.to_string();
        let mut out = format!(
            "HTTP/1.1 {} {reason}\r\n\
             Content-Type: application/json; charset=utf-8\r\n\
             Content-Length: {}\r\n\
             Cache-Control: no-cache\r\n\
             X-Content-Type-Options: nosniff\r\n\
             {}Connection: close\r\n\r\n",
            self.status,
            body.len(),
            if self.status == 405 { "Allow: GET, HEAD\r\n" } else { "" },
        )
        .into_bytes();
        if !head_only {
            out.extend_from_slice(body.as_bytes());
        }
        out
    }
}

/// Listens on `addr` for the API.
pub async fn bind(addr: SocketAddr) -> Result<TcpListener, BridgeError> {
    if !addr.ip().is_loopback() {
        tracing::warn!(
            %addr,
            "pool.api_listen is not a loopback address: the statistics API is meant to be \
             published by a web server in front of it",
        );
    }

    let listener = TcpListener::bind(addr).await.map_err(|error| {
        BridgeError::Pool(format!(
            "could not listen for the statistics API on {addr}: {error}. Check pool.api_listen"
        ))
    })?;
    tracing::info!("statistics API on http://{}", listener.local_addr().unwrap_or(addr));

    Ok(listener)
}

/// Answers API requests on `listener` for as long as the bridge runs, from
/// the ledger and the current `work`.
pub async fn serve(listener: TcpListener, pool: Arc<PoolContext>, work: watch::Receiver<Option<Arc<Work>>>) {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));

    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                tracing::warn!(%error, "the statistics API could not accept a connection");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };

        let Ok(permit) = permits.clone().try_acquire_owned() else {
            tracing::debug!("the statistics API is busy, a connection is closed");
            continue;
        };

        let pool = pool.clone();
        let work = work.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(error) = handle(stream, pool, work).await {
                tracing::debug!(%error, "a statistics API connection failed");
            }
        });
    }
}

/// Reads one request from `stream` and answers it.
async fn handle(
    mut stream: TcpStream,
    pool: Arc<PoolContext>,
    work: watch::Receiver<Option<Arc<Work>>>,
) -> std::io::Result<()> {
    let Ok(head) = tokio::time::timeout(TIMEOUT, read_head(&mut stream)).await else {
        return Ok(());
    };

    let (head_only, response) = match parse_request(&head?) {
        Ok((head_only, path)) => {
            let work = work.borrow().clone();
            let answer = tokio::task::spawn_blocking(move || route(&pool, work.as_deref(), &path, unix_now())).await;
            (
                head_only,
                answer.unwrap_or_else(|_| Response::error(500, "internal error")),
            )
        }
        Err(response) => (false, response),
    };

    let written = tokio::time::timeout(TIMEOUT, async {
        stream.write_all(&response.to_http(head_only)).await?;
        stream.shutdown().await
    })
    .await;

    written.unwrap_or(Ok(()))
}

/// The request head: up to the blank line, or [`MAX_REQUEST`] bytes and
/// one more, which [`parse_request`] refuses.
async fn read_head(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];

    while head.len() <= MAX_REQUEST && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(&buffer[..read]);
    }

    Ok(head)
}

/// The method (whether it is `HEAD`) and path of a request head, or the
/// error answer.
pub fn parse_request(head: &[u8]) -> Result<(bool, String), Response> {
    if head.len() > MAX_REQUEST {
        return Err(Response::error(431, "request too large"));
    }

    let bad = || Response::error(400, "bad request");
    let line_end = head.windows(2).position(|w| w == b"\r\n").ok_or_else(bad)?;
    let line = std::str::from_utf8(&head[..line_end]).map_err(|_| bad())?;

    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };

    if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(bad());
    }

    let head_only = match method {
        "GET" => false,
        "HEAD" => true,
        _ => return Err(Response::error(405, "only GET and HEAD")),
    };

    let path = target.split_once('?').map_or(target, |(path, _)| path);

    Ok((head_only, path.to_string()))
}

/// The answer for `path`, from the pool's ledger and the current `work`, at
/// unix time `now`.
pub fn route(pool: &PoolContext, work: Option<&Work>, path: &str, now: u64) -> Response {
    match path {
        "/api/stats" => Response::ok(stats(pool, work, now)),
        "/api/blocks" => Response::ok(json!({
            "blocks": pool.ledger.blocks(BLOCKS).iter().map(block_json).collect::<Vec<_>>(),
        })),
        _ => {
            if let Some(range) = path.strip_prefix("/api/history/") {
                return match HISTORY.iter().find(|(name, _, _)| *name == range) {
                    Some(&(name, span, step)) => Response::ok(history(pool, name, span, step, now)),
                    None => Response::error(404, "not found"),
                };
            }
            match path.strip_prefix("/api/miner/") {
                Some(address) if valid_address(pool, address) => Response::ok(miner(pool, work, address, now)),
                Some(_) => Response::error(400, "invalid address"),
                None => Response::error(404, "not found"),
            }
        }
    }
}

/// Whether `address` is a transparent address of the pool's network.
fn valid_address(pool: &PoolContext, address: &str) -> bool {
    address.len() <= MAX_ADDRESS
        && address.bytes().all(|b| b.is_ascii_alphanumeric())
        && coinbase::address_script(address, pool.network).is_ok()
}

/// A hash rate, rounded to hundredths.
fn rate(hashes_per_sec: f64) -> f64 {
    (hashes_per_sec * 100.0).round() / 100.0
}

/// A sum of difficulties, as a JSON number.
fn big(value: u128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn stats(pool: &PoolContext, work: Option<&Work>, now: u64) -> Value {
    let ledger: &Ledger = &pool.ledger;
    let short = ledger.hashrates(now, PERIODS.0);
    let long = ledger.hashrates(now, PERIODS.1);

    let window = work.map(|work| pool.window(work.network_target));
    let weights = window.map(|window| ledger.window_weights(window)).unwrap_or_default();
    let filled: u128 = weights.iter().map(|weight| weight.weight).sum();
    let (round_work, round_start) = ledger.round();
    let (luck_blocks, luck_effort) = ledger.luck();
    let difficulty = work.map(|work| target_difficulty(work.network_target));

    json!({
        "time": now,
        "pool": {
            "hashrate_10m": rate(short.pool),
            "hashrate_1h": rate(long.pool),
            "miners": short.addresses.len(),
            "workers": short.workers.len(),
            "fee_ppm": pool.config.fee_ppm,
            "min_payout": pool.config.min_payout,
            "max_outputs": pool.config.max_outputs,
            "window_factor_percent": pool.config.window_factor_percent,
            "blocks": ledger.block_counts(),
            "luck": { "blocks": luck_blocks, "effort_percent": luck_effort.map(|e| (e * 10.0).round() / 10.0) },
        },
        "round": {
            "start": round_start,
            "work": big(round_work),
            "effort_percent": difficulty
                .filter(|d| *d > 0)
                .map(|d| (round_work as f64 * 1000.0 / d as f64).round() / 10.0),
        },
        "network": work.map(|work| json!({
            "height": work.template.height,
            "difficulty": difficulty,
            "hashrate": difficulty.map(|d| rate(d as f64 / BLOCK_SECS as f64)),
            "block_secs": BLOCK_SECS,
            "algorithm": work.algorithm.name(),
        })),
        "window": {
            "size": window.map(big),
            "filled": big(filled),
            "miners": weights.iter().filter(|weight| weight.weight > 0).count(),
        },
        "last_block": ledger.blocks(1).first().map(block_json),
        "template": work.map(template_json),
    })
}

/// What the current template pays: `split` is false when it goes out as the
/// node made it (the split failed or the node refused it).
fn template_json(work: &Work) -> Value {
    match &work.distribution {
        Some(distribution) => json!({
            "height": work.template.height,
            "split": true,
            "reward": distribution.reward,
            "fee": distribution.fee,
            "paid": distribution
                .paid
                .iter()
                .map(|(address, amount)| json!({ "address": address, "amount": amount }))
                .collect::<Vec<_>>(),
            "held": distribution.credits_after.values().filter(|credit| **credit > 0).count(),
        }),
        None => json!({ "height": work.template.height, "split": false }),
    }
}

fn block_json(block: &BlockRecord) -> Value {
    json!({
        "height": block.height,
        "hash": block.hash,
        "time": block.time,
        "finder": block.finder,
        "reward": block.reward,
        "fee": block.fee,
        "status": block.status,
        "confirmations": block.confirmations,
        "miners": block.paid.len(),
        "effort_percent": block.effort_percent().map(|e| (e * 10.0).round() / 10.0),
    })
}

/// The pool's hash rate history over `span` seconds, in points `step` wide:
/// `[time, pool hash rate, network hash rate or null, miners, workers]`.
fn history(pool: &PoolContext, name: &str, span: u64, step: u64, now: u64) -> Value {
    let since = now.saturating_sub(span) / step * step;
    let points: Vec<Value> = pool
        .ledger
        .history(since, step)
        .into_iter()
        .map(|point| {
            json!([
                point.time,
                rate(point.hashrate),
                point.network_difficulty.map(|d| rate(d / BLOCK_SECS as f64)),
                point.miners,
                point.workers,
            ])
        })
        .collect();
    json!({ "range": name, "step": step, "from": since, "to": now, "points": points })
}

fn miner(pool: &PoolContext, work: Option<&Work>, address: &str, now: u64) -> Value {
    let ledger: &Ledger = &pool.ledger;
    let short = ledger.hashrates(now, PERIODS.0);
    let long = ledger.hashrates(now, PERIODS.1);

    let workers: Vec<Value> = ledger
        .last_shares(address, now)
        .into_iter()
        .map(|(name, last_share)| {
            let key = (address.to_string(), name);
            let hashrate = |rates: &super::ledger::Hashrates| rates.workers.get(&key).map_or(0.0, |w| rate(w.0));
            json!({
                "name": key.1,
                "hashrate_10m": hashrate(&short),
                "hashrate_1h": hashrate(&long),
                "last_share": last_share,
            })
        })
        .collect();

    let window = work.map(|work| pool.window(work.network_target));
    let weights = window.map(|window| ledger.window_weights(window)).unwrap_or_default();
    let total: u128 = weights.iter().map(|weight| weight.weight).sum();
    let weight = weights
        .iter()
        .find(|weight| weight.address == address)
        .map_or(0, |weight| weight.weight);
    let percent = if total == 0 {
        0.0
    } else {
        (weight as f64 * 100.0 / total as f64 * 1000.0).round() / 1000.0
    };

    let next_block: i64 = work
        .and_then(|work| work.distribution.as_ref())
        .map(|distribution| {
            distribution
                .paid
                .iter()
                .filter(|(paid, _)| paid == address)
                .map(|(_, amount)| amount)
                .sum()
        })
        .unwrap_or(0);

    json!({
        "address": address,
        "time": now,
        "hashrate_10m": rate(short.addresses.get(address).copied().unwrap_or(0.0)),
        "hashrate_1h": rate(long.addresses.get(address).copied().unwrap_or(0.0)),
        "workers": workers,
        "window": { "weight": big(weight), "percent": percent },
        "credit": ledger.credit(address),
        "next_block": next_block,
        "paid": ledger.payout_sums(address),
        "payouts": ledger.payouts(address, PAYOUTS),
        "history": {
            "step": MINER_HISTORY.1,
            "points": ledger
                .address_history(address, now, MINER_HISTORY.0, MINER_HISTORY.1)
                .into_iter()
                .map(|(time, hashrate)| json!([time, rate(hashrate)]))
                .collect::<Vec<_>>(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::{Network, PoolConfig};
    use crate::job::u256::U256;
    use crate::pool::ledger::{ShareRecord, Verdict, CONFIRMED};
    use crate::pool::payout::Distribution;
    use crate::pool::test_address;
    use crate::stratum::messages::Algorithm;

    fn pool() -> Arc<PoolContext> {
        let config = PoolConfig {
            enabled: true,
            fee_address: Some(test_address(Network::Testnet, 9)),
            ..PoolConfig::default()
        };
        Arc::new(PoolContext::new(
            Arc::new(Ledger::in_memory().unwrap()),
            Network::Testnet,
            config,
        ))
    }

    /// Work at height of the fixture, network difficulty 1000, paying `a`.
    fn work(a: &str) -> Work {
        let mut distribution = Distribution {
            reward: 1_000_000,
            fee: 10_000,
            paid: vec![(a.to_string(), 990_000)],
            ..Distribution::default()
        };
        distribution.credits_after.insert("other".into(), 5);
        let network_target = U256::MAX / U256::from(1000u64);

        Work {
            template: Arc::new(crate::pool::test_template(&[(1_000_000, vec![0x51])])),
            seed_hash: [0; 32],
            network_target,
            share_target: network_target,
            generation: 1,
            algorithm: Algorithm::V2,
            distribution: Some(Arc::new(distribution)),
        }
    }

    fn share(time: u64, address: &str, worker: &str, difficulty: u64) -> ShareRecord {
        ShareRecord {
            time,
            address: address.to_string(),
            worker: worker.to_string(),
            difficulty,
        }
    }

    #[test]
    fn requests_are_read_and_refused() {
        assert_eq!(
            parse_request(b"GET /api/stats?x=1 HTTP/1.1\r\nHost: a\r\n\r\n"),
            Ok((false, "/api/stats".to_string()))
        );
        assert_eq!(
            parse_request(b"HEAD /api/blocks HTTP/1.0\r\n\r\n"),
            Ok((true, "/api/blocks".to_string()))
        );
        assert_eq!(parse_request(b"POST /api/stats HTTP/1.1\r\n\r\n").unwrap_err().status, 405);
        assert_eq!(parse_request(b"GET /api/stats\r\n\r\n").unwrap_err().status, 400);
        assert_eq!(parse_request(b"GET api HTTP/1.1\r\n\r\n").unwrap_err().status, 400);
        assert_eq!(parse_request(b"GET /a HTTP/2\r\n\r\n").unwrap_err().status, 400);
        assert_eq!(parse_request(b"GET /a HTTP/1.1").unwrap_err().status, 400);
        assert_eq!(parse_request(b"\xff\xfe / HTTP/1.1\r\n\r\n").unwrap_err().status, 400);
        assert_eq!(parse_request(&[b'a'; MAX_REQUEST + 1]).unwrap_err().status, 431);
    }

    #[test]
    fn stats_show_the_pool_the_window_and_the_template() {
        let pool = pool();
        let a = test_address(Network::Testnet, 1);
        let b = test_address(Network::Testnet, 2);
        let now = 100_000;
        pool.ledger.record_share(share(now - 4000, &a, "old", 600), b"sa");
        pool.ledger.record_share(share(now - 1200, &a, "rig", 1800), b"sa");
        pool.ledger.record_share(share(now - 60, &a, "rig", 600), b"sa");
        pool.ledger.record_share(share(now - 30, &b, "default", 1200), b"sb");

        let work = work(&a);
        let response = route(&pool, Some(&work), "/api/stats", now);
        assert_eq!(response.status, 200);
        let body = response.body;

        assert_eq!(body["pool"]["hashrate_10m"], json!(3.0));
        assert_eq!(body["pool"]["hashrate_1h"], json!(1.0));
        assert_eq!(body["pool"]["miners"], json!(2));
        assert_eq!(body["pool"]["workers"], json!(2));
        assert_eq!(body["pool"]["fee_ppm"], json!(10_000));
        assert_eq!(body["network"]["difficulty"], json!(1000));
        assert_eq!(body["network"]["algorithm"], json!("rx/zecnero2"));
        assert_eq!(body["network"]["height"], json!(work.template.height));
        // The window is 200 % of 1000: the newest 2000, which the three
        // newest shares fill.
        assert_eq!(body["window"]["size"], json!(2000));
        assert_eq!(body["window"]["filled"], json!(3600));
        assert_eq!(body["window"]["miners"], json!(2));
        assert_eq!(body["last_block"], Value::Null);
        assert_eq!(body["template"]["split"], json!(true));
        assert_eq!(body["template"]["paid"][0]["amount"], json!(990_000));
        assert_eq!(body["template"]["held"], json!(1));

        // Without work there is no network and no template yet.
        let body = route(&pool, None, "/api/stats", now).body;
        assert_eq!(body["network"], Value::Null);
        assert_eq!(body["template"], Value::Null);
        assert_eq!(body["window"]["size"], Value::Null);
    }

    #[test]
    fn a_miner_sees_its_workers_share_credit_and_payouts() {
        let pool = pool();
        let a = test_address(Network::Testnet, 1);
        let b = test_address(Network::Testnet, 2);
        let now = 100_000;
        pool.ledger.record_share(share(now - 60, &a, "rig", 600), b"sa");
        pool.ledger.record_share(share(now - 30, &a, "laptop", 600), b"sa");
        pool.ledger.record_share(share(now - 20, &b, "default", 400), b"sb");

        let mut paid = Distribution {
            reward: 1000,
            fee: 10,
            paid: vec![(a.clone(), 700), (b.clone(), 290)],
            ..Distribution::default()
        };
        paid.credits_after.insert(a.clone(), 3);
        pool.ledger.record_block(40, &"ab".repeat(32), now - 500, &format!("{a}.rig"), &paid);
        pool.ledger.update_block(
            &"ab".repeat(32),
            Verdict {
                status: CONFIRMED,
                confirmations: 4,
                settled: false,
            },
        );

        let body = route(&pool, Some(&work(&a)), &format!("/api/miner/{a}"), now).body;
        assert_eq!(body["address"], json!(a));
        assert_eq!(body["hashrate_10m"], json!(2.0));
        let workers: Vec<_> = body["workers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| (w["name"].as_str().unwrap(), w["last_share"].as_u64().unwrap()))
            .collect();
        assert_eq!(workers, vec![("laptop", now - 30), ("rig", now - 60)]);
        assert_eq!(body["window"]["weight"], json!(1200));
        assert_eq!(body["window"]["percent"], json!(75.0));
        assert_eq!(body["credit"], json!(3));
        assert_eq!(body["next_block"], json!(990_000));
        assert_eq!(body["paid"], json!({ "confirmed": 700 }));
        assert_eq!(body["payouts"][0]["amount"], json!(700));
        assert_eq!(body["payouts"][0]["height"], json!(40));
        assert_eq!(body["payouts"][0]["confirmations"], json!(4));

        // An address no one used is valid and empty.
        let c = test_address(Network::Testnet, 3);
        let body = route(&pool, Some(&work(&a)), &format!("/api/miner/{c}"), now).body;
        assert_eq!(body["workers"], json!([]));
        assert_eq!(body["payouts"], json!([]));
        assert_eq!(body["next_block"], json!(0));

        let blocks = route(&pool, None, "/api/blocks", now).body;
        assert_eq!(blocks["blocks"][0]["miners"], json!(2));
        assert_eq!(blocks["blocks"][0]["status"], json!("confirmed"));
        assert!(blocks["blocks"][0].get("paid").is_none());
    }

    #[test]
    fn bad_addresses_and_paths_are_refused() {
        let pool = pool();
        let mainnet = test_address(Network::Mainnet, 1);
        for path in [
            format!("/api/miner/{mainnet}"),
            "/api/miner/".to_string(),
            "/api/miner/../stats".to_string(),
            format!("/api/miner/{}", "N".repeat(100)),
        ] {
            assert_eq!(route(&pool, None, &path, 0).status, 400, "{path}");
        }
        assert_eq!(route(&pool, None, "/api/nothing", 0).status, 404);
        assert_eq!(route(&pool, None, "/", 0).status, 404);
    }

    async fn get(addr: SocketAddr, request: &[u8]) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }

    #[tokio::test]
    async fn the_api_answers_over_http() {
        let pool = pool();
        let a = test_address(Network::Testnet, 1);
        let (_work_tx, work_rx) = watch::channel(Some(Arc::new(work(&a))));
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, pool, work_rx));

        let answer = get(addr, b"GET /api/stats HTTP/1.1\r\nHost: x\r\n\r\n").await;
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(head.contains("Content-Type: application/json"), "{head}");
        assert!(head.contains(&format!("Content-Length: {}", body.len())), "{head}");
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["network"]["difficulty"], json!(1000));

        let answer = get(addr, b"HEAD /api/blocks HTTP/1.1\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
        assert!(answer.ends_with("\r\n\r\n"), "{answer}");

        let answer = get(addr, b"DELETE /api/stats HTTP/1.1\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 405"), "{answer}");
        assert!(answer.contains("Allow: GET, HEAD"), "{answer}");

        let answer = get(addr, b"GET /api/miner/xyz HTTP/1.1\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
        assert!(answer.ends_with(r#"{"error":"invalid address"}"#), "{answer}");

        // A head that never ends is cut off at the limit.
        let mut huge = b"GET /api/stats HTTP/1.1\r\nX: ".to_vec();
        huge.extend(std::iter::repeat_n(b'a', MAX_REQUEST));
        let answer = get(addr, &huge).await;
        assert!(answer.starts_with("HTTP/1.1 431"), "{answer}");
    }

    #[test]
    fn the_history_and_the_round_are_served() {
        let pool = pool();
        let now = 100_000;
        let a = test_address(Network::Testnet, 1);
        pool.ledger.record_share(share(now - 2000, &a, "rig", 60_000), &[0x51]);
        pool.ledger.sample_history(now, Some(750));

        let body = route(&pool, None, "/api/history/24h", now).body;
        assert_eq!(body["step"], json!(600));
        let points = body["points"].as_array().unwrap();
        assert!(!points.is_empty());
        let last = points.last().unwrap();
        assert_eq!(last[2], json!(10.0), "750 / 75 s");
        assert!(points.iter().any(|p| p[1] == json!(100.0)), "{points:?}");
        for range in ["7d", "30d"] {
            assert_eq!(route(&pool, None, &format!("/api/history/{range}"), now).status, 200);
        }
        assert_eq!(route(&pool, None, "/api/history/1y", now).status, 404);
        assert_eq!(route(&pool, None, "/api/history/", now).status, 404);

        let stats = route(&pool, None, "/api/stats", now).body;
        assert_eq!(stats["round"]["work"], json!(60_000));
        assert_eq!(stats["round"]["effort_percent"], Value::Null, "no work, no difficulty");
        assert_eq!(stats["pool"]["luck"]["blocks"], json!(0));

        let miner = route(&pool, None, &format!("/api/miner/{a}"), now).body;
        let history = miner["history"]["points"].as_array().unwrap();
        assert_eq!(history.len(), 48);
        let total: f64 = history.iter().map(|p| p[1].as_f64().unwrap()).sum();
        assert!((total - 60_000.0 / 1800.0).abs() < 0.01, "{total}");
    }
}
