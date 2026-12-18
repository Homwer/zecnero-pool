//! Tests for the work the bridge builds from a node's template.

use super::*;

use crate::config::NodeConfig;
use crate::job::header::tests::template;
use crate::node::template::SeedHash;

/// The seed height of the fixture's block, 4161 (specification section 5.4.2).
const FIXTURE_SEED_HEIGHT: u32 = 4096;

/// The genesis block's hash, which is the RandomX key of every block of the
/// first epoch. It is deliberately not zeros: the all-zero key of
/// specification section 5.4.2 is the genesis block's own and no other's.
const GENESIS_KEY: [u8; 32] = [0x6a; 32];

/// The hash of the block at height 2048, the key of the second epoch.
const SECOND_EPOCH_KEY: [u8; 32] = [0x20; 32];

/// The hash of the block at height 4096, the key of the third epoch.
const THIRD_EPOCH_KEY: [u8; 32] = [0x40; 32];

/// A client for a node that is not listening.
///
/// Most of these tests are answered from the cache or refused before any
/// request; the ones that do reach for the node are testing what happens when
/// it cannot be reached.
fn unused_node() -> NodeClient {
    NodeClient::new(&NodeConfig {
        // Port 1: nothing serves it, and a refused connection is immediate.
        rpc_url: "http://127.0.0.1:1".to_string(),
        rpc_user: Some("zecnero".to_string()),
        rpc_password: Some("test".to_string()),
        timeout_secs: 5,
        ..NodeConfig::default()
    })
    .expect("a user and a password are credentials")
}

#[tokio::test]
async fn a_node_seed_height_that_disagrees_refuses_the_template() {
    let mut template = template();
    template.seed_hash = Some(SeedHash([0xab; 32]));
    template.seed_height = Some(2048);

    let error = seed_hash(&unused_node(), &template, &mut HashMap::new())
        .await
        .expect_err("a key from the wrong epoch mines blocks that never land");

    assert!(
        matches!(
            error,
            BridgeError::SeedHeightMismatch {
                block: 4161,
                node: 2048,
                bridge: FIXTURE_SEED_HEIGHT,
            }
        ),
        "{error}",
    );

    // Both heights are in the message, or the operator cannot tell which side
    // is wrong.
    let message = error.to_string();
    assert!(
        message.contains("2048") && message.contains("4096"),
        "{message}"
    );
}

#[tokio::test]
async fn a_node_seed_height_that_agrees_gives_the_node_s_key() {
    let mut template = template();
    template.seed_hash = Some(SeedHash([0xab; 32]));
    template.seed_height = Some(FIXTURE_SEED_HEIGHT);

    // The chain agrees that this is the hash of the block at the seed height.
    let mut seeds = HashMap::from([(FIXTURE_SEED_HEIGHT, [0xab; 32])]);

    let key = seed_hash(&unused_node(), &template, &mut seeds)
        .await
        .unwrap();

    assert_eq!(key, [0xab; 32]);
}

#[tokio::test]
async fn a_key_that_is_not_the_seed_block_s_hash_refuses_the_template() {
    let mut template = template();
    template.seed_hash = Some(SeedHash([0xab; 32]));

    // What `getblockhash` said the block at this seed height hashes to. A key
    // is fixed for its whole epoch, so the two cannot both be right.
    let mut seeds = HashMap::from([(FIXTURE_SEED_HEIGHT, [0x11; 32])]);

    let error = seed_hash(&unused_node(), &template, &mut seeds)
        .await
        .expect_err("the node's key is not the seed block's hash");

    assert!(
        matches!(
            error,
            BridgeError::SeedHashMismatch {
                height: FIXTURE_SEED_HEIGHT,
                ..
            }
        ),
        "{error}",
    );

    // Both keys are in the message, or the operator cannot see which is which.
    let message = error.to_string();
    assert!(
        message.contains(&hex::encode([0xab; 32])) && message.contains(&hex::encode([0x11; 32])),
        "{message}",
    );
}

#[tokio::test]
async fn a_key_that_cannot_be_checked_is_used_unchecked() {
    let mut template = template();
    template.seed_hash = Some(SeedHash([0xab; 32]));
    template.seed_height = Some(FIXTURE_SEED_HEIGHT);

    // Nothing cached and no node to ask: the bridge warns and mines on, which
    // is the policy a `getblockhash` outage is meant to get.
    let mut seeds = HashMap::new();

    let key = seed_hash(&unused_node(), &template, &mut seeds)
        .await
        .expect("a check that cannot be made does not stop the bridge");

    assert_eq!(key, [0xab; 32]);

    // The unchecked key is not cached, so the next template checks again.
    assert_eq!(seeds.get(&FIXTURE_SEED_HEIGHT), None);
}

// Key selection, one test per height of the table of specification section
// 5.4.2. Height 0 is not among them: the all-zero key belongs to the genesis
// block alone, which the node produces and the bridge never mines
// (`docs/plans/bridge-node-contract.md` section 3), so
// the bridge has no branch that selects it and none is invented here to be
// tested. That `s(0) = 0` is asserted in `node::template::tests`.

/// The keys of the three epochs a test height can fall in, as the bridge
/// caches them by seed height.
fn cached_keys() -> HashMap<u32, [u8; 32]> {
    HashMap::from([
        (0, GENESIS_KEY),
        (2048, SECOND_EPOCH_KEY),
        (4096, THIRD_EPOCH_KEY),
    ])
}

/// The key the bridge selects for a block, out of a cache that holds a
/// different key for every seed height it could pick.
async fn selected_key(height: u32) -> [u8; 32] {
    let mut template = template();
    template.height = height;

    seed_hash(&unused_node(), &template, &mut cached_keys())
        .await
        .expect("the fixture carries no seed fields of its own")
}

#[tokio::test]
async fn block_1_keys_on_the_genesis_block_hash_and_not_on_zeros() {
    let key = selected_key(1).await;

    assert_eq!(key, GENESIS_KEY);
    assert_ne!(key, [0u8; 32]);
}

#[tokio::test]
async fn block_2112_keys_on_the_genesis_block_hash_and_not_on_zeros() {
    // The last block of the first epoch, and the one the vector generator of
    // `docs/plans/vectors.md` section 4 has had wrong.
    let key = selected_key(2112).await;

    assert_eq!(key, GENESIS_KEY);
    assert_ne!(key, [0u8; 32]);
}

#[tokio::test]
async fn block_2113_keys_on_the_block_at_height_2048() {
    assert_eq!(selected_key(2113).await, SECOND_EPOCH_KEY);
}

#[tokio::test]
async fn block_4160_keys_on_the_block_at_height_2048() {
    assert_eq!(selected_key(4160).await, SECOND_EPOCH_KEY);
}

#[tokio::test]
async fn block_4161_keys_on_the_block_at_height_4096() {
    assert_eq!(selected_key(4161).await, THIRD_EPOCH_KEY);
}

/// A pool whose ledger holds one share of `tag`'s, refreshing every second.
fn refreshing_pool() -> Arc<pool::session::PoolContext> {
    use crate::config::PoolConfig;
    use crate::pool::ledger::{Ledger, ShareRecord};
    use crate::pool::test_address;

    let ledger = Arc::new(Ledger::in_memory().unwrap());
    let address = test_address(Network::Mainnet, 2);
    let script = pool::coinbase::address_script(&address, Network::Mainnet).unwrap();
    ledger.record_share(
        ShareRecord {
            time: 1000,
            address,
            worker: "w".into(),
            difficulty: 1000,
        },
        &script,
    );

    Arc::new(pool::session::PoolContext::new(
        ledger,
        Network::Mainnet,
        PoolConfig {
            enabled: true,
            fee_address: Some(test_address(Network::Mainnet, 1)),
            refresh_secs: 1,
            ..PoolConfig::default()
        },
    ))
}

/// The pool test template: a founder output and the miner reward to the fee
/// address of [`refreshing_pool`], without a `seedhash`, extending `tip`.
fn pool_template_json(tip: u8) -> serde_json::Value {
    let fee = pool::coinbase::address_script(&pool::test_address(Network::Mainnet, 1), Network::Mainnet).unwrap();
    let mut template = pool::test_template(&[(18_750_000, vec![0x51]), (606_250_000, fee)]);
    template.seed_hash = None;
    template.seed_height = None;
    template.long_poll_id = Some("lp".to_string());
    template.previous_block_hash = crate::node::template::Hash32::from_internal_order([tip; 32]);

    serde_json::to_value(template).unwrap()
}

/// Runs the template task against a node that never answers a long poll and
/// answers every other template request with a template on the tip
/// `tip(n)` for the n-th request, and returns the work it sends.
async fn refreshing_task(
    tip: impl Fn(usize) -> u8 + Send + Sync + 'static,
) -> (watch::Receiver<Option<Arc<Work>>>, Arc<Mutex<JobStore>>) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let served = AtomicUsize::new(0);
    let (node, _) = pool::test_node::start(move |method, params| match method {
        "getblocktemplate" if params[0]["mode"] == "proposal" => Ok(serde_json::Value::Null),
        "getblocktemplate" if params[0].get("longpollid").is_some() => {
            Err(serde_json::json!(pool::test_node::HANG))
        }
        "getblocktemplate" => Ok(pool_template_json(tip(served.fetch_add(1, Ordering::SeqCst)))),
        "getblockhash" => Ok(serde_json::json!("20".repeat(32))),
        other => panic!("unexpected call {other}"),
    })
    .await;

    let store = Arc::new(Mutex::new(JobStore::new(100, 10)));
    let (work_tx, work_rx) = watch::channel(None);

    tokio::spawn(template_task(
        Arc::new(node),
        Network::Mainnet,
        MiningConfig {
            long_poll: true,
            poll_interval_secs: 3600,
            retry_interval_secs: 1,
        },
        StratumConfig::default(),
        work_tx,
        store.clone(),
        Verifier::start().unwrap(),
        Some(refreshing_pool()),
    ));

    (work_rx, store)
}

/// Waits for work of `generation`.
async fn work_of(work: &mut watch::Receiver<Option<Arc<Work>>>, generation: u64) -> Arc<Work> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(current) = work.borrow_and_update().clone() {
                if current.generation >= generation {
                    return current;
                }
            }
            work.changed().await.unwrap();
        }
    })
    .await
    .expect("the template task sends the work in time")
}

/// Issues a job of `work` to `owner`.
fn issue(store: &Mutex<JobStore>, owner: &str, work: &Arc<Work>) {
    let prefix = HeaderPrefix::new(&work.template, [0u8; EXTRA_NONCE_LEN]).unwrap();
    store.lock().unwrap().insert(owner, work.clone(), prefix);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pool_refresh_rebuilds_the_split_and_keeps_old_jobs() {
    let (mut work, store) = refreshing_task(|_| 1).await;

    let first = work_of(&mut work, 1).await;
    assert!(first.distribution.is_some(), "the first work is split");
    issue(&store, "miner", &first);

    // The long poll never ends, so the next work is the refresh.
    let second = work_of(&mut work, 2).await;
    assert!(second.distribution.is_some());
    assert_eq!(store.lock().unwrap().held_by("miner"), 1, "the old job is still good");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_on_a_new_tip_retires_old_jobs() {
    let (mut work, store) = refreshing_task(|served| if served == 0 { 1 } else { 2 }).await;

    let first = work_of(&mut work, 1).await;
    issue(&store, "miner", &first);

    work_of(&mut work, 2).await;
    assert_eq!(store.lock().unwrap().held_by("miner"), 0, "a new tip retires the old job");
}
