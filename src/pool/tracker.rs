//! Following the pool's blocks after they are found: confirmed while they
//! stay in the node's chain, mature after [`MATURITY`] confirmations, and
//! orphaned (with their credit changes taken back) once another block holds
//! their height [`ORPHAN_DEPTH`] deep. An orphan whose hash is back at its
//! height before it would have matured is confirmed again, with its credit
//! changes made again. Also forgets shares the statistics and the window no
//! longer need.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::job::Work;
use crate::node::{NodeClient, NodeError};

use super::ledger::{Ledger, Verdict, CONFIRMED, MATURE, MATURITY, ORPHANED, PENDING};
use super::session::{unix_now, PoolContext};

/// How often the tracker looks at the chain.
pub const INTERVAL: Duration = Duration::from_secs(60);

/// How many blocks deep another block must hold a found block's height (the
/// other block and those on top of it) before the found block is orphaned.
/// Until then the found block is pending: a short fork may still go its way.
pub const ORPHAN_DEPTH: u32 = 10;

/// A found block's verdict, from the hash the chain has at its height
/// (`chain`), the chain's height (`tip`) and whether the block is orphaned
/// already.
///
/// An orphan stays one while another block holds its height, even if the
/// chain got shorter. It is settled once the chain is as long as it would
/// have needed to mature: a later return would no longer be followed.
pub fn judge(height: u32, ours: &str, chain: &str, tip: u32, orphaned: bool) -> Verdict {
    let depth = tip.saturating_sub(height).saturating_add(1);

    if ours.eq_ignore_ascii_case(chain) {
        return if depth >= MATURITY {
            Verdict {
                status: MATURE,
                confirmations: depth,
                settled: true,
            }
        } else {
            Verdict {
                status: CONFIRMED,
                confirmations: depth,
                settled: false,
            }
        };
    }

    if orphaned || depth >= ORPHAN_DEPTH {
        Verdict {
            status: ORPHANED,
            confirmations: 0,
            settled: depth >= MATURITY,
        }
    } else {
        Verdict {
            status: PENDING,
            confirmations: 0,
            settled: false,
        }
    }
}

/// Checks every open block against the node's chain once.
///
/// A block above the node's tip waits: the chain it was on may still be the
/// longer one once the node has caught up.
pub async fn check(node: &NodeClient, ledger: &Arc<Ledger>) -> Result<(), NodeError> {
    let open = {
        let ledger = ledger.clone();
        tokio::task::spawn_blocking(move || ledger.open_blocks())
            .await
            .unwrap_or_default()
    };

    if open.is_empty() {
        return Ok(());
    }

    let tip = node.blockchain_info().await?.blocks;

    for block in open {
        if block.height > tip {
            continue;
        }

        let height = block.height;
        let hash = block.hash;
        let chain = node.block_hash(height).await?.display_hex();
        let verdict = judge(height, &hash, &chain, tip, block.status == ORPHANED);

        if verdict.status != block.status {
            match (block.status.as_str(), verdict.status) {
                (_, ORPHANED) => tracing::warn!(
                    height,
                    block = %hash,
                    chain = %chain,
                    "a pool block is orphaned: its credit changes are taken back",
                ),
                (ORPHANED, _) => tracing::warn!(
                    height,
                    block = %hash,
                    confirmations = verdict.confirmations,
                    "an orphaned pool block is back in the chain: its credit changes are made again",
                ),
                (_, PENDING) => tracing::warn!(
                    height,
                    block = %hash,
                    chain = %chain,
                    "another block holds a pool block's height: waiting for {ORPHAN_DEPTH} blocks before orphaning it",
                ),
                (_, MATURE) => tracing::info!(
                    height,
                    block = %hash,
                    confirmations = verdict.confirmations,
                    "a pool block is mature"
                ),
                _ => {}
            }
        }

        let ledger = ledger.clone();
        let updated = tokio::task::spawn_blocking(move || ledger.update_block(&hash, verdict)).await;

        if let Err(error) = updated {
            tracing::error!(%error, height, "could not update a pool block");
        }
    }

    Ok(())
}

/// Checks the pool's blocks, prunes its shares and adds to its hash rate
/// history every [`INTERVAL`], for as
/// long as the bridge runs. The window kept is the one of the current work.
pub async fn run(node: Arc<NodeClient>, pool: Arc<PoolContext>, work: watch::Receiver<Option<Arc<Work>>>) {
    let mut ticks = tokio::time::interval(INTERVAL);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        ticks.tick().await;

        if let Err(error) = check(&node, &pool.ledger).await {
            tracing::warn!(%error, "could not check the pool's blocks against the chain, trying again later");
        }

        let (window, difficulty) = {
            let work = work.borrow();
            let work = work.as_ref();
            (
                work.map(|work| pool.window(work.network_target)),
                work.map(|work| super::vardiff::target_difficulty(work.network_target)),
            )
        };

        if let Some(window) = window {
            let ledger = pool.ledger.clone();
            let _ = tokio::task::spawn_blocking(move || ledger.prune(unix_now(), window)).await;
        }

        let ledger = pool.ledger.clone();
        let _ = tokio::task::spawn_blocking(move || ledger.sample_history(unix_now(), difficulty)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;

    use serde_json::json;

    use crate::pool::payout::Distribution;
    use crate::pool::test_node;

    fn verdict(status: &'static str, confirmations: u32, settled: bool) -> Verdict {
        Verdict {
            status,
            confirmations,
            settled,
        }
    }

    #[test]
    fn a_block_is_confirmed_until_it_matures() {
        assert_eq!(judge(10, "ab", "AB", 10, false), verdict(CONFIRMED, 1, false));
        assert_eq!(judge(10, "ab", "ab", 108, false), verdict(CONFIRMED, 99, false));
        assert_eq!(judge(10, "ab", "ab", 109, false), verdict(MATURE, 100, true));
    }

    #[test]
    fn a_block_is_orphaned_once_another_is_ten_deep_at_its_height() {
        // Another block at 10, and the chain up to 18: 9 deep, still pending.
        assert_eq!(judge(10, "ab", "cd", 10, false), verdict(PENDING, 0, false));
        assert_eq!(judge(10, "ab", "cd", 18, false), verdict(PENDING, 0, false));
        assert_eq!(judge(10, "ab", "cd", 19, false), verdict(ORPHANED, 0, false));

        // An orphan stays one, even if the node's chain is shorter again, and
        // is settled once it could no longer have matured.
        assert_eq!(judge(10, "ab", "cd", 12, true), verdict(ORPHANED, 0, false));
        assert_eq!(judge(10, "ab", "cd", 108, true), verdict(ORPHANED, 0, false));
        assert_eq!(judge(10, "ab", "cd", 109, true), verdict(ORPHANED, 0, true));

        // Its hash back at its height: confirmed (or mature) again.
        assert_eq!(judge(10, "ab", "ab", 30, true), verdict(CONFIRMED, 21, false));
        assert_eq!(judge(10, "ab", "ab", 109, true), verdict(MATURE, 100, true));
    }

    fn hash(byte: u8) -> String {
        hex::encode([byte; 32])
    }

    fn status(ledger: &Ledger, height: u32) -> (String, u32) {
        let block = ledger.blocks(10).into_iter().find(|b| b.height == height).unwrap();
        (block.status, block.confirmations)
    }

    /// A node whose chain is `chain`: its tip, and the heights whose block is
    /// not the pool's.
    async fn node(chain: Arc<Mutex<(u32, Vec<u32>)>>) -> (NodeClient, test_node::Calls) {
        test_node::start(move |method, params| {
            let (tip, replaced) = chain.lock().unwrap().clone();
            match method {
                "getblockchaininfo" => Ok(json!({ "chain": "main", "blocks": tip })),
                "getblockhash" => {
                    let height = params[0].as_u64().unwrap() as u32;
                    let byte = if replaced.contains(&height) { 0xee } else { height as u8 };
                    Ok(json!(hash(byte)))
                }
                other => panic!("unexpected call {other}"),
            }
        })
        .await
    }

    #[tokio::test]
    async fn open_blocks_are_followed_and_an_orphan_gives_its_credits_back() {
        let ledger = Arc::new(Ledger::in_memory().unwrap());
        let mut d = Distribution::default();
        d.credits_after.insert("a".into(), 70);
        ledger.record_block(5, &hash(5), 1, "a.w", &Distribution::default());
        ledger.record_block(100, &hash(100), 2, "a.w", &d);
        ledger.record_block(103, &hash(103), 3, "a.w", &Distribution::default());
        ledger.record_block(120, &hash(120), 4, "a.w", &Distribution::default());
        assert_eq!(ledger.credit("a"), 70);

        // The chain is at 104: block 100 was replaced, but only 5 deep, and
        // 120 is above the tip.
        let chain = Arc::new(Mutex::new((104, vec![100])));
        let (node, calls) = node(chain.clone()).await;

        check(&node, &ledger).await.unwrap();
        assert_eq!(status(&ledger, 5), (MATURE.to_string(), 100));
        assert_eq!(status(&ledger, 100), (PENDING.to_string(), 0));
        assert_eq!(status(&ledger, 103), (CONFIRMED.to_string(), 2));
        assert_eq!(status(&ledger, 120), (PENDING.to_string(), 0));
        assert_eq!(ledger.credit("a"), 70);
        assert!(!test_node::calls_of(&calls, "getblockhash").contains(&json!([120])));

        // At 109 the other block at 100 is 10 deep: orphaned, credit back.
        chain.lock().unwrap().0 = 109;
        check(&node, &ledger).await.unwrap();
        assert_eq!(status(&ledger, 100), (ORPHANED.to_string(), 0));
        assert_eq!(ledger.credit("a"), 70 - 70);

        // Mature blocks are not asked about again, orphans still are.
        calls.lock().unwrap().clear();
        check(&node, &ledger).await.unwrap();
        let asked = test_node::calls_of(&calls, "getblockhash");
        assert_eq!(asked, vec![json!([100]), json!([103])]);
    }

    #[tokio::test]
    async fn an_orphan_back_in_the_chain_before_maturity_is_confirmed_again() {
        let ledger = Arc::new(Ledger::in_memory().unwrap());
        let mut d = Distribution::default();
        d.credits_before.insert("a".into(), 30);
        d.credits_after.insert("a".into(), 0);
        d.credits_after.insert("b".into(), 25);
        ledger.record_block(50, &hash(50), 1, "a.w", &d);
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-30, 25));

        let chain = Arc::new(Mutex::new((70, vec![50])));
        let (node, _) = node(chain.clone()).await;
        check(&node, &ledger).await.unwrap();
        assert_eq!(status(&ledger, 50), (ORPHANED.to_string(), 0));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (0, 0));

        // The chain goes back to the pool's block.
        *chain.lock().unwrap() = (80, vec![]);
        check(&node, &ledger).await.unwrap();
        assert_eq!(status(&ledger, 50), (CONFIRMED.to_string(), 31));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-30, 25));

        // And on to maturity, with the credits as they are.
        chain.lock().unwrap().0 = 149;
        check(&node, &ledger).await.unwrap();
        assert_eq!(status(&ledger, 50), (MATURE.to_string(), 100));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-30, 25));
        assert!(ledger.open_blocks().is_empty());
    }

    #[tokio::test]
    async fn an_orphan_is_given_up_once_it_could_no_longer_have_matured() {
        let ledger = Arc::new(Ledger::in_memory().unwrap());
        let mut d = Distribution::default();
        d.credits_after.insert("a".into(), 70);
        ledger.record_block(20, &hash(20), 1, "a.w", &d);

        let chain = Arc::new(Mutex::new((40, vec![20])));
        let (node, calls) = node(chain.clone()).await;
        check(&node, &ledger).await.unwrap();
        assert_eq!(ledger.open_blocks().len(), 1);

        chain.lock().unwrap().0 = 119;
        check(&node, &ledger).await.unwrap();
        assert!(ledger.open_blocks().is_empty());
        assert_eq!(status(&ledger, 20), (ORPHANED.to_string(), 0));
        assert_eq!(ledger.credit("a"), 0);

        // Not asked about again, even if the hash came back now.
        *chain.lock().unwrap() = (130, vec![]);
        calls.lock().unwrap().clear();
        check(&node, &ledger).await.unwrap();
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(ledger.credit("a"), 0);
    }

    #[tokio::test]
    async fn no_open_blocks_ask_the_node_nothing() {
        let ledger = Arc::new(Ledger::in_memory().unwrap());
        let (node, calls) = test_node::start(|method, _| panic!("unexpected call {method}")).await;

        check(&node, &ledger).await.unwrap();
        assert!(calls.lock().unwrap().is_empty());
    }
}
