//! What the stratum server needs to serve pool miners: the logged-in miner's
//! payout address and difficulty, and a writer that takes accepted shares to
//! the ledger off the async path.

use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::config::{Network, PoolConfig};
use crate::job::u256::U256;
use crate::job::{BlockSubmission, Work};

use super::ledger::{Ledger, ShareRecord};
use super::login::{self, Login, LoginError};
use super::vardiff::{target_difficulty, Limits, Vardiff};

/// How many accepted shares may wait for the database before more are dropped
/// (and logged). At one share every 15 s per miner this is hours of backlog.
pub const SHARE_QUEUE: usize = 10_000;

/// The pool, as the stratum server sees it.
pub struct PoolContext {
    /// Shares, credits and blocks.
    pub ledger: Arc<Ledger>,

    /// The node's network, which miners' addresses must be of.
    pub network: Network,

    /// The `[pool]` settings.
    pub config: PoolConfig,

    /// The fee address's output script, which the node's coinbase pays.
    /// Empty if the address is not of `network`, which [`super::start`]
    /// refuses, so that no coinbase output can match it.
    pub fee_script: Vec<u8>,

    /// Held while a block goes to the node and into the ledger, and while a
    /// split reads the credits. A template on top of the pool's own block
    /// can only come after the node took it, so its split waits for the
    /// block's credit changes and never pays a credit twice.
    pub block_lock: tokio::sync::Mutex<()>,

    /// The previous block of the last block the node accepted from the pool:
    /// a second block on the same parent would only compete with the first.
    pub found_on: std::sync::Mutex<Option<[u8; 32]>>,

    /// Takes accepted shares to the ledger.
    recorder: ShareRecorder,
}

impl std::fmt::Debug for PoolContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolContext")
            .field("network", &self.network)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl PoolContext {
    /// The pool over `ledger`, with its share writer started.
    pub fn new(ledger: Arc<Ledger>, network: Network, config: PoolConfig) -> Self {
        let recorder = ShareRecorder::start(ledger.clone());
        let fee_script = config
            .fee_address
            .as_deref()
            .and_then(|address| super::coinbase::address_script(address, network).ok())
            .unwrap_or_default();

        Self {
            ledger,
            network,
            config,
            fee_script,
            block_lock: tokio::sync::Mutex::new(()),
            found_on: std::sync::Mutex::new(None),
            recorder,
        }
    }

    /// Reads a login and starts the miner's difficulty against the current
    /// network target.
    pub fn login(&self, text: &str, network_target: U256, now: Instant) -> Result<Miner, LoginError> {
        let login = login::parse(text, self.network)?;
        let limits = self.limits(network_target);
        let vardiff = Vardiff::new(
            login.difficulty.unwrap_or(self.config.start_difficulty),
            login.difficulty.is_some(),
            self.config.target_share_secs,
            limits,
            now,
        );

        Ok(Miner { login, vardiff })
    }

    /// The limits a difficulty is held to under `network_target`.
    pub fn limits(&self, network_target: U256) -> Limits {
        Limits {
            min: self.config.min_difficulty,
            network: target_difficulty(network_target),
        }
    }

    /// Whether the node already took a block of the pool's on top of
    /// `work`'s previous block.
    pub fn found_on(&self, work: &Work) -> bool {
        *self.found_on.lock().expect("found_on lock is never poisoned")
            == Some(work.template.previous_block_hash.internal_order())
    }

    /// Records a block the node accepted from `work`, found by `finder`
    /// (`address.worker`): what it pays, and the credits it changes.
    ///
    /// Called with [`PoolContext::block_lock`] held, so the next split reads
    /// the credits this block leaves.
    pub async fn record_block(&self, work: &Work, block: &BlockSubmission, finder: String) {
        *self.found_on.lock().expect("found_on lock is never poisoned") =
            Some(work.template.previous_block_hash.internal_order());

        let distribution = match &work.distribution {
            Some(distribution) => (**distribution).clone(),
            None => super::work::unsplit(&work.template, &self.fee_script),
        };

        tracing::info!(
            height = block.height,
            block = %block.block_hash_display(),
            %finder,
            reward = distribution.reward,
            fee = distribution.fee,
            miners = distribution.paid.len(),
            split = work.distribution.is_some(),
            "the pool found a block",
        );

        let ledger = self.ledger.clone();
        let height = block.height;
        let hash = block.block_hash_display();
        let difficulty = target_difficulty(work.network_target);
        let recorded = tokio::task::spawn_blocking(move || {
            ledger.record_block_at(height, &hash, unix_now(), &finder, &distribution, Some(difficulty));
        })
        .await;

        if let Err(error) = recorded {
            tracing::error!(%error, height, "could not record a found block");
        }
    }

    /// Queues an accepted share for the ledger: `miner`'s, at the difficulty
    /// of the job's `share_target`.
    pub fn record_share(&self, miner: &Miner, share_target: U256) {
        self.recorder.record(
            ShareRecord {
                time: unix_now(),
                address: miner.login.address.clone(),
                worker: miner.login.worker.clone(),
                difficulty: target_difficulty(share_target),
            },
            miner.login.script.clone(),
        );
    }
}

/// A logged-in pool miner.
#[derive(Clone, Debug)]
pub struct Miner {
    /// Who the miner is and what it asked for.
    pub login: Login,

    /// Its difficulty.
    pub vardiff: Vardiff,
}

/// Writes accepted shares to the ledger on a thread of its own, in the order
/// they were accepted, so that SQLite never blocks a connection.
struct ShareRecorder {
    sender: SyncSender<(ShareRecord, Vec<u8>)>,
}

impl ShareRecorder {
    /// Starts the writer thread. It ends when the recorder is dropped.
    fn start(ledger: Arc<Ledger>) -> Self {
        let (sender, receiver) = sync_channel::<(ShareRecord, Vec<u8>)>(SHARE_QUEUE);

        std::thread::Builder::new()
            .name("pool-shares".to_string())
            .spawn(move || {
                while let Ok((share, script)) = receiver.recv() {
                    ledger.record_share(share, &script);
                }
            })
            .expect("the share writer thread starts");

        Self { sender }
    }

    /// Queues a share, or logs that it was dropped.
    fn record(&self, share: ShareRecord, script: Vec<u8>) {
        match self.sender.try_send((share, script)) {
            Ok(()) => {}
            Err(TrySendError::Full((share, _))) => tracing::error!(
                address = %share.address,
                "the share queue is full, a share is not counted",
            ),
            Err(TrySendError::Disconnected((share, _))) => tracing::error!(
                address = %share.address,
                "the share writer stopped, a share is not counted",
            ),
        }
    }
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
