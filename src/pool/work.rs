//! Pool work: the node's template with its coinbase split over the PPLNS
//! window, and checked by the node before any miner sees it.
//!
//! A split that cannot be made, does not keep the node's coinbase, or that the
//! node rejects is never served: the miners get the node's template unchanged,
//! which pays the whole miner reward to the fee address, and the reason is
//! logged as an error.

use std::sync::Arc;

use crate::config::Network;
use crate::job::header::{self, AssemblyError, HeaderPrefix, EXTRA_NONCE_LEN};
use crate::job::u256::U256;
use crate::node::template::BlockTemplate;
use crate::node::{NodeClient, NodeError, ProposalOutcome};

use super::coinbase::Coinbase;
use super::payout::{self, Distribution, SplitError, SplitRules, Weight};
use super::session::PoolContext;
use super::vardiff::target_difficulty;

/// Why a split template is not served.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    /// The coinbase could not be split.
    #[error(transparent)]
    Split(#[from] SplitError),

    /// The split coinbase does not keep what the node's has.
    #[error("the split coinbase does not keep the node's: {0}")]
    NotKept(&'static str),

    /// The split template does not assemble into a block.
    #[error("the split template does not assemble: {0}")]
    Assembly(#[from] AssemblyError),

    /// The node could not be asked about the split block.
    #[error("could not ask the node about the split block: {0}")]
    Node(#[from] NodeError),

    /// The node rejected the split block.
    #[error("the node rejected the split block: {0}")]
    Rejected(String),
}

impl PoolContext {
    /// The PPLNS window under `network_target`, in summed share difficulty:
    /// `window_factor_percent` of the network difficulty.
    pub fn window(&self, network_target: U256) -> u128 {
        u128::from(target_difficulty(network_target)) * u128::from(self.config.window_factor_percent) / 100
    }

    /// How the coinbase is split.
    pub fn rules(&self) -> SplitRules {
        SplitRules {
            fee_ppm: self.config.fee_ppm,
            fee_script: self.fee_script.clone(),
            min_payout: i64::try_from(self.config.min_payout).unwrap_or(i64::MAX),
            max_outputs: self.config.max_outputs,
        }
    }
}

/// The template to serve and what a block from it pays: the split template
/// once the node accepts it as a proposal, or else the node's own and `None`.
pub async fn prepare(
    node: &NodeClient,
    pool: &PoolContext,
    template: BlockTemplate,
    network_target: U256,
    network: Network,
) -> (BlockTemplate, Option<Arc<Distribution>>) {
    // A block of the pool's that is on its way to the node changes the
    // credits, so they are read only once it is in the ledger.
    let weights = {
        let _block = pool.block_lock.lock().await;
        pool.ledger.window_weights(pool.window(network_target))
    };

    let result = match split(&template, &weights, &pool.rules(), network) {
        // An empty window leaves the coinbase as the node made it.
        Ok((_, distribution)) if distribution.paid.is_empty() => {
            return (template, Some(Arc::new(distribution)))
        }
        Ok((changed, distribution)) => propose(node, &changed)
            .await
            .map(|()| (changed, distribution)),
        Err(refused) => Err(refused),
    };

    match result {
        Ok((changed, distribution)) => {
            tracing::info!(
                height = changed.height,
                miners = distribution.paid.len(),
                reward = distribution.reward,
                fee = distribution.fee,
                "split the coinbase",
            );

            (changed, Some(Arc::new(distribution)))
        }
        Err(refused) => {
            tracing::error!(
                height = template.height,
                %refused,
                "serving the node's template unchanged: the whole miner reward goes to the fee address",
            );

            (template, None)
        }
    }
}

/// The template with its coinbase split among `weights` under `rules`,
/// checked to keep everything the node's coinbase has.
pub fn split(
    template: &BlockTemplate,
    weights: &[Weight],
    rules: &SplitRules,
    network: Network,
) -> Result<(BlockTemplate, Distribution), Refused> {
    let (changed, distribution) = payout::apply(template, weights, rules)?;

    check_kept(template, &changed, &rules.fee_script)?;
    header::check_template(&changed, network)?;

    Ok((changed, distribution))
}

/// Checks that `changed` differs from `original` only in its coinbase's fee
/// output, the outputs added after it, the coinbase ID and the merkle root,
/// and that its coinbase pays exactly what the node's did.
pub fn check_kept(original: &BlockTemplate, changed: &BlockTemplate, fee_script: &[u8]) -> Result<(), Refused> {
    let mut rest = changed.clone();
    rest.coinbase_txn = original.coinbase_txn.clone();
    rest.default_roots.merkle_root = original.default_roots.merkle_root;
    if rest != *original {
        return Err(Refused::NotKept("the template outside the coinbase changed"));
    }

    let before = Coinbase::parse(&original.coinbase_txn.data.0).map_err(SplitError::from)?;
    let after = Coinbase::parse(&changed.coinbase_txn.data.0).map_err(SplitError::from)?;

    let mut frame = after.clone();
    frame.outputs = before.outputs.clone();
    if frame != before {
        return Err(Refused::NotKept("the coinbase outside its outputs changed"));
    }

    let total = |coinbase: &Coinbase| coinbase.outputs.iter().map(|(value, _)| i128::from(*value)).sum::<i128>();
    if total(&before) != total(&after) {
        return Err(Refused::NotKept("the outputs add up to a different amount"));
    }

    if after.outputs.len() < before.outputs.len() {
        return Err(Refused::NotKept("an output is missing"));
    }

    for (old, new) in before.outputs.iter().zip(&after.outputs) {
        if old.1 != new.1 || (old.1 != fee_script && old.0 != new.0) {
            return Err(Refused::NotKept("an output other than the fee output changed"));
        }
    }

    if after.outputs[before.outputs.len()..].iter().any(|(value, _)| *value <= 0) {
        return Err(Refused::NotKept("an added output pays nothing"));
    }

    Ok(())
}

/// Asks the node whether `template` makes a valid block, as
/// [`crate::check_template`] does. Proposal mode does not check proof of work.
pub async fn propose(node: &NodeClient, template: &BlockTemplate) -> Result<(), Refused> {
    let prefix = HeaderPrefix::new(template, [0u8; EXTRA_NONCE_LEN])?;
    let pow_input = *prefix.job_blob()?;
    let block = header::serialize_block(&pow_input, template);

    match node.propose_block(&hex::encode(&block)).await? {
        ProposalOutcome::Valid => Ok(()),
        ProposalOutcome::Rejected(reason) => Err(Refused::Rejected(reason)),
    }
}

/// What a block from the node's unchanged template pays: the whole miner
/// reward to the fee address, and no credit changes.
pub fn unsplit(template: &BlockTemplate, fee_script: &[u8]) -> Distribution {
    let reward = Coinbase::parse(&template.coinbase_txn.data.0)
        .map(|coinbase| {
            coinbase
                .outputs
                .iter()
                .filter(|(_, script)| script == fee_script)
                .map(|(value, _)| *value)
                .sum()
        })
        .unwrap_or(0);

    Distribution {
        reward,
        fee: reward,
        ..Distribution::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{json, Value};

    use crate::config::PoolConfig;
    use crate::pool::ledger::{Ledger, ShareRecord};
    use crate::pool::{test_address, test_node, test_template};

    const FOUNDER: i64 = 18_750_000;
    const REWARD: i64 = 606_250_000;

    fn script(tag: u8) -> Vec<u8> {
        crate::pool::coinbase::address_script(&test_address(Network::Mainnet, tag), Network::Mainnet).unwrap()
    }

    fn fee_script() -> Vec<u8> {
        script(1)
    }

    fn founder_script() -> Vec<u8> {
        vec![0xa9, 0x14, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 0x87]
    }

    fn node_template() -> BlockTemplate {
        test_template(&[(FOUNDER, founder_script()), (REWARD, fee_script())])
    }

    fn rules() -> SplitRules {
        SplitRules {
            fee_ppm: 10_000,
            fee_script: fee_script(),
            min_payout: 100_000,
            max_outputs: 200,
        }
    }

    fn weight(tag: u8, weight: u128) -> Weight {
        Weight {
            address: test_address(Network::Mainnet, tag),
            script: script(tag),
            weight,
            credit: 0,
        }
    }

    fn outputs(template: &BlockTemplate) -> Vec<(i64, Vec<u8>)> {
        Coinbase::parse(&template.coinbase_txn.data.0).unwrap().outputs
    }

    fn pool(ledger: Arc<Ledger>) -> PoolContext {
        PoolContext::new(
            ledger,
            Network::Mainnet,
            PoolConfig {
                enabled: true,
                fee_address: Some(test_address(Network::Mainnet, 1)),
                ..PoolConfig::default()
            },
        )
    }

    fn ledger_with_shares(shares: &[(u8, u64)]) -> Arc<Ledger> {
        let ledger = Arc::new(Ledger::in_memory().unwrap());
        for (tag, difficulty) in shares {
            ledger.record_share(
                ShareRecord {
                    time: 1000,
                    address: test_address(Network::Mainnet, *tag),
                    worker: "w".into(),
                    difficulty: *difficulty,
                },
                &script(*tag),
            );
        }
        ledger
    }

    #[test]
    fn a_split_keeps_the_founder_output_and_the_sum() {
        let template = node_template();
        let (changed, d) = split(&template, &[weight(2, 3), weight(3, 1)], &rules(), Network::Mainnet).unwrap();

        let outs = outputs(&changed);
        assert_eq!(outs[0], (FOUNDER, founder_script()));
        assert_eq!(outs[1], (d.fee, fee_script()));
        assert_eq!(outs.len(), 4);
        assert_eq!(outs.iter().map(|(v, _)| v).sum::<i64>(), FOUNDER + REWARD);
        assert_eq!(d.reward, REWARD);
        assert_eq!(d.fee + d.paid.iter().map(|(_, a)| a).sum::<i64>(), REWARD);
        assert!(outs.contains(&(d.paid[0].1, script(2))) || outs.contains(&(d.paid[0].1, script(3))));

        // Everything but the coinbase and the merkle root is the node's.
        assert_ne!(changed.default_roots.merkle_root, template.default_roots.merkle_root);
        assert_eq!(changed.transactions, template.transactions);
        assert_eq!(changed.block_commitments_hash, template.block_commitments_hash);
    }

    #[test]
    fn many_splits_keep_the_sum_exactly() {
        let template = node_template();
        let mut seed: u64 = 7;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 33
        };

        for _ in 0..200 {
            let weights: Vec<Weight> = (0..(next() % 30 + 1) as u8)
                .map(|tag| Weight {
                    credit: (next() % 2_000_000) as i64,
                    ..weight(tag + 2, u128::from(next() % 1_000_000))
                })
                .collect();
            let rules = SplitRules {
                min_payout: (next() % 5_000_000) as i64,
                max_outputs: (next() % 40 + 1) as usize,
                ..rules()
            };

            let (changed, _) = split(&template, &weights, &rules, Network::Mainnet).unwrap();
            let outs = outputs(&changed);
            assert_eq!(outs.iter().map(|(v, _)| v).sum::<i64>(), FOUNDER + REWARD);
            assert_eq!(outs[0], (FOUNDER, founder_script()));
        }
    }

    #[test]
    fn a_template_without_the_fee_output_is_not_split() {
        let template = test_template(&[(FOUNDER, founder_script()), (REWARD, script(9))]);
        let refused = split(&template, &[weight(2, 1)], &rules(), Network::Mainnet).unwrap_err();
        assert!(matches!(refused, Refused::Split(SplitError::NoFeeOutput)), "{refused}");
    }

    #[test]
    fn a_template_paying_the_fee_address_twice_is_not_split() {
        let template = test_template(&[(FOUNDER, fee_script()), (REWARD, fee_script())]);
        let refused = split(&template, &[weight(2, 1)], &rules(), Network::Mainnet).unwrap_err();
        assert!(matches!(refused, Refused::Split(SplitError::TwoFeeOutputs)), "{refused}");
    }

    #[test]
    fn a_coinbase_that_does_not_parse_is_not_split() {
        // The fixture's coinbase is not a real transaction.
        let template = crate::job::header::tests::template();
        let refused = split(&template, &[weight(2, 1)], &rules(), Network::Mainnet).unwrap_err();
        assert!(matches!(refused, Refused::Split(SplitError::Coinbase(_))), "{refused}");
    }

    #[test]
    fn a_changed_founder_output_or_sum_is_caught() {
        let template = node_template();

        let founder_cut = test_template(&[(FOUNDER - 1, founder_script()), (REWARD + 1, fee_script())]);
        let refused = check_kept(&template, &founder_cut, &fee_script()).unwrap_err();
        assert!(matches!(refused, Refused::NotKept(_)), "{refused}");

        let more = test_template(&[(FOUNDER, founder_script()), (REWARD, fee_script()), (1, script(2))]);
        let refused = check_kept(&template, &more, &fee_script()).unwrap_err();
        assert!(matches!(refused, Refused::NotKept(_)), "{refused}");

        let mut other_tx = template.clone();
        other_tx.transactions.clear();
        let refused = check_kept(&template, &other_tx, &fee_script()).unwrap_err();
        assert!(matches!(refused, Refused::NotKept(_)), "{refused}");
    }

    #[test]
    fn the_window_is_a_percentage_of_the_network_difficulty() {
        let pool = pool(Arc::new(Ledger::in_memory().unwrap()));
        let target = U256::MAX / U256::from(1_000_000u64);
        assert_eq!(pool.window(target), 2_000_000);
    }

    #[test]
    fn an_unsplit_block_pays_the_fee_output() {
        let d = unsplit(&node_template(), &fee_script());
        assert_eq!((d.reward, d.fee), (REWARD, REWARD));
        assert!(d.paid.is_empty() && d.credit_changes().is_empty());
    }

    /// A node that accepts or rejects every proposal.
    async fn proposing_node(rejection: Option<&'static str>) -> (NodeClient, test_node::Calls) {
        test_node::start(move |method, params| match method {
            "getblocktemplate" if params[0]["mode"] == "proposal" => Ok(rejection.map_or(Value::Null, |r| json!(r))),
            other => panic!("unexpected call {other}"),
        })
        .await
    }

    fn network_target() -> U256 {
        header::check_template(&node_template(), Network::Mainnet).unwrap()
    }

    #[tokio::test]
    async fn an_accepted_split_is_served_with_its_distribution() {
        let (node, calls) = proposing_node(None).await;
        let pool = pool(ledger_with_shares(&[(2, 300), (3, 100)]));

        let (served, d) = prepare(&node, &pool, node_template(), network_target(), Network::Mainnet).await;

        let d = d.expect("the split is served");
        assert_eq!(d.paid.len(), 2);
        assert_eq!(outputs(&served).len(), 4);

        // The node was asked about exactly the block that is served.
        let proposals = test_node::calls_of(&calls, "getblocktemplate");
        assert_eq!(proposals.len(), 1);
        let block = hex::decode(proposals[0][0]["data"].as_str().unwrap()).unwrap();
        let coinbase = &served.coinbase_txn.data.0;
        assert!(block.windows(coinbase.len()).any(|w| w == coinbase.as_slice()));
    }

    #[tokio::test]
    async fn a_rejected_split_serves_the_node_s_template() {
        let (node, _) = proposing_node(Some("bad-cb-amount")).await;
        let pool = pool(ledger_with_shares(&[(2, 300)]));
        let template = node_template();

        let (served, d) = prepare(&node, &pool, template.clone(), network_target(), Network::Mainnet).await;

        assert_eq!(served, template);
        assert!(d.is_none());
    }

    #[tokio::test]
    async fn a_node_that_cannot_be_asked_serves_its_own_template() {
        // Nothing listens on port 1.
        let node = NodeClient::new(&crate::config::NodeConfig {
            rpc_url: "http://127.0.0.1:1".to_string(),
            rpc_user: Some("zecnero".to_string()),
            rpc_password: Some("test".to_string()),
            timeout_secs: 5,
            ..crate::config::NodeConfig::default()
        })
        .unwrap();
        let pool = pool(ledger_with_shares(&[(2, 300)]));
        let template = node_template();

        let (served, d) = prepare(&node, &pool, template.clone(), network_target(), Network::Mainnet).await;

        assert_eq!(served, template);
        assert!(d.is_none());
    }

    #[tokio::test]
    async fn a_template_without_the_fee_output_is_served_unchanged() {
        let (node, calls) = proposing_node(None).await;
        let pool = pool(ledger_with_shares(&[(2, 300)]));
        let template = test_template(&[(FOUNDER, founder_script()), (REWARD, script(9))]);

        let (served, d) = prepare(&node, &pool, template.clone(), network_target(), Network::Mainnet).await;

        assert_eq!(served, template);
        assert!(d.is_none());
        assert!(calls.lock().unwrap().is_empty(), "nothing to propose");
    }

    #[tokio::test]
    async fn an_empty_window_serves_the_node_s_template_without_a_proposal() {
        let (node, calls) = proposing_node(None).await;
        let pool = pool(Arc::new(Ledger::in_memory().unwrap()));
        let template = node_template();

        let (served, d) = prepare(&node, &pool, template.clone(), network_target(), Network::Mainnet).await;

        assert_eq!(served, template);
        let d = d.expect("an empty split is still a distribution");
        assert_eq!((d.reward, d.fee), (REWARD, REWARD));
        assert!(calls.lock().unwrap().is_empty());
    }
}
