//! Splitting a block's miner reward among the pool's miners, in the coinbase.
//!
//! The node builds the coinbase: the founder output and one output of the
//! miner reward (subsidy plus fees, less the founder output) to its
//! `[mining] miner_address`, which for the pool is the fee address. This module
//! replaces that one output with:
//!
//! - the pool fee to the fee address, and
//! - one output per miner, from its share of the PPLNS window plus any credit
//!   it is owed.
//!
//! The founder output and every other output stay as the node made them, so
//! the consensus rule that the founder is paid can only be broken by the node.
//!
//! A miner whose amount is below `min_payout`, or who does not fit into
//! `max_outputs`, is not paid in this block: its amount becomes a credit the
//! pool pays in a later block. The value it was not paid goes to the paid
//! miners now, in proportion to their shares, and comes back out of their
//! shares when the credit is settled. Nobody's coins are ever held by the pool.

use std::collections::BTreeMap;

use crate::job::header::{merkle_root, transaction_ids};
use crate::node::template::{BlockTemplate, Hash32, HexBytes, TransactionTemplate};

use super::coinbase::{Coinbase, CoinbaseError};

/// One miner in a split: its output script and its weight in the window.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Weight {
    /// The miner's address, as it logged in.
    pub address: String,
    /// The miner's output script.
    pub script: Vec<u8>,
    /// The sum of its share difficulties in the window.
    pub weight: u128,
    /// What the pool owes it from earlier blocks, in neros.
    pub credit: i64,
}

/// How the split is configured.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitRules {
    /// The fee, in parts per million of the miner reward.
    pub fee_ppm: u32,
    /// The fee address's output script, which the node's coinbase pays.
    pub fee_script: Vec<u8>,
    /// The smallest output paid to a miner, in neros.
    pub min_payout: i64,
    /// The most miner outputs in one coinbase.
    pub max_outputs: usize,
}

/// What a block from a split coinbase pays, and what it leaves owed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Distribution {
    /// The miner reward the node put in the coinbase, in neros.
    pub reward: i64,
    /// The pool fee, in neros.
    pub fee: i64,
    /// Each paid miner: address and amount, in neros.
    pub paid: Vec<(String, i64)>,
    /// The credit each miner in the window holds if this block is found:
    /// zero for those paid, the owed amount for those not.
    pub credits_after: BTreeMap<String, i64>,
    /// The credit each miner in the window held when the split was made. A
    /// found block changes each credit by `credits_after - credits_before`, so
    /// that a credit that moved in the meantime is not overwritten.
    pub credits_before: BTreeMap<String, i64>,
}

impl Distribution {
    /// How a found block changes each miner's credit, in neros: positive for
    /// a share held back, negative for a credit paid out. Zero changes are left
    /// out.
    pub fn credit_changes(&self) -> BTreeMap<String, i64> {
        self.credits_after
            .iter()
            .map(|(address, after)| {
                let before = self.credits_before.get(address).copied().unwrap_or(0);
                (address.clone(), after - before)
            })
            .filter(|(_, change)| *change != 0)
            .collect()
    }
}

/// Why a split could not be made.
#[derive(Debug, thiserror::Error, Eq, PartialEq, Clone)]
pub enum SplitError {
    /// The coinbase could not be read.
    #[error(transparent)]
    Coinbase(#[from] CoinbaseError),
    /// Recomputing the node's own coinbase ID gave a different answer.
    #[error("recomputed coinbase ID {computed} differs from the node's {node}")]
    TxidMismatch {
        /// What the pool computed, display order.
        computed: String,
        /// What the node sent, display order.
        node: String,
    },
    /// The coinbase has no output to the fee address.
    #[error("the node's coinbase does not pay the pool's fee address: set [mining] miner_address in zecnerod.toml to it")]
    NoFeeOutput,
    /// The coinbase pays the fee address more than once.
    #[error("the node's coinbase pays the fee address more than once")]
    TwoFeeOutputs,
}

/// Splits `reward` neros among `weights` under `rules`.
///
/// The sum of the fee and every paid amount is exactly `reward`, and every paid
/// amount is at least one nero.
pub fn split(reward: i64, weights: &[Weight], rules: &SplitRules) -> Distribution {
    let fee = (i128::from(reward) * i128::from(rules.fee_ppm) / 1_000_000) as i64;
    let distributable = reward - fee;

    let total: u128 = weights.iter().map(|w| w.weight).sum();
    let credits_before: BTreeMap<String, i64> =
        weights.iter().map(|w| (w.address.clone(), w.credit)).collect();

    if total == 0 || distributable <= 0 {
        // No work in the window: the whole reward stays with the fee address,
        // and every credit stays as it is.
        return Distribution {
            reward,
            fee: reward,
            paid: Vec::new(),
            credits_after: credits_before.clone(),
            credits_before,
        };
    }

    // Each miner's share of this block, rounded down.
    let shares: Vec<i64> = weights
        .iter()
        .map(|w| (u128::try_from(distributable).expect("positive") * w.weight / total) as i64)
        .collect();

    // Who is paid: due = share + credit, at least min_payout, the largest first.
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(shares[i] + weights[i].credit));

    let mut paid: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&i| shares[i] + weights[i].credit >= rules.min_payout.max(1))
        .take(rules.max_outputs.max(1))
        .collect();

    // What is left once the paid miners have their share and their credit:
    // positive when unpaid miners' shares are held back, negative when credits
    // are settled. It is spread over the paid miners' shares. Credits are only
    // settled while that takes at most half of the paid miners' shares, the
    // smallest credit first deferred, so every paid amount stays positive.
    let remainder = |paid: &[usize]| -> i64 {
        distributable - paid.iter().map(|&i| shares[i] + weights[i].credit).sum::<i64>()
    };

    loop {
        let paid_shares: i64 = paid.iter().map(|&i| shares[i]).sum();
        let r = remainder(&paid);

        if r >= 0 || -r <= paid_shares / 2 {
            break;
        }

        // Defer the paid miner with the smallest positive credit.
        let Some(position) = paid
            .iter()
            .enumerate()
            .filter(|(_, &i)| weights[i].credit > 0)
            .min_by_key(|(_, &i)| weights[i].credit)
            .map(|(position, _)| position)
        else {
            break;
        };
        paid.remove(position);
    }

    let paid_shares: i64 = paid.iter().map(|&i| shares[i]).sum();
    let r = remainder(&paid);

    let mut amounts: Vec<(usize, i64)> = paid
        .iter()
        .map(|&i| {
            let adjust = if paid_shares > 0 {
                (i128::from(r) * i128::from(shares[i])).div_euclid(i128::from(paid_shares)) as i64
            } else {
                0
            };
            (i, shares[i] + weights[i].credit + adjust)
        })
        .collect();

    // Rounding: the last neros go to the fee, so the sum is exact.
    let paid_sum: i64 = amounts.iter().map(|(_, a)| *a).sum();
    let mut fee = fee + (distributable - paid_sum);

    // An amount that rounding took to zero or below is not paid this block.
    amounts.retain(|(_, a)| {
        if *a <= 0 {
            fee += *a; // the sum without it stays exact
            false
        } else {
            true
        }
    });

    let paid_set: std::collections::BTreeSet<usize> = amounts.iter().map(|(i, _)| *i).collect();

    let credits_after = weights
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let owed = if paid_set.contains(&i) { 0 } else { w.credit + shares[i] };
            (w.address.clone(), owed)
        })
        .collect();

    Distribution {
        reward,
        fee,
        paid: amounts
            .into_iter()
            .map(|(i, a)| (weights[i].address.clone(), a))
            .collect(),
        credits_after,
        credits_before,
    }
}

/// The template with its miner-reward output split under `rules`, and the
/// distribution it pays.
///
/// The node's coinbase is parsed and its ID recomputed first: if the pool's
/// ZIP 244 code does not reproduce it, nothing is changed.
pub fn apply(
    template: &BlockTemplate,
    weights: &[Weight],
    rules: &SplitRules,
) -> Result<(BlockTemplate, Distribution), SplitError> {
    let mut coinbase = Coinbase::parse(&template.coinbase_txn.data.0)?;

    let computed = coinbase.txid();
    let node = template.coinbase_txn.hash.internal_order();
    if computed != node {
        return Err(SplitError::TxidMismatch {
            computed: Hash32::from_internal_order(computed).display_hex(),
            node: template.coinbase_txn.hash.display_hex(),
        });
    }

    let fee_outputs: Vec<usize> = coinbase
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, (_, script))| *script == rules.fee_script)
        .map(|(i, _)| i)
        .collect();

    let index = match fee_outputs.as_slice() {
        [] => return Err(SplitError::NoFeeOutput),
        [index] => *index,
        _ => return Err(SplitError::TwoFeeOutputs),
    };

    let reward = coinbase.outputs[index].0;
    let distribution = split(reward, weights, rules);

    coinbase.outputs[index].0 = distribution.fee;
    for (address, amount) in &distribution.paid {
        let script = weights
            .iter()
            .find(|w| &w.address == address)
            .map(|w| w.script.clone())
            .expect("paid miners come from the weights");

        // A miner paying to the fee address itself is folded into the fee output.
        if script == rules.fee_script {
            coinbase.outputs[index].0 += amount;
        } else {
            coinbase.outputs.push((*amount, script));
        }
    }

    let mut changed = template.clone();
    changed.coinbase_txn = TransactionTemplate {
        data: HexBytes(coinbase.serialize()),
        hash: Hash32::from_internal_order(coinbase.txid()),
    };
    changed.default_roots.merkle_root =
        Hash32::from_internal_order(merkle_root(&transaction_ids(&changed)));

    Ok((changed, distribution))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(address: &str, weight: u128, credit: i64) -> Weight {
        Weight {
            address: address.to_string(),
            script: address.as_bytes().to_vec(),
            weight,
            credit,
        }
    }

    fn rules(min_payout: i64, max_outputs: usize) -> SplitRules {
        SplitRules {
            fee_ppm: 10_000,
            fee_script: b"fee".to_vec(),
            min_payout,
            max_outputs,
        }
    }

    fn total(d: &Distribution) -> i64 {
        d.fee + d.paid.iter().map(|(_, a)| a).sum::<i64>()
    }

    const REWARD: i64 = 606_250_000; // 6.0625 ZMR

    #[test]
    fn fee_is_one_percent_and_the_rest_is_split_by_weight() {
        let d = split(REWARD, &[w("a", 3, 0), w("b", 1, 0)], &rules(1, 100));
        assert_eq!(total(&d), REWARD);
        let fee_floor = REWARD / 100;
        assert!(d.fee >= fee_floor && d.fee <= fee_floor + 2);
        let a = d.paid.iter().find(|(x, _)| x == "a").unwrap().1;
        let b = d.paid.iter().find(|(x, _)| x == "b").unwrap().1;
        assert!((a - 3 * b).abs() <= 3, "a={a} b={b}");
        assert_eq!(d.credits_after["a"], 0);
        assert_eq!(d.credits_after["b"], 0);
    }

    #[test]
    fn an_empty_window_pays_everything_to_the_fee_address() {
        let d = split(REWARD, &[], &rules(1, 100));
        assert_eq!(d.fee, REWARD);
        assert!(d.paid.is_empty());
    }

    #[test]
    fn a_small_miner_gets_a_credit_and_the_sum_stays_exact() {
        let d = split(REWARD, &[w("big", 1_000_000, 0), w("tiny", 1, 0)], &rules(1_000_000, 100));
        assert_eq!(total(&d), REWARD);
        assert_eq!(d.paid.len(), 1);
        assert!(d.credits_after["tiny"] > 0);
        assert_eq!(d.credits_after["big"], 0);
    }

    #[test]
    fn a_credit_is_settled_once_it_reaches_the_minimum() {
        let d = split(REWARD, &[w("big", 100, 0), w("tiny", 1, 999_000)], &rules(1_000_000, 100));
        assert_eq!(total(&d), REWARD);
        let tiny = d.paid.iter().find(|(x, _)| x == "tiny").map(|(_, a)| *a);
        assert!(tiny.unwrap() >= 999_000);
        assert_eq!(d.credits_after["tiny"], 0);
        assert_eq!(d.credit_changes()["tiny"], -999_000);
        assert!(!d.credit_changes().contains_key("big"));
    }

    #[test]
    fn max_outputs_defers_the_smallest() {
        let weights: Vec<Weight> = (0..10).map(|i| w(&format!("m{i}"), 10 + i as u128, 0)).collect();
        let d = split(REWARD, &weights, &rules(1, 3));
        assert_eq!(total(&d), REWARD);
        assert_eq!(d.paid.len(), 3);
        let mut names: Vec<_> = d.paid.iter().map(|(x, _)| x.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["m7", "m8", "m9"]);
        assert!(d.credits_after["m0"] > 0);
    }

    #[test]
    fn huge_credits_are_deferred_so_amounts_stay_positive() {
        let d = split(REWARD, &[w("a", 1, 0), w("b", 1, REWARD * 3)], &rules(1, 100));
        assert_eq!(total(&d), REWARD);
        assert!(d.paid.iter().all(|(_, a)| *a > 0));
        assert_eq!(d.credits_after["b"], REWARD * 3 + d_share(&d, "b"));
    }

    fn d_share(_d: &Distribution, _x: &str) -> i64 {
        // b's own share of this block (half of 99 %), credited with the old credit.
        (REWARD - REWARD / 100) / 2
    }

    #[test]
    fn many_random_splits_always_sum_exactly() {
        let mut seed: u64 = 42;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 33
        };
        for _ in 0..2000 {
            let n = (next() % 40 + 1) as usize;
            let weights: Vec<Weight> = (0..n)
                .map(|i| w(&format!("m{i}"), u128::from(next() % 1_000_000), (next() % 3_000_000) as i64))
                .collect();
            let reward = (next() % 700_000_000) as i64 + 1;
            let d = split(reward, &weights, &rules((next() % 2_000_000) as i64, (next() % 20 + 1) as usize));
            assert_eq!(total(&d), reward);
            assert!(d.paid.iter().all(|(_, a)| *a > 0));
            assert!(d.fee >= 0, "fee {}", d.fee);
        }
    }
}
