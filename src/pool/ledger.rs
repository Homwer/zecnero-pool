//! The pool's memory: accepted shares, credits and found blocks, in SQLite.
//!
//! Shares are kept in memory for the window and the statistics (the last
//! [`KEEP_SECS`], and older ones while the PPLNS window still needs them), and
//! written to the database so a restart keeps the window.
//!
//! Credits only ever change by a found block's
//! [`Distribution::credit_changes`], an orphaned block takes its changes
//! back, and an orphan that returns to the chain makes them again. Adding and
//! subtracting keeps credits right whatever order blocks are found, orphaned
//! and restored in.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::payout::{Distribution, Weight};

/// How long shares are kept for statistics, in seconds. Shares the PPLNS
/// window still needs are kept longer.
pub const KEEP_SECS: u64 = 24 * 3600;

/// The width of one point of the pool's hash rate history, in seconds.
pub const HISTORY_STEP: u64 = 600;

/// How long the pool's hash rate history is kept, in seconds.
pub const HISTORY_KEEP: u64 = 31 * 24 * 3600;

/// The confirmations after which a block's coinbase can be spent, and the
/// pool stops following it.
pub const MATURITY: u32 = 100;

/// A found block the tracker has not seen in the chain yet, or whose height
/// holds another block that is not yet [`super::tracker::ORPHAN_DEPTH`] deep.
pub const PENDING: &str = "pending";
/// A found block in the node's chain, not yet mature.
pub const CONFIRMED: &str = "confirmed";
/// A found block with [`MATURITY`] confirmations: final.
pub const MATURE: &str = "mature";
/// A found block whose height holds another block: its credit changes are
/// taken back. Final once it could no longer have matured.
pub const ORPHANED: &str = "orphaned";

/// What the tracker concluded about a found block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Verdict {
    /// [`PENDING`], [`CONFIRMED`], [`MATURE`] or [`ORPHANED`].
    pub status: &'static str,
    /// The block's confirmations, zero unless it is in the chain.
    pub confirmations: u32,
    /// Whether the block is final and no longer followed.
    pub settled: bool,
}

/// A found block the tracker still follows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenBlock {
    /// Height.
    pub height: u32,
    /// Block hash, display order.
    pub hash: String,
    /// Its status at the last check.
    pub status: String,
}

/// One payout to an address: the block and what its coinbase paid.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Payout {
    /// The block's height.
    pub height: u32,
    /// The block's hash, display order.
    pub hash: String,
    /// Unix time the block was found.
    pub time: u64,
    /// The block's status.
    pub status: String,
    /// The block's confirmations at the last check.
    pub confirmations: u32,
    /// The amount the coinbase paid the address, in neros.
    pub amount: i64,
}

/// One accepted share.
#[derive(Clone, Debug)]
pub struct ShareRecord {
    /// Unix time, seconds.
    pub time: u64,
    /// The miner's payout address.
    pub address: String,
    /// The worker name the miner gave.
    pub worker: String,
    /// The share's stratum difficulty: the hashes it stands for on average.
    pub difficulty: u64,
}

/// A block the pool found.
#[derive(Clone, Debug, Serialize)]
pub struct BlockRecord {
    /// Height.
    pub height: u32,
    /// Block hash, display order.
    pub hash: String,
    /// Unix time it was found.
    pub time: u64,
    /// `address.worker` of the miner whose share it was.
    pub finder: String,
    /// The miner reward the coinbase split, in neros.
    pub reward: i64,
    /// The pool fee, in neros.
    pub fee: i64,
    /// `pending`, `confirmed`, `mature` or `orphaned`.
    pub status: String,
    /// Confirmations at the last check.
    pub confirmations: u32,
    /// Each paid address and amount, in neros.
    pub paid: Vec<(String, i64)>,
    /// The work of the round the block ended: the difficulties of the shares
    /// accepted since the pool's block before it. None for blocks found
    /// before the pool counted it.
    pub round_work: Option<u64>,
    /// The network difficulty the block was found at, same unit.
    pub network_difficulty: Option<u64>,
}

impl BlockRecord {
    /// The round's effort in percent: its work over the network difficulty.
    /// 100 % is what a block takes on average, below is luck.
    pub fn effort_percent(&self) -> Option<f64> {
        match (self.round_work, self.network_difficulty) {
            (Some(work), Some(difficulty)) if difficulty > 0 => Some(work as f64 * 100.0 / difficulty as f64),
            _ => None,
        }
    }
}

/// One point of the pool's hash rate history.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoryPoint {
    /// Unix time the period starts.
    pub time: u64,
    /// The pool's hash rate over the period, hashes per second.
    pub hashrate: f64,
    /// The most addresses with shares in one [`HISTORY_STEP`] of the period.
    pub miners: u64,
    /// The most workers with shares in one [`HISTORY_STEP`] of the period.
    pub workers: u64,
    /// The mean network difficulty over the period, where it was recorded.
    pub network_difficulty: Option<f64>,
}

struct State {
    shares: VecDeque<ShareRecord>,
    credits: HashMap<String, i64>,
    scripts: HashMap<String, Vec<u8>>,
    /// The difficulties of the shares accepted since the pool's last block.
    round_work: u128,
    /// When the current round began: the pool's last block, or its first share.
    round_start: u64,
}

/// Shares, credits and blocks.
pub struct Ledger {
    db: Mutex<Connection>,
    state: Mutex<State>,
}

/// A database error, as text: the pool logs it and goes on.
pub type DbResult<T> = Result<T, String>;

fn db<T>(result: rusqlite::Result<T>) -> DbResult<T> {
    result.map_err(|error| error.to_string())
}

impl Ledger {
    /// Opens (or creates) the database at `path` and loads every share it
    /// kept (see [`Ledger::prune`]) and every credit.
    pub fn open(path: &Path) -> DbResult<Self> {
        let conn = db(Connection::open(path))?;
        Self::with_connection(conn)
    }

    /// An in-memory ledger, for tests.
    pub fn in_memory() -> DbResult<Self> {
        Self::with_connection(db(Connection::open_in_memory())?)
    }

    fn with_connection(conn: Connection) -> DbResult<Self> {
        db(conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS shares (
                 time INTEGER NOT NULL, address TEXT NOT NULL, worker TEXT NOT NULL,
                 difficulty INTEGER NOT NULL, script BLOB NOT NULL);
             CREATE INDEX IF NOT EXISTS shares_time ON shares(time);
             CREATE TABLE IF NOT EXISTS credits (address TEXT PRIMARY KEY, neros INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS blocks (
                 height INTEGER NOT NULL, hash TEXT PRIMARY KEY, time INTEGER NOT NULL,
                 finder TEXT NOT NULL, reward INTEGER NOT NULL, fee INTEGER NOT NULL,
                 status TEXT NOT NULL, confirmations INTEGER NOT NULL,
                 paid TEXT NOT NULL, credit_changes TEXT NOT NULL,
                 settled INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS blocks_height ON blocks(height);
             CREATE TABLE IF NOT EXISTS payouts (
                 address TEXT NOT NULL, hash TEXT NOT NULL, amount INTEGER NOT NULL,
                 PRIMARY KEY (address, hash));
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS history (
                 time INTEGER PRIMARY KEY, hashrate REAL NOT NULL, miners INTEGER NOT NULL,
                 workers INTEGER NOT NULL, network_difficulty INTEGER);",
        ))?;
        migrate(&conn)?;

        let mut shares = VecDeque::new();
        let mut scripts = HashMap::new();
        {
            let mut stmt = db(conn.prepare(
                "SELECT time, address, worker, difficulty, script FROM shares ORDER BY rowid",
            ))?;
            let rows = db(stmt.query_map([], |row| {
                Ok((
                    ShareRecord {
                        time: row.get::<_, i64>(0)? as u64,
                        address: row.get(1)?,
                        worker: row.get(2)?,
                        difficulty: row.get::<_, i64>(3)? as u64,
                    },
                    row.get::<_, Vec<u8>>(4)?,
                ))
            }))?;
            for row in rows {
                let (share, script) = db(row)?;
                scripts.insert(share.address.clone(), script);
                shares.push_back(share);
            }
        }

        let mut credits = HashMap::new();
        {
            let mut stmt = db(conn.prepare("SELECT address, neros FROM credits"))?;
            let rows = db(stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))))?;
            for row in rows {
                let (address, neros) = db(row)?;
                credits.insert(address, neros);
            }
        }

        let (round_work, round_start) = load_round(&conn, &shares)?;

        Ok(Self {
            db: Mutex::new(conn),
            state: Mutex::new(State {
                shares,
                credits,
                scripts,
                round_work,
                round_start,
            }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("ledger lock is never poisoned")
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().expect("database lock is never poisoned")
    }

    /// Records an accepted share.
    pub fn record_share(&self, share: ShareRecord, script: &[u8]) {
        let (round_work, round_started) = {
            let mut state = self.state();
            state.scripts.entry(share.address.clone()).or_insert_with(|| script.to_vec());
            state.shares.push_back(share.clone());
            state.round_work += u128::from(share.difficulty);
            let started = state.round_start == 0;
            if started {
                state.round_start = share.time;
            }
            (state.round_work, started)
        };

        let conn = self.conn();
        let result = (|| -> rusqlite::Result<()> {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO shares (time, address, worker, difficulty, script) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![share.time as i64, share.address, share.worker, share.difficulty as i64, script],
            )?;
            set_meta(&tx, "round_work", &round_work.to_string())?;
            if round_started {
                set_meta(&tx, "round_start", &share.time.to_string())?;
            }
            tx.commit()
        })();
        if let Err(error) = result {
            tracing::error!(%error, "could not store a share");
        }
    }

    /// Forgets shares older than [`KEEP_SECS`], in memory and in the
    /// database, except those the PPLNS window of `window` still needs.
    pub fn prune(&self, now: u64, window: u128) {
        let cutoff = {
            let mut state = self.state();
            let oldest_needed = window_shares(&state.shares, window)
                .last()
                .map_or(u64::MAX, |share| share.time);
            let cutoff = now.saturating_sub(KEEP_SECS).min(oldest_needed);

            while state.shares.front().is_some_and(|share| share.time < cutoff) {
                state.shares.pop_front();
            }

            cutoff
        };

        if let Err(error) = db(self.conn().execute(
            "DELETE FROM shares WHERE time < ?1",
            params![cutoff.min(i64::MAX as u64) as i64],
        )) {
            tracing::error!(%error, "could not prune shares");
        }
    }

    /// The weights of the PPLNS window: the newest shares whose difficulties
    /// add up to `window`, and every miner owed a credit.
    pub fn window_weights(&self, window: u128) -> Vec<Weight> {
        let state = self.state();
        let mut weights: BTreeMap<String, u128> = BTreeMap::new();

        for share in window_shares(&state.shares, window) {
            *weights.entry(share.address.clone()).or_default() += u128::from(share.difficulty);
        }

        // Miners owed a credit stay in the split with no weight, so their credit
        // is paid once it reaches the minimum.
        for (address, credit) in &state.credits {
            if *credit > 0 {
                weights.entry(address.clone()).or_default();
            }
        }

        weights
            .into_iter()
            .filter_map(|(address, weight)| {
                let script = state.scripts.get(&address)?.clone();
                let credit = state.credits.get(&address).copied().unwrap_or(0);
                Some(Weight {
                    address,
                    script,
                    weight,
                    credit,
                })
            })
            .collect()
    }

    /// Records a block the node accepted, and changes the credits by what it
    /// pays and holds back. A block already recorded is left as it is.
    ///
    /// What it pays each address also goes into a table of its own, so a
    /// miner's payouts are found without reading every block.
    pub fn record_block(&self, height: u32, hash: &str, time: u64, finder: &str, distribution: &Distribution) {
        self.record_block_at(height, hash, time, finder, distribution, None);
    }

    /// [`Ledger::record_block`], with the network difficulty the block was
    /// found at. The block ends the round: its work is stored with the block,
    /// for the effort, and the next round starts at zero.
    pub fn record_block_at(
        &self,
        height: u32,
        hash: &str,
        time: u64,
        finder: &str,
        distribution: &Distribution,
        network_difficulty: Option<u64>,
    ) {
        let changes = distribution.credit_changes();
        let conn = self.conn();

        let known: Option<u32> = conn
            .query_row("SELECT height FROM blocks WHERE hash = ?1", params![hash], |row| row.get(0))
            .optional()
            .unwrap_or(None);
        if known.is_some() {
            tracing::warn!(height, hash, "this block is already recorded");
            return;
        }

        let mut state = self.state();
        let result = (|| -> rusqlite::Result<()> {
            let tx = conn.unchecked_transaction()?;
            let round_work = i64::try_from(state.round_work).unwrap_or(i64::MAX);
            tx.execute(
                "INSERT INTO blocks (height, hash, time, finder, reward, fee, status, confirmations, paid, credit_changes,
                                     round_work, network_difficulty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, ?7, ?8, ?9, ?10)",
                params![
                    height,
                    hash,
                    time.min(i64::MAX as u64) as i64,
                    finder,
                    distribution.reward,
                    distribution.fee,
                    serde_json::to_string(&distribution.paid).unwrap_or_default(),
                    serde_json::to_string(&changes).unwrap_or_default(),
                    round_work,
                    network_difficulty.map(|d| i64::try_from(d).unwrap_or(i64::MAX)),
                ],
            )?;
            set_meta(&tx, "round_work", "0")?;
            set_meta(&tx, "round_start", &time.to_string())?;
            for (address, amount) in &distribution.paid {
                tx.execute(
                    "INSERT INTO payouts (address, hash, amount) VALUES (?1, ?2, ?3)
                     ON CONFLICT(address, hash) DO UPDATE SET amount = amount + excluded.amount",
                    params![address, hash, amount],
                )?;
            }
            let credits = change_credits(&tx, &state.credits, &changes, 1)?;
            tx.commit()?;
            state.credits = credits;
            state.round_work = 0;
            state.round_start = time;
            Ok(())
        })();

        if let Err(error) = result {
            tracing::error!(%error, height, hash, "could not store a found block");
        }
    }

    /// The blocks the tracker still follows: not mature, and not orphaned
    /// past the height they would have matured at. Lowest first.
    pub fn open_blocks(&self) -> Vec<OpenBlock> {
        let conn = self.conn();
        let result = (|| -> rusqlite::Result<Vec<OpenBlock>> {
            let mut stmt =
                conn.prepare("SELECT height, hash, status FROM blocks WHERE settled = 0 ORDER BY height, hash")?;
            let rows = stmt.query_map([], |row| {
                Ok(OpenBlock {
                    height: row.get(0)?,
                    hash: row.get(1)?,
                    status: row.get(2)?,
                })
            })?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "could not read open blocks");
            Vec::new()
        })
    }

    /// Sets a block's status and confirmations to `verdict`.
    ///
    /// A block that becomes orphaned takes back the credit changes it made:
    /// the credits it paid out are owed again, and the shares it held back are
    /// not. An orphan that is back in the chain makes them again, since its
    /// coinbase pays after all. Any other change leaves the credits alone.
    pub fn update_block(&self, hash: &str, verdict: Verdict) {
        let conn = self.conn();
        let mut state = self.state();

        let result = (|| -> rusqlite::Result<()> {
            let tx = conn.unchecked_transaction()?;

            let row: Option<(String, String)> = tx
                .query_row(
                    "SELECT status, credit_changes FROM blocks WHERE hash = ?1",
                    params![hash],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((status, changes)) = row else {
                return Ok(());
            };

            let was_orphaned = status == ORPHANED;
            let is_orphaned = verdict.status == ORPHANED;
            let credits = if was_orphaned != is_orphaned {
                let changes: BTreeMap<String, i64> = serde_json::from_str(&changes).unwrap_or_default();
                let sign = if is_orphaned { -1 } else { 1 };
                Some(change_credits(&tx, &state.credits, &changes, sign)?)
            } else {
                None
            };

            tx.execute(
                "UPDATE blocks SET status = ?2, confirmations = ?3, settled = ?4 WHERE hash = ?1",
                params![hash, verdict.status, verdict.confirmations, verdict.settled],
            )?;
            tx.commit()?;

            if let Some(credits) = credits {
                state.credits = credits;
            }
            Ok(())
        })();

        if let Err(error) = result {
            tracing::error!(%error, hash, status = verdict.status, "could not update a block");
        }
    }

    /// The newest blocks, newest first.
    pub fn blocks(&self, limit: usize) -> Vec<BlockRecord> {
        let conn = self.conn();
        let result = (|| -> rusqlite::Result<Vec<BlockRecord>> {
            let mut stmt = conn.prepare(
                "SELECT height, hash, time, finder, reward, fee, status, confirmations, paid,
                        round_work, network_difficulty
                 FROM blocks ORDER BY height DESC, time DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], |row| {
                let paid: String = row.get(8)?;
                Ok(BlockRecord {
                    height: row.get(0)?,
                    hash: row.get(1)?,
                    time: row.get::<_, i64>(2)? as u64,
                    finder: row.get(3)?,
                    reward: row.get(4)?,
                    fee: row.get(5)?,
                    status: row.get(6)?,
                    confirmations: row.get(7)?,
                    paid: serde_json::from_str(&paid).unwrap_or_default(),
                    round_work: row.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u64),
                    network_difficulty: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u64),
                })
            })?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "could not read blocks");
            Vec::new()
        })
    }

    /// What the pool's blocks paid `address`, newest block first, at most
    /// `limit` of them. Orphaned blocks are listed too: their coinbase never
    /// paid, which their status says.
    pub fn payouts(&self, address: &str, limit: usize) -> Vec<Payout> {
        let conn = self.conn();
        let result = (|| -> rusqlite::Result<Vec<Payout>> {
            let mut stmt = conn.prepare(
                "SELECT b.height, b.hash, b.time, b.status, b.confirmations, p.amount
                 FROM payouts p JOIN blocks b ON b.hash = p.hash
                 WHERE p.address = ?1 ORDER BY b.height DESC, b.time DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![address, limit.min(i64::MAX as usize) as i64], |row| {
                Ok(Payout {
                    height: row.get(0)?,
                    hash: row.get(1)?,
                    time: row.get::<_, i64>(2)? as u64,
                    status: row.get(3)?,
                    confirmations: row.get(4)?,
                    amount: row.get(5)?,
                })
            })?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "could not read payouts");
            Vec::new()
        })
    }

    /// What the pool's blocks paid `address` in all, by block status, in
    /// neros.
    pub fn payout_sums(&self, address: &str) -> BTreeMap<String, i64> {
        let conn = self.conn();
        let result = (|| -> rusqlite::Result<BTreeMap<String, i64>> {
            let mut stmt = conn.prepare(
                "SELECT b.status, SUM(p.amount) FROM payouts p JOIN blocks b ON b.hash = p.hash
                 WHERE p.address = ?1 GROUP BY b.status",
            )?;
            let rows = stmt.query_map(params![address], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "could not read payout sums");
            BTreeMap::new()
        })
    }

    /// How many blocks the pool found, by status.
    pub fn block_counts(&self) -> BTreeMap<String, u64> {
        let conn = self.conn();
        let result = (|| -> rusqlite::Result<BTreeMap<String, u64>> {
            let mut stmt = conn.prepare("SELECT status, COUNT(*) FROM blocks GROUP BY status")?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "could not count blocks");
            BTreeMap::new()
        })
    }

    /// The credit owed to `address`, in neros.
    pub fn credit(&self, address: &str) -> i64 {
        self.state().credits.get(address).copied().unwrap_or(0)
    }

    /// Hashes per second over the last `secs` seconds, for the pool and per
    /// address and worker.
    pub fn hashrates(&self, now: u64, secs: u64) -> Hashrates {
        let state = self.state();
        let cutoff = now.saturating_sub(secs);
        let mut out = Hashrates::default();
        for share in state.shares.iter().rev() {
            if share.time < cutoff {
                break;
            }
            let d = share.difficulty as f64 / secs as f64;
            out.pool += d;
            *out.addresses.entry(share.address.clone()).or_default() += d;
            let worker = out
                .workers
                .entry((share.address.clone(), share.worker.clone()))
                .or_insert((0.0, 0));
            worker.0 += d;
            worker.1 = worker.1.max(share.time);
        }
        out
    }

    /// The current round: its work so far and when it began (0 before the
    /// first share).
    pub fn round(&self) -> (u128, u64) {
        let state = self.state();
        (state.round_work, state.round_start)
    }

    /// The pool's luck over its found blocks with a known effort, orphans
    /// included: how many there are and their mean effort in percent.
    pub fn luck(&self) -> (u64, Option<f64>) {
        let conn = self.conn();
        let result = conn.query_row(
            "SELECT COUNT(*), SUM(round_work * 1.0), SUM(network_difficulty * 1.0) FROM blocks
             WHERE round_work IS NOT NULL AND network_difficulty > 0",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<f64>>(1)?, row.get::<_, Option<f64>>(2)?)),
        );
        match result {
            // The effort of all rounds together: their work over the
            // difficulties, so a long round weighs as much as it cost.
            Ok((count, Some(work), Some(difficulty))) if count > 0 && difficulty > 0.0 => {
                (count as u64, Some(work * 100.0 / difficulty))
            }
            Ok(_) => (0, None),
            Err(error) => {
                tracing::error!(%error, "could not read the pool's luck");
                (0, None)
            }
        }
    }

    /// Adds every [`HISTORY_STEP`] that has ended since the last point to the
    /// pool's hash rate history, from the shares kept, and forgets points
    /// older than [`HISTORY_KEEP`]. The step that has just ended gets
    /// `network_difficulty`; earlier ones (after a restart, or the first run
    /// over the shares kept) get none. Called about once a minute.
    pub fn sample_history(&self, now: u64, network_difficulty: Option<u64>) {
        let end = now / HISTORY_STEP * HISTORY_STEP;
        let conn = self.conn();

        let last: Option<i64> = conn
            .query_row("SELECT MAX(time) FROM history", [], |row| row.get(0))
            .unwrap_or(None);

        let points: Vec<(u64, f64, usize, usize)> = {
            let state = self.state();
            let Some(first) = state.shares.iter().map(|share| share.time).min() else {
                return;
            };
            let mut start = first / HISTORY_STEP * HISTORY_STEP;
            if let Some(last) = last {
                start = start.max(last.max(0) as u64 + HISTORY_STEP);
            }
            start = start.max(end.saturating_sub(HISTORY_KEEP));
            if start >= end {
                return;
            }

            let mut buckets: BTreeMap<u64, (u128, std::collections::BTreeSet<&str>, std::collections::BTreeSet<(&str, &str)>)> =
                (start..end).step_by(HISTORY_STEP as usize).map(|t| (t, Default::default())).collect();
            for share in state.shares.iter().filter(|share| share.time >= start && share.time < end) {
                let bucket = share.time / HISTORY_STEP * HISTORY_STEP;
                if let Some((work, addresses, workers)) = buckets.get_mut(&bucket) {
                    *work += u128::from(share.difficulty);
                    addresses.insert(&share.address);
                    workers.insert((&share.address, &share.worker));
                }
            }
            buckets
                .into_iter()
                .map(|(time, (work, addresses, workers))| {
                    (time, work as f64 / HISTORY_STEP as f64, addresses.len(), workers.len())
                })
                .collect()
        };

        let result = (|| -> rusqlite::Result<()> {
            let tx = conn.unchecked_transaction()?;
            for (time, hashrate, miners, workers) in &points {
                let difficulty = if time + HISTORY_STEP == end { network_difficulty } else { None };
                tx.execute(
                    "INSERT OR IGNORE INTO history (time, hashrate, miners, workers, network_difficulty)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        *time as i64,
                        hashrate,
                        *miners as i64,
                        *workers as i64,
                        difficulty.map(|d| i64::try_from(d).unwrap_or(i64::MAX))
                    ],
                )?;
            }
            tx.execute(
                "DELETE FROM history WHERE time < ?1",
                params![end.saturating_sub(HISTORY_KEEP) as i64],
            )?;
            tx.commit()
        })();
        if let Err(error) = result {
            tracing::error!(%error, "could not store the hash rate history");
        }
    }

    /// The pool's hash rate history since `since`, in points `step` seconds
    /// wide (a multiple of [`HISTORY_STEP`]), oldest first.
    pub fn history(&self, since: u64, step: u64) -> Vec<HistoryPoint> {
        let step = step.max(HISTORY_STEP);
        let conn = self.conn();
        let result = (|| -> rusqlite::Result<Vec<HistoryPoint>> {
            let mut stmt = conn.prepare(
                "SELECT (time / ?2) * ?2 AS t, AVG(hashrate), MAX(miners), MAX(workers), AVG(network_difficulty)
                 FROM history WHERE time >= ?1 GROUP BY t ORDER BY t",
            )?;
            let rows = stmt.query_map(params![since as i64, step as i64], |row| {
                Ok(HistoryPoint {
                    time: row.get::<_, i64>(0)?.max(0) as u64,
                    hashrate: row.get(1)?,
                    miners: row.get::<_, i64>(2)?.max(0) as u64,
                    workers: row.get::<_, i64>(3)?.max(0) as u64,
                    network_difficulty: row.get(4)?,
                })
            })?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "could not read the hash rate history");
            Vec::new()
        })
    }

    /// One address's hash rate over the last `span` seconds, in points
    /// `step` seconds wide, oldest first, from the shares kept. Nothing is
    /// stored for this beyond the shares.
    pub fn address_history(&self, address: &str, now: u64, span: u64, step: u64) -> Vec<(u64, f64)> {
        let step = step.max(1);
        let end = now / step * step;
        let start = end.saturating_sub(span);
        let mut buckets: BTreeMap<u64, u128> = (start..end).step_by(step as usize).map(|t| (t, 0)).collect();
        let state = self.state();
        for share in state.shares.iter().filter(|s| s.address == address && s.time >= start && s.time < end) {
            if let Some(work) = buckets.get_mut(&(share.time / step * step)) {
                *work += u128::from(share.difficulty);
            }
        }
        buckets.into_iter().map(|(t, work)| (t, work as f64 / step as f64)).collect()
    }

    /// The time of the newest share of each worker of `address`, over the last
    /// [`KEEP_SECS`].
    ///
    /// Older shares are kept while the PPLNS window needs them, so a worker
    /// that stopped days ago would otherwise stay in a miner's list for as
    /// long as the window takes to fill.
    pub fn last_shares(&self, address: &str, now: u64) -> BTreeMap<String, u64> {
        let state = self.state();
        let cutoff = now.saturating_sub(KEEP_SECS);
        let mut out = BTreeMap::new();
        for share in state.shares.iter().filter(|s| s.address == address && s.time >= cutoff) {
            let entry = out.entry(share.worker.clone()).or_insert(0);
            *entry = (*entry).max(share.time);
        }
        out
    }
}

/// The newest shares whose difficulties add up to `window`, newest first.
fn window_shares(shares: &VecDeque<ShareRecord>, window: u128) -> impl Iterator<Item = &ShareRecord> {
    let mut sum: u128 = 0;

    shares.iter().rev().take_while(move |share| {
        let needed = sum < window;
        sum += u128::from(share.difficulty);
        needed
    })
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn get_meta(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |row| row.get(0))
        .optional()
}

/// The current round from the database. A database from before the round
/// was counted starts it from the shares it kept since the pool's last block
/// (all of them while the PPLNS window is not yet full), and stores that.
fn load_round(conn: &Connection, shares: &VecDeque<ShareRecord>) -> DbResult<(u128, u64)> {
    let work = db(get_meta(conn, "round_work"))?.and_then(|v| v.parse::<u128>().ok());
    let start = db(get_meta(conn, "round_start"))?.and_then(|v| v.parse::<u64>().ok());
    if let (Some(work), Some(start)) = (work, start) {
        return Ok((work, start));
    }

    let last_block: Option<i64> = db(conn.query_row("SELECT MAX(time) FROM blocks", [], |row| row.get(0)))?;
    let since = last_block.map_or(0, |t| t.max(0) as u64);
    let work: u128 = shares
        .iter()
        .filter(|share| share.time >= since)
        .map(|share| u128::from(share.difficulty))
        .sum();
    let start = last_block.map_or_else(|| shares.iter().map(|share| share.time).min().unwrap_or(0), |t| t.max(0) as u64);

    db(set_meta(conn, "round_work", &work.to_string()))?;
    db(set_meta(conn, "round_start", &start.to_string()))?;
    Ok((work, start))
}

/// Brings a database of an earlier version up to this one: the `settled`
/// column of blocks (mature ones are settled; orphans are followed again,
/// since they may still return) and the payouts of every block.
fn migrate(conn: &Connection) -> DbResult<()> {
    let has_settled: bool = db(conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('blocks') WHERE name = 'settled'",
        [],
        |row| row.get::<_, i64>(0),
    ))? > 0;

    if !has_settled {
        db(conn.execute_batch(
            "ALTER TABLE blocks ADD COLUMN settled INTEGER NOT NULL DEFAULT 0;
             UPDATE blocks SET settled = 1 WHERE status = 'mature';",
        ))?;
    }

    let has_round: bool = db(conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('blocks') WHERE name = 'round_work'",
        [],
        |row| row.get::<_, i64>(0),
    ))? > 0;

    if !has_round {
        db(conn.execute_batch(
            "ALTER TABLE blocks ADD COLUMN round_work INTEGER;
             ALTER TABLE blocks ADD COLUMN network_difficulty INTEGER;",
        ))?;
    }

    let payouts: i64 = db(conn.query_row("SELECT COUNT(*) FROM payouts", [], |row| row.get(0)))?;
    let blocks: i64 = db(conn.query_row("SELECT COUNT(*) FROM blocks", [], |row| row.get(0)))?;
    if payouts == 0 && blocks > 0 {
        let mut stmt = db(conn.prepare("SELECT hash, paid FROM blocks"))?;
        let rows: Vec<(String, String)> =
            db(db(stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))))?.collect())?;
        for (hash, paid) in rows {
            let paid: Vec<(String, i64)> = serde_json::from_str(&paid).unwrap_or_default();
            for (address, amount) in paid {
                db(conn.execute(
                    "INSERT INTO payouts (address, hash, amount) VALUES (?1, ?2, ?3)
                     ON CONFLICT(address, hash) DO UPDATE SET amount = amount + excluded.amount",
                    params![address, hash, amount],
                ))?;
            }
        }
    }

    Ok(())
}

/// `credits` with `sign` times each of `changes` added, written in the
/// transaction `tx`. The caller keeps them once `tx` is committed.
fn change_credits(
    tx: &rusqlite::Transaction<'_>,
    credits: &HashMap<String, i64>,
    changes: &BTreeMap<String, i64>,
    sign: i64,
) -> rusqlite::Result<HashMap<String, i64>> {
    let mut changed = credits.clone();

    for (address, change) in changes {
        let credit = changed.entry(address.clone()).or_insert(0);
        *credit = credit.saturating_add(sign.saturating_mul(*change));
        tx.execute(
            "INSERT INTO credits (address, neros) VALUES (?1, ?2)
             ON CONFLICT(address) DO UPDATE SET neros = excluded.neros",
            params![address, *credit],
        )?;
    }

    Ok(changed)
}

/// Hash rates over one period.
#[derive(Debug, Default)]
pub struct Hashrates {
    /// The whole pool.
    pub pool: f64,
    /// Per address.
    pub addresses: BTreeMap<String, f64>,
    /// Per address and worker: hash rate and time of the newest share.
    pub workers: BTreeMap<(String, String), (f64, u64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(time: u64, address: &str, difficulty: u64) -> ShareRecord {
        ShareRecord {
            time,
            address: address.to_string(),
            worker: "w".to_string(),
            difficulty,
        }
    }

    fn orphaned(settled: bool) -> Verdict {
        Verdict {
            status: ORPHANED,
            confirmations: 0,
            settled,
        }
    }

    fn confirmed(confirmations: u32) -> Verdict {
        Verdict {
            status: CONFIRMED,
            confirmations,
            settled: false,
        }
    }

    #[test]
    fn the_window_takes_the_newest_shares() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(1000, "a", 100), b"sa");
        ledger.record_share(share(1001, "b", 100), b"sb");
        ledger.record_share(share(1002, "b", 100), b"sb");
        let weights = ledger.window_weights(200);
        assert_eq!(weights.len(), 1);
        assert_eq!(weights[0].address, "b");
        assert_eq!(weights[0].weight, 200);
        let weights = ledger.window_weights(1000);
        assert_eq!(weights.len(), 2);
    }

    #[test]
    fn a_found_block_moves_credits_and_an_orphan_gives_them_back() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(1000, "a", 100), b"sa");
        let mut d = Distribution::default();
        d.credits_after.insert("a".into(), 500);
        ledger.record_block(10, "h1", 1000, "a.w", &d);
        assert_eq!(ledger.credit("a"), 500);
        assert_eq!(
            ledger.open_blocks(),
            vec![OpenBlock {
                height: 10,
                hash: "h1".to_string(),
                status: PENDING.to_string()
            }]
        );
        ledger.update_block("h1", orphaned(true));
        assert_eq!(ledger.credit("a"), 0);
        assert!(ledger.open_blocks().is_empty());
        assert_eq!(ledger.blocks(10)[0].status, "orphaned");
    }

    #[test]
    fn a_credit_keeps_a_miner_in_the_split() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(1000, "a", 100), b"sa");
        let mut d = Distribution::default();
        d.credits_after.insert("a".into(), 500);
        ledger.record_block(10, "h1", 1000, "a.w", &d);
        let weights = ledger.window_weights(0);
        assert_eq!(weights.len(), 1);
        assert_eq!(weights[0].credit, 500);
        assert_eq!(weights[0].weight, 0);
    }

    #[test]
    fn credits_change_by_what_a_block_pays_and_an_orphan_takes_it_back() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(1000, "a", 100), b"sa");
        ledger.record_share(share(1000, "b", 100), b"sb");

        // Block 1 holds back 300 for a.
        let mut first = Distribution::default();
        first.credits_after.insert("a".into(), 300);
        ledger.record_block(10, "h1", 1000, "b.w", &first);
        assert_eq!(ledger.credit("a"), 300);

        // Block 2 was split while a held 300: it pays a's credit out and holds
        // back 50 for b.
        let mut second = Distribution::default();
        second.credits_before.insert("a".into(), 300);
        second.credits_after.insert("a".into(), 0);
        second.credits_after.insert("b".into(), 50);
        ledger.record_block(11, "h2", 1001, "a.w", &second);
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (0, 50));

        // Block 1 is orphaned after block 2: only its own change is undone,
        // so a has been paid 300 it was never owed, which it now owes back.
        ledger.update_block("h1", orphaned(false));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-300, 50));

        // Orphaning again changes nothing.
        ledger.update_block("h1", orphaned(false));
        assert_eq!(ledger.credit("a"), -300);

        // Block 2 orphaned too: back to the start.
        ledger.update_block("h2", orphaned(false));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (0, 0));
    }

    #[test]
    fn an_orphan_back_in_the_chain_makes_its_credit_changes_again() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(1000, "a", 100), b"sa");
        ledger.record_share(share(1000, "b", 100), b"sb");

        // Block 1 pays out a's credit of 200 and holds back 40 for b.
        let mut first = Distribution::default();
        first.credits_before.insert("a".into(), 200);
        first.credits_after.insert("a".into(), 0);
        first.credits_after.insert("b".into(), 40);
        ledger.record_block(10, "h1", 1000, "a.w", &first);
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-200, 40));

        ledger.update_block("h1", orphaned(false));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (0, 0));
        assert_eq!(ledger.open_blocks()[0].status, ORPHANED);

        // Back in the chain: the changes are made again, once.
        ledger.update_block("h1", confirmed(12));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-200, 40));
        ledger.update_block("h1", confirmed(13));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-200, 40));
        let block = &ledger.blocks(1)[0];
        assert_eq!((block.status.as_str(), block.confirmations), (CONFIRMED, 13));

        // Pending again (another block at its height, not yet deep enough)
        // leaves the credits alone.
        ledger.update_block(
            "h1",
            Verdict {
                status: PENDING,
                confirmations: 0,
                settled: false,
            },
        );
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (-200, 40));

        // A settled orphan is not followed any more.
        ledger.update_block("h1", orphaned(true));
        assert_eq!((ledger.credit("a"), ledger.credit("b")), (0, 0));
        assert!(ledger.open_blocks().is_empty());
    }

    #[test]
    fn payouts_are_found_by_address() {
        let ledger = Ledger::in_memory().unwrap();
        let mut d = Distribution::default();
        d.paid = vec![("a".into(), 700), ("b".into(), 300)];
        ledger.record_block(10, "h1", 1000, "a.w", &d);
        d.paid = vec![("a".into(), 900)];
        ledger.record_block(11, "h2", 1100, "a.w", &d);
        ledger.update_block("h1", confirmed(2));

        let a = ledger.payouts("a", 10);
        let amounts: Vec<_> = a.iter().map(|p| (p.height, p.amount, p.status.as_str())).collect();
        assert_eq!(amounts, vec![(11, 900, PENDING), (10, 700, CONFIRMED)]);
        assert_eq!(a[1].confirmations, 2);
        assert_eq!(ledger.payouts("a", 1).len(), 1);
        assert_eq!(ledger.payouts("b", 10)[0].amount, 300);
        assert!(ledger.payouts("c", 10).is_empty());

        let sums = ledger.payout_sums("a");
        assert_eq!(sums.get(PENDING), Some(&900));
        assert_eq!(sums.get(CONFIRMED), Some(&700));
        assert!(ledger.payout_sums("c").is_empty());

        let counts = ledger.block_counts();
        assert_eq!((counts.get(PENDING), counts.get(CONFIRMED)), (Some(&1), Some(&1)));
    }

    #[test]
    fn a_database_of_the_previous_version_is_brought_up_to_date() {
        let dir = std::env::temp_dir().join(format!("zecnero-pool-ledger-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pool.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE blocks (
                     height INTEGER NOT NULL, hash TEXT PRIMARY KEY, time INTEGER NOT NULL,
                     finder TEXT NOT NULL, reward INTEGER NOT NULL, fee INTEGER NOT NULL,
                     status TEXT NOT NULL, confirmations INTEGER NOT NULL,
                     paid TEXT NOT NULL, credit_changes TEXT NOT NULL);
                 INSERT INTO blocks VALUES (5, 'h5', 1, 'a.w', 10, 0, 'mature', 100, '[[\"a\",10]]', '{}');
                 INSERT INTO blocks VALUES (6, 'h6', 2, 'a.w', 10, 0, 'confirmed', 9, '[[\"a\",8]]', '{}');",
            )
            .unwrap();
        }

        let ledger = Ledger::open(&path).unwrap();
        let open: Vec<_> = ledger.open_blocks().into_iter().map(|b| b.height).collect();
        assert_eq!(open, vec![6]);
        let paid: Vec<_> = ledger.payouts("a", 10).into_iter().map(|p| p.amount).collect();
        assert_eq!(paid, vec![8, 10]);
        drop(ledger);

        // Opening it again changes nothing.
        let ledger = Ledger::open(&path).unwrap();
        assert_eq!(ledger.payouts("a", 10).len(), 2);
        drop(ledger);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_block_is_recorded_once() {
        let ledger = Ledger::in_memory().unwrap();
        let mut d = Distribution::default();
        d.credits_after.insert("a".into(), 500);
        ledger.record_block(10, "h1", 1000, "a.w", &d);
        ledger.record_block(10, "h1", 1000, "a.w", &d);
        assert_eq!(ledger.credit("a"), 500);
        assert_eq!(ledger.blocks(10).len(), 1);
    }

    #[test]
    fn pruning_keeps_the_last_day_and_the_window() {
        let ledger = Ledger::in_memory().unwrap();
        let now = 10 * KEEP_SECS;
        ledger.record_share(share(now - KEEP_SECS - 300, "old", 100), b"so");
        ledger.record_share(share(now - KEEP_SECS - 200, "a", 100), b"sa");
        ledger.record_share(share(now - KEEP_SECS - 100, "a", 100), b"sa");
        ledger.record_share(share(now - 10, "b", 100), b"sb");

        // A window of 300 needs the shares of a, which are older than a day.
        ledger.prune(now, 300);
        let weights = ledger.window_weights(1_000);
        let names: Vec<_> = weights.iter().map(|w| (w.address.as_str(), w.weight)).collect();
        assert_eq!(names, vec![("a", 200), ("b", 100)]);

        // A small window lets them go.
        ledger.prune(now, 100);
        let weights = ledger.window_weights(1_000);
        assert_eq!(weights.len(), 1);
        assert_eq!(weights[0].address, "b");
    }

    #[test]
    fn shares_survive_a_restart() {
        // A directory of its own: other tests of this process use temporary
        // paths too, and SQLite puts its -wal and -shm files next to the database.
        let dir = std::env::temp_dir().join(format!(
            "zecnero-pool-ledger-restart-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pool.sqlite");
        {
            let ledger = Ledger::open(&path).unwrap();
            ledger.record_share(share(1000, "a", 100), b"sa");
        }
        let ledger = Ledger::open(&path).unwrap();
        assert_eq!(ledger.window_weights(1000)[0].weight, 100);
        drop(ledger);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_block_ends_the_round_and_keeps_its_effort() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(1000, "a", 300), b"sa");
        ledger.record_share(share(1010, "b", 200), b"sb");
        assert_eq!(ledger.round(), (500, 1000));
        assert_eq!(ledger.luck(), (0, None));

        ledger.record_block_at(10, "h1", 1100, "a.w", &Distribution::default(), Some(1000));
        assert_eq!(ledger.round(), (0, 1100));
        let block = &ledger.blocks(1)[0];
        assert_eq!(block.effort_percent(), Some(50.0));

        ledger.record_share(share(1200, "a", 1500), b"sa");
        ledger.record_block_at(11, "h2", 1300, "a.w", &Distribution::default(), Some(1000));
        // Both rounds together: 2000 of work for 2000 of difficulty.
        assert_eq!(ledger.luck(), (2, Some(100.0)));

        // A block from before the round was counted has no effort and no say in the luck.
        ledger.record_block(12, "h3", 1400, "a.w", &Distribution::default());
        assert_eq!(ledger.blocks(1)[0].effort_percent(), None);
        assert_eq!(ledger.luck(), (2, Some(100.0)));
    }

    #[test]
    fn the_round_survives_a_restart_and_starts_from_the_kept_shares() {
        let dir = std::env::temp_dir().join(format!("zecnero-pool-ledger-round-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pool.sqlite");
        {
            let ledger = Ledger::open(&path).unwrap();
            ledger.record_share(share(1000, "a", 100), b"sa");
            ledger.record_share(share(1001, "a", 50), b"sa");
            // As a database from before the round was counted: no meta rows.
            ledger.conn().execute("DELETE FROM meta", []).unwrap();
        }
        {
            let ledger = Ledger::open(&path).unwrap();
            assert_eq!(ledger.round(), (150, 1000));
            ledger.record_share(share(1002, "a", 25), b"sa");
        }
        let ledger = Ledger::open(&path).unwrap();
        assert_eq!(ledger.round(), (175, 1000));
        drop(ledger);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_history_is_filled_from_the_kept_shares_and_then_step_by_step() {
        let ledger = Ledger::in_memory().unwrap();
        let step = HISTORY_STEP;
        // Shares in the steps starting at 0 and 2*step, none in between.
        ledger.record_share(share(10, "a", 600), b"sa");
        ledger.record_share(share(20, "b", 1200), b"sb");
        ledger.record_share(share(2 * step + 5, "a", 6000), b"sa");

        // Nothing has ended yet.
        ledger.sample_history(step - 1, Some(7));
        assert!(ledger.history(0, step).is_empty());

        // Three steps have ended: the gap is a zero, only the newest gets the difficulty.
        ledger.sample_history(3 * step + 30, Some(7_500));
        let points = ledger.history(0, step);
        assert_eq!(points.len(), 3);
        assert_eq!((points[0].time, points[0].hashrate, points[0].miners), (0, 3.0, 2));
        assert_eq!((points[1].hashrate, points[1].miners), (0.0, 0));
        assert_eq!((points[2].time, points[2].hashrate, points[2].workers), (2 * step, 10.0, 1));
        assert_eq!(points[0].network_difficulty, None);
        assert_eq!(points[2].network_difficulty, Some(7_500.0));

        // A second call in the same step adds nothing.
        ledger.sample_history(3 * step + 90, Some(1));
        assert_eq!(ledger.history(0, step).len(), 3);

        // Wider points average the steps and take the most miners.
        let wide = ledger.history(0, 3 * step);
        assert_eq!(wide.len(), 1);
        assert!((wide[0].hashrate - 13.0 / 3.0).abs() < 1e-9);
        assert_eq!(wide[0].miners, 2);

        // Old points are forgotten.
        ledger.sample_history(HISTORY_KEEP + 2 * step, None);
        assert!(ledger.history(0, step).iter().all(|p| p.time >= 2 * step));
    }

    #[test]
    fn an_address_history_counts_only_its_own_shares() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.record_share(share(100, "a", 1800), b"sa");
        ledger.record_share(share(150, "b", 9000), b"sb");
        ledger.record_share(share(1900, "a", 3600), b"sa");
        let points = ledger.address_history("a", 3600, 3600, 1800);
        assert_eq!(points, vec![(0, 1.0), (1800, 2.0)]);
    }

    #[test]
    fn a_worker_leaves_the_list_once_its_shares_are_older_than_a_day() {
        let ledger = Ledger::in_memory().unwrap();
        let now = 10 * KEEP_SECS;
        ledger.record_share(share(now - KEEP_SECS - 1, "a", 100), b"sa");   // zu alt
        ledger.record_share(share(now - 60, "a", 100), b"sa");              // frisch
        {
            let mut state = ledger.state();
            state.shares[0].worker = "alt".to_string();
            state.shares[1].worker = "neu".to_string();
        }
        let names: Vec<_> = ledger.last_shares("a", now).into_keys().collect();
        assert_eq!(names, vec!["neu".to_string()]);
        // Die Shares selbst bleiben für das PPLNS-Fenster erhalten.
        assert_eq!(ledger.window_weights(1000)[0].weight, 200);
    }
}
