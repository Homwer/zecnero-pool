//! `zecnero-bridge` serves Zecnero block templates to RandomX miners.
//!
//! It polls `zecnerod` for a block template, assembles the 140-byte
//! proof-of-work input of specification section 5.4.3, serves it to a miner as
//! a stratum job, and turns a winning nonce back into a block for
//! `submitblock`.
//!
//! The two interfaces are written down in `docs/plans/bridge-node-contract.md`
//! and `docs/plans/bridge-miner-contract.md`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::config::{Config, MiningConfig, Network, StratumConfig};
use crate::error::BridgeError;
use crate::job::header::{self, HeaderPrefix, EXTRA_NONCE_LEN};
use crate::job::{share_target, JobStore, Work};
use crate::node::template::{self, BlockTemplate};
use crate::node::{NodeClient, NodeError, ProposalOutcome};
use crate::pow::Verifier;
use crate::stratum::messages::Algorithm;
use crate::stratum::Server;

pub mod config;
pub mod error;
pub mod job;
pub mod node;
pub mod pool;
pub mod pow;
pub mod stratum;
pub mod tls;

#[cfg(test)]
mod tests;

/// Runs the bridge until it is interrupted, or until the listener or the
/// template task stops.
///
/// Only an interrupt is a success. Everything else is an error, so that a
/// process supervisor restarts a bridge that can no longer do its job. A node
/// that is starting, unreachable or still syncing is waited for, not an error.
pub async fn run(config: Config) -> Result<(), BridgeError> {
    // A bridge that cannot recompute a share's proof of work would have to take
    // the miner's word for it, so the RandomX library is checked first.
    let verifier = Verifier::start()?;
    let node = Arc::new(NodeClient::new(&config.node)?);

    let (keep_jobs, per_connection) = config.stratum.job_limits();

    if keep_jobs != config.stratum.keep_jobs {
        tracing::warn!(
            "keep_jobs = {} must be larger than max_connections = {}, with room for {per_connection} \
             jobs per connection: keeping {keep_jobs}. Set keep_jobs = {keep_jobs} or more in the \
             config file",
            config.stratum.keep_jobs,
            config.stratum.max_connections,
        );
    }

    let store = Arc::new(Mutex::new(
        JobStore::new(keep_jobs, per_connection).with_nonce_cap(config.stratum.max_nonces_per_job),
    ));
    let (work_tx, work_rx) = watch::channel(None);

    let listen_addr = config.stratum.listen_addr;
    let listener =
        TcpListener::bind(listen_addr)
            .await
            .map_err(|source| BridgeError::StratumBind {
                addr: listen_addr,
                source,
            })?;
    tracing::info!(
        "Listening for miners on {}",
        listener.local_addr().unwrap_or(listen_addr)
    );

    let tls = match &config.stratum.tls_listen_addr {
        None => None,
        Some(addr) => {
            let (Some(cert), Some(key)) = (&config.stratum.tls_cert, &config.stratum.tls_key) else {
                return Err(BridgeError::Tls("stratum.tls_listen_addr needs tls_cert and tls_key".to_string()));
            };
            let tls = Arc::new(tls::Tls::new(cert.clone(), key.clone()).map_err(BridgeError::Tls)?);
            let listener = TcpListener::bind(addr)
                .await
                .map_err(|source| BridgeError::StratumBind { addr: *addr, source })?;
            tracing::info!("Listening for miners over TLS on {}", listener.local_addr().unwrap_or(*addr));
            Some((listener, tls))
        }
    };

    let network = tokio::select! {
        result = wait_for_network(&node, &config) => result?,
        result = tokio::signal::ctrl_c() => {
            result?;
            tracing::info!("interrupted, shutting down");
            return Ok(());
        }
    };

    let mut server = Server::new(
        store.clone(),
        work_rx,
        node.clone(),
        config.stratum.clone(),
        verifier.clone(),
    );

    if let Some(pool) = pool::start(&config, network)? {
        server = server.with_pool(pool);
    }

    let pool = server.pool.clone();
    let server = Arc::new(server);

    if let Some(pool) = &pool {
        let api = pool::api::bind(pool.config.api_listen).await?;
        tokio::spawn(pool::api::serve(api, pool.clone(), work_tx.subscribe()));
        tokio::spawn(pool::tracker::run(node.clone(), pool.clone(), work_tx.subscribe()));
    }

    let templates = tokio::spawn(template_task(
        node,
        network,
        config.mining.clone(),
        config.stratum.clone(),
        work_tx,
        store,
        verifier,
        pool,
    ));

    if let Some((listener, tls)) = tls {
        let server = server.clone();
        tokio::spawn(async move {
            if let Err(error) = stratum::serve_tls(listener, server, tls).await {
                tracing::error!(%error, "the TLS listener stopped");
            }
        });
    }

    tokio::select! {
        result = stratum::serve(listener, server) => result?,
        result = templates => {
            if let Err(error) = result {
                tracing::error!(%error, "the template task panicked");
            }

            // A bridge without a template task serves the work it already has
            // and nothing else, which a supervisor started with
            // `Restart=on-failure` only notices if this is a failure.
            return Err(BridgeError::TemplateTaskStopped);
        }
        result = tokio::signal::ctrl_c() => {
            result?;
            tracing::info!("interrupted, shutting down");
        }
    }

    Ok(())
}

/// Asks the node which network it is on, and checks it against
/// `node.network` if the configuration names one.
///
/// The network fixes the proof-of-work limit the bridge holds templates to,
/// so this is the first call the bridge makes.
pub async fn connect(
    node: &NodeClient,
    configured: Option<Network>,
) -> Result<Network, BridgeError> {
    let (network, info) = node.detect_network().await?;

    if let Some(configured) = configured {
        if configured != network {
            return Err(BridgeError::NetworkMismatch {
                configured,
                node: network,
            });
        }
    }

    tracing::info!(
        "Connected to zecnerod at {}: {network}, height {}",
        node.url(),
        info.blocks,
    );

    Ok(network)
}

/// Waits for the node to answer, and returns its network.
///
/// A node that is not running yet, or refuses the credentials, is asked again
/// every `retry_interval_secs`, saying why each time. A node on the wrong
/// network, or one the bridge does not understand, stops the bridge.
async fn wait_for_network(node: &NodeClient, config: &Config) -> Result<Network, BridgeError> {
    loop {
        match connect(node, config.node.network).await {
            Ok(network) => return Ok(network),
            Err(BridgeError::Node(NodeError::UnknownChain(chain))) => {
                return Err(NodeError::UnknownChain(chain).into())
            }
            Err(BridgeError::Node(error)) => log_node_not_ready(&error),
            Err(error) => return Err(error),
        }

        sleep_secs(config.mining.retry_interval_secs).await;
    }
}

/// Says, in one line, why the node has no work yet.
fn log_node_not_ready(error: &NodeError) {
    match error {
        NodeError::Unreachable { url, reason } => {
            tracing::warn!("Waiting for zecnerod at {url}: {reason}");
        }
        error => tracing::warn!("{error}"),
    }
}

/// Says how far the node has synced, in the line
/// `Waiting for node to sync: height X / Y (Z%)`, or that it has synced and
/// its mempool has not started yet.
async fn log_sync_progress(node: &NodeClient, error: &NodeError) {
    match node.blockchain_info().await {
        Ok(info) => tracing::info!(
            "{}",
            info.sync_state(error.is_mempool_inactive()).waiting_line()
        ),
        Err(error) => log_node_not_ready(&error),
    }
}

/// Fetches one template, assembles its block, and asks the node whether the
/// block is well formed.
///
/// Proposal mode does not check proof of work, so this tests the bridge's
/// header serialization against the node's without any mining. See
/// `docs/plans/bridge-node-contract.md` section 9.
///
/// A rejection is an error, so that the check can gate the work it is meant to
/// gate: the node's reason is logged and carried in
/// [`BridgeError::ProposalRejected`], and the binary exits non-zero. A node
/// that is still syncing is [`BridgeError::Syncing`], with its progress.
pub async fn check_template(config: &Config) -> Result<(), BridgeError> {
    let node = NodeClient::new(&config.node)?;
    let network = connect(&node, config.node.network).await?;

    let template = match node.block_template(None).await {
        Ok(template) => template,
        Err(error) if error.is_syncing() => {
            let status = match node.blockchain_info().await {
                Ok(info) => info.sync_state(error.is_mempool_inactive()).status(),
                Err(_) => format!("Node is still syncing ({error})"),
            };

            return Err(BridgeError::Syncing { status });
        }
        Err(error) => return Err(error.into()),
    };

    tracing::info!(
        %network,
        height = template.height,
        transactions = template.transactions.len(),
        previous_block = %template.previous_block_hash,
        "fetched a template",
    );

    let target = header::check_template(&template, network)?;
    tracing::info!(target = %format_args!("{target:#x}"), "the template agrees with itself");
    log_algorithm(&template, None);

    let prefix = HeaderPrefix::new(&template, [0u8; EXTRA_NONCE_LEN])?;
    let pow_input = *prefix.job_blob()?;
    let block = header::serialize_block(&pow_input, &template);

    tracing::info!(
        bytes = block.len(),
        block = %hex::encode(reversed(header::block_hash(&pow_input))),
        "assembled the block",
    );

    match node.propose_block(&hex::encode(&block)).await? {
        ProposalOutcome::Valid => {
            tracing::info!("the node accepted the proposal: the assembled block is well formed");
            Ok(())
        }
        ProposalOutcome::Rejected(reason) => {
            tracing::error!(%reason, "the node rejected the proposal");
            Err(BridgeError::ProposalRejected(reason))
        }
    }
}

/// Keeps the current work up to date with the node.
///
/// A failure here is not fatal: the node may be starting, syncing, or without a
/// miner address, and the bridge waits it out rather than exiting under a
/// process supervisor.
async fn template_task(
    node: Arc<NodeClient>,
    network: Network,
    mining: MiningConfig,
    stratum: StratumConfig,
    work_tx: watch::Sender<Option<Arc<Work>>>,
    store: Arc<Mutex<JobStore>>,
    verifier: Verifier,
    pool: Option<Arc<pool::session::PoolContext>>,
) {
    let mut seeds: HashMap<u32, [u8; 32]> = HashMap::new();
    let mut prepared: Option<(Algorithm, [u8; 32])> = None;
    let mut long_poll_id: Option<String> = None;
    let mut previous_tip: Option<[u8; 32]> = None;
    let mut generation: u64 = 0;
    let mut algorithm: Option<Algorithm> = None;
    let mut waiting_for_sync = false;

    // A pool rebuilds its work every `refresh_secs` as well, so that the
    // coinbase follows the PPLNS window between templates.
    let refresh = pool
        .as_ref()
        .map(|pool| Duration::from_secs(pool.config.refresh_secs.max(1)));

    loop {
        let sent = long_poll_id.clone();
        let (result, refreshed) = next_template(&node, sent.as_deref(), refresh).await;
        let template = match result {
            Ok(template) => template,
            // The node holds a long poll until there is new work, so reaching the bridge's own
            // deadline is a quiet chain, not a failure.
            Err(NodeError::LongPollDeadline(seconds)) => {
                tracing::info!(seconds, "no new work from the node, asking again");
                continue;
            }
            Err(error) if error.is_syncing() => {
                waiting_for_sync = true;
                log_sync_progress(&node, &error).await;
                sleep_secs(mining.retry_interval_secs).await;
                continue;
            }
            Err(error) => {
                log_node_not_ready(&error);
                sleep_secs(mining.retry_interval_secs).await;
                continue;
            }
        };

        if std::mem::take(&mut waiting_for_sync) {
            tracing::info!("Node synced, serving work at height {}", template.height);
        }

        let repeated =
            !refreshed && mining.long_poll && sent.is_some() && sent == template.long_poll_id;

        long_poll_id = if mining.long_poll {
            template.long_poll_id.clone()
        } else {
            None
        };

        // A node that long polls holds the call open until the template is
        // stale. One that answers a long poll without a `longpollid` returns
        // at once, so the bridge has to pace itself or it spins on the node.
        let unpaced = mining.long_poll && long_poll_id.is_none();

        if unpaced {
            tracing::warn!(
                "the node's template has no longpollid, polling every {} seconds instead",
                mining.poll_interval_secs,
            );
        }

        match build_work(
            &node,
            network,
            template,
            &mut seeds,
            &stratum,
            generation + 1,
            pool.as_deref(),
        )
        .await
        {
            Ok(work) => {
                generation += 1;
                log_algorithm(&work.template, algorithm);
                algorithm = Some(work.algorithm);

                // The share check's machine is built as soon as the algorithm
                // or key changes, so the first share on new work does not wait
                // for a cache.
                if prepared != Some((work.algorithm, work.seed_hash)) {
                    verifier.prepare(work.algorithm, work.seed_hash);
                    prepared = Some((work.algorithm, work.seed_hash));
                }

                let tip = work.template.previous_block_hash.internal_order();
                let tip_changed = previous_tip.is_some_and(|previous| previous != tip);
                previous_tip = Some(tip);

                // Only a new tip makes old jobs worthless: a pool's refresh
                // pays differently, but a block from an older job is as good.
                if tip_changed || (!refreshed && work.template.submit_old == Some(false)) {
                    store
                        .lock()
                        .expect("job store lock is never poisoned")
                        .retire_before(generation);
                }

                tracing::info!(
                    height = work.template.height,
                    transactions = work.template.transactions.len(),
                    tip_changed,
                    refreshed,
                    "new work",
                );

                if work_tx.send(Some(Arc::new(work))).is_err() {
                    return;
                }
            }
            Err(error) => {
                tracing::error!("{error}");
                sleep_secs(mining.retry_interval_secs).await;
                continue;
            }
        }

        if !mining.long_poll || repeated || unpaced {
            let pause = Duration::from_secs(mining.poll_interval_secs);
            tokio::time::sleep(refresh.map_or(pause, |refresh| pause.min(refresh))).await;
        }
    }
}

/// The node's next template, and whether it is a pool's refresh.
///
/// Without `refresh` this is the node's answer to `long_poll_id`. With it, a
/// long poll the node has not answered after `refresh` is given up and the
/// current template asked for instead.
async fn next_template(
    node: &NodeClient,
    long_poll_id: Option<&str>,
    refresh: Option<Duration>,
) -> (Result<BlockTemplate, NodeError>, bool) {
    let (Some(refresh), Some(id)) = (refresh, long_poll_id) else {
        return (node.block_template(long_poll_id).await, false);
    };

    tokio::select! {
        result = node.block_template(Some(id)) => (result, false),
        () = tokio::time::sleep(refresh) => (node.block_template(None).await, true),
    }
}

/// Turns a template into work, fetching the RandomX key if it is not cached.
///
/// A pool splits the template's coinbase among its miners, once the node
/// accepts the split block as a proposal (see [`pool::work::prepare`]).
async fn build_work(
    node: &NodeClient,
    network: Network,
    template: BlockTemplate,
    seeds: &mut HashMap<u32, [u8; 32]>,
    stratum: &StratumConfig,
    generation: u64,
    pool: Option<&pool::session::PoolContext>,
) -> Result<Work, BridgeError> {
    let network_target = header::check_template(&template, network)?;
    let algorithm = template
        .algorithm()
        .map_err(header::AssemblyError::UnknownAlgorithm)?;
    let seed_hash = seed_hash(node, &template, seeds).await?;

    let (template, distribution) = match pool {
        Some(pool) => pool::work::prepare(node, pool, template, network_target, network).await,
        None => (template, None),
    };

    Ok(Work {
        algorithm,
        seed_hash,
        network_target,
        share_target: share_target(network_target, stratum.share_difficulty),
        generation,
        template: Arc::new(template),
        distribution,
    })
}

/// Logs a template's algorithm when it differs from the previous work's
/// (`previous`), or on the first template: the switch to `rx/zecnero2` at NU2
/// and back after a reorganization below it, and a node that predates NU2.
fn log_algorithm(template: &BlockTemplate, previous: Option<Algorithm>) {
    let Ok(algorithm) = template.algorithm() else {
        return;
    };

    if previous == Some(algorithm) {
        return;
    }

    if template.algo.is_none() {
        tracing::warn!(
            height = template.height,
            "the node's template has no algo field, so the node predates NU2: serving rx/zecnero. \
             Update zecnerod before NU2, or it stops following the network there",
        );
    } else if previous.is_some() {
        tracing::info!(
            height = template.height,
            %algorithm,
            "the node's proof-of-work algorithm changed: new jobs are {algorithm}",
        );
    } else {
        tracing::info!(height = template.height, %algorithm, "proof-of-work algorithm");
    }
}

/// The RandomX key for a template's height (specification section 5.4.2).
///
/// The key is the hash of the block at `s(height)`, so the chain is what says
/// whether a key is right. The node's own `seedhash` is checked against that
/// block's hash and used once it agrees; without a `seedhash` the block's hash
/// is the key. While `getblockhash` fails, the node's key is used unchecked and
/// the check is retried on every template until the call answers.
///
/// A node that disagrees about either the seed height or the key is refused
/// rather than followed. Mining under the wrong key produces a miner that runs
/// and never lands a block, which no other part of the system would report.
///
/// `seeds` caches keys by seed height across calls; a pool serving the same
/// node keeps one for as long as it runs.
pub async fn seed_hash(
    node: &NodeClient,
    template: &BlockTemplate,
    seeds: &mut HashMap<u32, [u8; 32]>,
) -> Result<[u8; 32], BridgeError> {
    let height = template::seed_height(template.height);

    if let Some(node_height) = template.seed_height {
        if node_height != height {
            return Err(BridgeError::SeedHeightMismatch {
                block: template.height,
                node: node_height,
                bridge: height,
            });
        }
    }

    let Some(seed_hash) = template.seed_hash else {
        return block_key(node, height, seeds).await;
    };

    // A node that is consistently wrong contradicts nothing: one that sends
    // the key in display order sends the same wrong key every time. Only the
    // block it must be the hash of can tell the two apart.
    let key = match block_key(node, height, seeds).await {
        Ok(key) => key,
        Err(error) => {
            // Deliberately not fail-closed: a `getblockhash` outage must not
            // stop a bridge that is mining, even though it means trusting a
            // key nothing has checked until the call works again.
            tracing::warn!(
                %error,
                seed_height = height,
                "could not check the node's RandomX key against the chain, using it unchecked",
            );

            return Ok(seed_hash.0);
        }
    };

    if key != seed_hash.0 {
        return Err(BridgeError::SeedHashMismatch {
            height,
            block_hash: hex::encode(key),
            template: hex::encode(seed_hash.0),
        });
    }

    Ok(seed_hash.0)
}

/// The hash of the block at `height`, in the order RandomX consumes it.
///
/// Cached by seed height, so the node is asked once per epoch: the seed block
/// is at least 64 blocks below the tip and the reorganization limit of
/// specification section 8.1 is 20, so a cached hash can never be replaced.
async fn block_key(
    node: &NodeClient,
    height: u32,
    seeds: &mut HashMap<u32, [u8; 32]>,
) -> Result<[u8; 32], BridgeError> {
    if let Some(seed_hash) = seeds.get(&height) {
        return Ok(*seed_hash);
    }

    // `getblockhash` prints in display order; the key is the same bytes
    // reversed (specification section 5.4.2).
    let seed_hash = node.block_hash(height).await?.internal_order();
    seeds.insert(height, seed_hash);

    tracing::info!(
        seed_height = height,
        seed_hash = %hex::encode(seed_hash),
        "fetched a RandomX key",
    );

    Ok(seed_hash)
}

/// Waits for a number of seconds.
async fn sleep_secs(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

/// Reverses 32 bytes, to print an internal-order value the way the node would.
fn reversed(mut bytes: [u8; 32]) -> [u8; 32] {
    bytes.reverse();

    bytes
}
