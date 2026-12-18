//! A pool miner's login: `ADDRESS[.worker][+DIFFICULTY]`.
//!
//! The address is what the coinbase pays, so it has to be a transparent
//! address of the node's network: a shielded one would need a proof for every
//! output, which a pool cannot make.

use thiserror::Error;

use crate::config::Network;

use super::coinbase::address_script;

/// The longest worker name.
pub const MAX_WORKER_LEN: usize = 32;

/// The worker name of a login without one.
pub const DEFAULT_WORKER: &str = "default";

/// A login the pool accepted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Login {
    /// The payout address, as the miner wrote it.
    pub address: String,

    /// The address's output script.
    pub script: Vec<u8>,

    /// The worker name, or [`DEFAULT_WORKER`].
    pub worker: String,

    /// A fixed difficulty the miner asked for with `+DIFFICULTY`, instead of
    /// variable difficulty.
    pub difficulty: Option<u64>,
}

/// Why a login was refused. The message is what the miner is answered.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum LoginError {
    /// The address is not a transparent address of the node's network.
    #[error("invalid address")]
    InvalidAddress,

    /// The worker name is empty, too long, or has other characters than
    /// `A-Z a-z 0-9 _ -`.
    #[error("invalid worker name")]
    InvalidWorker,

    /// `+DIFFICULTY` is not a positive integer, or is given twice.
    #[error("invalid difficulty")]
    InvalidDifficulty,
}

/// Reads a login, `ADDRESS[.worker][+DIFFICULTY]`; the worker and the
/// difficulty may come in either order.
pub fn parse(login: &str, network: Network) -> Result<Login, LoginError> {
    let login = login.trim();
    let end = login.find(['.', '+']).unwrap_or(login.len());
    let (address, mut rest) = login.split_at(end);

    let script = address_script(address, network).map_err(|_| LoginError::InvalidAddress)?;

    let mut worker: Option<&str> = None;
    let mut difficulty: Option<u64> = None;

    while let Some(separator) = rest.chars().next() {
        let body = &rest[1..];
        let end = body
            .find(if separator == '.' { '+' } else { '.' })
            .unwrap_or(body.len());
        let (part, next) = body.split_at(end);
        rest = next;

        if separator == '.' {
            let valid = worker.is_none()
                && (1..=MAX_WORKER_LEN).contains(&part.len())
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');

            if !valid {
                return Err(LoginError::InvalidWorker);
            }

            worker = Some(part);
        } else {
            let value = part
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0 && difficulty.is_none() && part.len() <= 20)
                .ok_or(LoginError::InvalidDifficulty)?;

            difficulty = Some(value);
        }
    }

    Ok(Login {
        address: address.to_string(),
        script,
        worker: worker.unwrap_or(DEFAULT_WORKER).to_string(),
        difficulty,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::test_address;

    #[test]
    fn an_address_alone_is_the_default_worker_at_variable_difficulty() {
        let address = test_address(Network::Mainnet, 1);
        let login = parse(&address, Network::Mainnet).unwrap();

        assert_eq!(login.address, address);
        assert_eq!(login.worker, DEFAULT_WORKER);
        assert_eq!(login.difficulty, None);
        assert_eq!(
            login.script,
            address_script(&address, Network::Mainnet).unwrap()
        );
    }

    #[test]
    fn a_worker_and_a_difficulty_are_read_in_either_order() {
        let address = test_address(Network::Mainnet, 2);

        for text in [
            format!("{address}.rig-01_a+50000"),
            format!("{address}+50000.rig-01_a"),
        ] {
            let login = parse(&text, Network::Mainnet).unwrap();
            assert_eq!(login.address, address);
            assert_eq!(login.worker, "rig-01_a");
            assert_eq!(login.difficulty, Some(50000));
        }

        let login = parse(&format!("{address}+7"), Network::Mainnet).unwrap();
        assert_eq!(login.worker, DEFAULT_WORKER);
        assert_eq!(login.difficulty, Some(7));
    }

    #[test]
    fn an_address_of_another_network_or_none_is_refused() {
        let testnet = test_address(Network::Testnet, 3);

        assert_eq!(
            parse(&testnet, Network::Mainnet),
            Err(LoginError::InvalidAddress)
        );
        assert!(parse(&testnet, Network::Regtest).is_ok());

        for text in ["", "x", "nu1abcdef", ".worker", "N1notbase58check0OIl"] {
            assert_eq!(
                parse(text, Network::Mainnet),
                Err(LoginError::InvalidAddress),
                "{text}"
            );
        }
    }

    #[test]
    fn bad_worker_names_and_difficulties_are_refused() {
        let address = test_address(Network::Mainnet, 4);
        let worker = |suffix: &str| parse(&format!("{address}{suffix}"), Network::Mainnet);

        assert!(worker(&format!(".{}", "w".repeat(MAX_WORKER_LEN))).is_ok());

        for suffix in [
            ".",
            &format!(".{}", "w".repeat(MAX_WORKER_LEN + 1)),
            ".a b",
            ".a/b",
            ".rig.two",
            ".a.b",
            ".ä",
        ] {
            assert_eq!(worker(suffix), Err(LoginError::InvalidWorker), "{suffix}");
        }

        for suffix in ["+", "+0", "+-5", "+1e3", "+99999999999999999999999", "+5+6"] {
            assert_eq!(
                worker(suffix),
                Err(LoginError::InvalidDifficulty),
                "{suffix}"
            );
        }
    }
}
