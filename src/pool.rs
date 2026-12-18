//! The pool: PPLNS shares, coinbase payouts, statistics.
//!
//! Everything a solo bridge does not need lives here, so the upstream modules
//! stay close to zecnero-bridge.

pub mod api;
pub mod coinbase;
pub mod ledger;
pub mod login;
pub mod payout;
pub mod session;
pub mod tracker;
pub mod vardiff;
pub mod work;

#[cfg(test)]
pub mod test_node;

/// The pool for `config`, if it is enabled: the fee address checked against
/// the node's network and the ledger opened.
pub fn start(
    config: &crate::config::Config,
    network: crate::config::Network,
) -> Result<Option<session::PoolContext>, crate::error::BridgeError> {
    use crate::error::BridgeError;

    let pool = &config.pool;

    if !pool.enabled {
        return Ok(None);
    }

    pool.validate(Some(network))
        .map_err(|message| BridgeError::Pool(format!("{message}. Fix [pool] in the bridge config")))?;

    if config.stratum.share_difficulty.is_some() {
        tracing::warn!(
            "stratum.share_difficulty is not used by the pool: each connection has its own \
             difficulty from pool.start_difficulty"
        );
    }

    let ledger = ledger::Ledger::open(&pool.db_path).map_err(|error| {
        BridgeError::Pool(format!(
            "could not open the database {}: {error}. Check pool.db_path and that its directory exists",
            pool.db_path.display()
        ))
    })?;

    tracing::info!(
        fee_address = pool.fee_address.as_deref().unwrap_or_default(),
        fee_ppm = pool.fee_ppm,
        db = %pool.db_path.display(),
        "pool enabled: logins are payout addresses",
    );

    Ok(Some(session::PoolContext::new(
        std::sync::Arc::new(ledger),
        network,
        pool.clone(),
    )))
}

/// A pay-to-public-key-hash address of `network` over a hash of `tag` bytes,
/// for tests.
#[cfg(test)]
pub fn test_address(network: crate::config::Network, tag: u8) -> String {
    let mut script = vec![0x76, 0xa9, 0x14];
    script.extend_from_slice(&[tag; 20]);
    script.extend_from_slice(&[0x88, 0xac]);

    coinbase::script_address(&script, network).expect("a P2PKH script has an address")
}

/// The fixture template with a real transparent version 5 coinbase paying
/// `outputs`, its coinbase ID and merkle root to match, for tests.
#[cfg(test)]
pub fn test_template(outputs: &[(i64, Vec<u8>)]) -> crate::node::template::BlockTemplate {
    use crate::job::header::{merkle_root, transaction_ids, write_compact_size};
    use crate::node::template::{Hash32, HexBytes, TransactionTemplate};

    let mut template = crate::job::header::tests::template();

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0x8000_0005u32.to_le_bytes());
    bytes.extend_from_slice(&0x26a7_270au32.to_le_bytes());
    bytes.extend_from_slice(&0x5a65_6352u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&template.height.to_le_bytes());
    bytes.push(1);
    bytes.extend_from_slice(&[0; 32]);
    bytes.extend_from_slice(&[0xff; 4]);
    let height = template.height.to_le_bytes();
    bytes.extend_from_slice(&[4, 3, height[0], height[1], height[2]]);
    bytes.extend_from_slice(&[0xff; 4]);
    write_compact_size(&mut bytes, outputs.len() as u64);
    for (value, script) in outputs {
        bytes.extend_from_slice(&value.to_le_bytes());
        write_compact_size(&mut bytes, script.len() as u64);
        bytes.extend_from_slice(script);
    }
    bytes.extend_from_slice(&[0, 0, 0]);

    let txid = coinbase::Coinbase::parse(&bytes)
        .expect("the test coinbase parses")
        .txid();
    template.coinbase_txn = TransactionTemplate {
        data: HexBytes(bytes),
        hash: Hash32::from_internal_order(txid),
    };
    template.default_roots.merkle_root =
        Hash32::from_internal_order(merkle_root(&transaction_ids(&template)));

    template
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Network, PoolConfig};

    fn config(fee_address: &str, db_path: std::path::PathBuf) -> Config {
        Config {
            pool: PoolConfig {
                enabled: true,
                fee_address: Some(fee_address.to_string()),
                db_path,
                ..PoolConfig::default()
            },
            ..Config::default()
        }
    }

    #[test]
    fn a_disabled_pool_does_not_start() {
        assert!(start(&Config::default(), Network::Mainnet).unwrap().is_none());
    }

    #[test]
    fn the_fee_address_must_be_of_the_node_s_network() {
        // Not a path another test of this process uses: the ledger tests used
        // to open a file where this test made its directory.
        let dir = std::env::temp_dir().join(format!(
            "zecnero-pool-start-fee-address-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("pool.sqlite");

        let testnet = test_address(Network::Testnet, 9);
        let error = start(&config(&testnet, db.clone()), Network::Mainnet)
            .unwrap_err()
            .to_string();
        assert!(error.contains("pool.fee_address"), "{error}");

        let pool = start(&config(&testnet, db.clone()), Network::Testnet)
            .unwrap()
            .unwrap();
        assert_eq!(pool.network, Network::Testnet);
        assert!(db.exists());

        drop(pool);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_database_that_cannot_be_opened_stops_the_pool() {
        let address = test_address(Network::Mainnet, 9);
        let error = start(
            &config(&address, "/nonexistent/dir/pool.sqlite".into()),
            Network::Mainnet,
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("pool.db_path"), "{error}");
    }
}
