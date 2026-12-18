//! Reading, changing and re-hashing a transparent version 5 coinbase.
//!
//! Adapted from `src/devfee.rs` of `hempy420/fkfc-zecnero-bridge`
//! (MIT OR Apache-2.0, as upstream zecnero-bridge): the parser, the serializer,
//! the ZIP 244 transaction ID and base58check decoding are that code's.
//!
//! The authorizing data of a transparent coinbase does not cover its outputs,
//! so changing outputs leaves `authdataroot`, and with it
//! `blockcommitmentshash`, unchanged: only the transaction ID and the merkle
//! root move.

use blake2b_simd::Params;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::config::Network;
use crate::job::header::write_compact_size;

/// Mainnet base58check prefixes (zcash_protocol as vendored by zecnerod).
const MAINNET_P2PKH: [u8; 2] = [0x0b, 0xd3];
const MAINNET_P2SH: [u8; 2] = [0x0b, 0xd8];

/// Testnet and Regtest prefixes.
const TESTNET_P2PKH: [u8; 2] = [0x19, 0xc4];
const TESTNET_P2SH: [u8; 2] = [0x19, 0x59];

/// The header of a version 5 transaction: `fOverwintered` set, version 5.
const V5_HEADER: u32 = 0x8000_0005;

/// Why a coinbase could not be read or an address not used.
#[derive(Debug, Error, Eq, PartialEq, Clone)]
pub enum CoinbaseError {
    /// The address is not a transparent address of the network.
    #[error("{0} is not a transparent address of this network")]
    BadAddress(String),

    /// The coinbase could not be read as a version 5 transparent transaction.
    #[error("the node's coinbase is not a plain version 5 transparent transaction: {0}")]
    Unsupported(&'static str),
}

/// The output script of a transparent address of `network`.
pub fn address_script(address: &str, network: Network) -> Result<Vec<u8>, CoinbaseError> {
    let bad = || CoinbaseError::BadAddress(address.to_string());
    let bytes = base58check_decode(address).ok_or_else(bad)?;

    if bytes.len() != 22 {
        return Err(bad());
    }

    let (p2pkh, p2sh) = match network {
        Network::Mainnet => (MAINNET_P2PKH, MAINNET_P2SH),
        Network::Testnet | Network::Regtest => (TESTNET_P2PKH, TESTNET_P2SH),
    };

    let prefix = [bytes[0], bytes[1]];
    let hash = &bytes[2..];

    if prefix == p2pkh {
        let mut script = vec![0x76, 0xa9, 0x14];
        script.extend_from_slice(hash);
        script.extend_from_slice(&[0x88, 0xac]);
        Ok(script)
    } else if prefix == p2sh {
        let mut script = vec![0xa9, 0x14];
        script.extend_from_slice(hash);
        script.push(0x87);
        Ok(script)
    } else {
        Err(bad())
    }
}

/// Decodes base58check, returning the payload without its checksum.
pub fn base58check_decode(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

    if text.is_empty() || text.len() > 128 {
        return None;
    }

    let mut bytes: Vec<u8> = Vec::new();

    for character in text.bytes() {
        let mut carry = ALPHABET.iter().position(|&a| a == character)? as u32;

        for byte in bytes.iter_mut().rev() {
            carry += u32::from(*byte) * 58;
            *byte = (carry & 0xff) as u8;
            carry >>= 8;
        }

        while carry > 0 {
            bytes.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }

    let zeros = text.bytes().take_while(|&b| b == b'1').count();
    let mut decoded = vec![0u8; zeros];
    decoded.extend_from_slice(&bytes);

    if decoded.len() < 4 {
        return None;
    }

    let (payload, checksum) = decoded.split_at(decoded.len() - 4);
    let digest = Sha256::digest(Sha256::digest(payload));

    (digest[..4] == *checksum).then(|| payload.to_vec())
}

/// Encodes base58check, for tests and for addresses the pool shows.
pub fn base58check_encode(payload: &[u8]) -> String {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

    let digest = Sha256::digest(Sha256::digest(payload));
    let mut data = payload.to_vec();
    data.extend_from_slice(&digest[..4]);

    let zeros = data.iter().take_while(|&&b| b == 0).count();
    let mut digits: Vec<u8> = Vec::new();

    for &byte in &data {
        let mut carry = u32::from(byte);
        for digit in digits.iter_mut() {
            carry += u32::from(*digit) << 8;
            *digit = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }

    let mut out = String::new();
    for _ in 0..zeros {
        out.push('1');
    }
    for digit in digits.iter().rev() {
        out.push(ALPHABET[*digit as usize] as char);
    }
    out
}

/// A version 5 coinbase with transparent parts only.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Coinbase {
    /// header, nVersionGroupId, nConsensusBranchId, nLockTime, nExpiryHeight.
    header: [u8; 20],

    /// Each input's 36-byte outpoint, script and 4-byte sequence.
    inputs: Vec<([u8; 36], Vec<u8>, [u8; 4])>,

    /// Each output's value and script.
    pub outputs: Vec<(i64, Vec<u8>)>,
}

/// A cursor over a transaction's bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], CoinbaseError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&end| end <= self.bytes.len())
            .ok_or(CoinbaseError::Unsupported("truncated"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn compact_size(&mut self) -> Result<u64, CoinbaseError> {
        let first = self.take(1)?[0];
        let value = match first {
            0xfd => u64::from(u16::from_le_bytes(self.take(2)?.try_into().expect("2"))),
            0xfe => u64::from(u32::from_le_bytes(self.take(4)?.try_into().expect("4"))),
            0xff => u64::from_le_bytes(self.take(8)?.try_into().expect("8")),
            small => u64::from(small),
        };
        Ok(value)
    }

    fn script(&mut self) -> Result<Vec<u8>, CoinbaseError> {
        let len = self.compact_size()?;
        if len > 10_000 {
            return Err(CoinbaseError::Unsupported("script too long"));
        }
        Ok(self.take(len as usize)?.to_vec())
    }
}

impl Coinbase {
    /// Parses a serialized coinbase.
    pub fn parse(bytes: &[u8]) -> Result<Self, CoinbaseError> {
        let mut reader = Reader { bytes, at: 0 };
        let header: [u8; 20] = reader.take(20)?.try_into().expect("20 bytes");

        if u32::from_le_bytes(header[0..4].try_into().expect("4")) != V5_HEADER {
            return Err(CoinbaseError::Unsupported("not version 5"));
        }

        let input_count = reader.compact_size()?;
        if input_count != 1 {
            return Err(CoinbaseError::Unsupported("not exactly one input"));
        }

        let mut inputs = Vec::new();
        for _ in 0..input_count {
            let outpoint: [u8; 36] = reader.take(36)?.try_into().expect("36 bytes");
            let script = reader.script()?;
            let sequence: [u8; 4] = reader.take(4)?.try_into().expect("4 bytes");
            inputs.push((outpoint, script, sequence));
        }

        let output_count = reader.compact_size()?;
        if output_count == 0 || output_count > 10_000 {
            return Err(CoinbaseError::Unsupported("output count"));
        }

        let mut outputs = Vec::new();
        for _ in 0..output_count {
            let value = i64::from_le_bytes(reader.take(8)?.try_into().expect("8 bytes"));
            let script = reader.script()?;
            outputs.push((value, script));
        }

        // nSpendsSapling = 0, nOutputsSapling = 0, nActionsOrchard = 0, and nothing after.
        if reader.take(3)? != [0, 0, 0] || reader.at != bytes.len() {
            return Err(CoinbaseError::Unsupported("has shielded parts"));
        }

        Ok(Self {
            header,
            inputs,
            outputs,
        })
    }

    /// The serialized transaction.
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = self.header.to_vec();
        write_compact_size(&mut out, self.inputs.len() as u64);
        for (outpoint, script, sequence) in &self.inputs {
            out.extend_from_slice(outpoint);
            write_compact_size(&mut out, script.len() as u64);
            out.extend_from_slice(script);
            out.extend_from_slice(sequence);
        }
        write_compact_size(&mut out, self.outputs.len() as u64);
        for (value, script) in &self.outputs {
            out.extend_from_slice(&value.to_le_bytes());
            write_compact_size(&mut out, script.len() as u64);
            out.extend_from_slice(script);
        }
        out.extend_from_slice(&[0, 0, 0]);
        out
    }

    /// The ZIP 244 transaction ID, in internal (header) byte order.
    pub fn txid(&self) -> [u8; 32] {
        let header_digest = blake2b(b"ZTxIdHeadersHash", &self.header);

        let prevouts: Vec<u8> = self.inputs.iter().flat_map(|(o, _, _)| *o).collect();
        let sequences: Vec<u8> = self.inputs.iter().flat_map(|(_, _, s)| *s).collect();
        let mut outputs = Vec::new();
        for (value, script) in &self.outputs {
            outputs.extend_from_slice(&value.to_le_bytes());
            write_compact_size(&mut outputs, script.len() as u64);
            outputs.extend_from_slice(script);
        }

        let mut transparent = Vec::with_capacity(96);
        transparent.extend_from_slice(&blake2b(b"ZTxIdPrevoutHash", &prevouts));
        transparent.extend_from_slice(&blake2b(b"ZTxIdSequencHash", &sequences));
        transparent.extend_from_slice(&blake2b(b"ZTxIdOutputsHash", &outputs));
        let transparent_digest = blake2b(b"ZTxIdTranspaHash", &transparent);

        let sapling_digest = blake2b(b"ZTxIdSaplingHash", &[]);
        let orchard_digest = blake2b(b"ZTxIdOrchardHash", &[]);

        let mut personal = *b"ZcashTxHash_\0\0\0\0";
        personal[12..16].copy_from_slice(&self.header[8..12]);

        let mut all = Vec::with_capacity(128);
        all.extend_from_slice(&header_digest);
        all.extend_from_slice(&transparent_digest);
        all.extend_from_slice(&sapling_digest);
        all.extend_from_slice(&orchard_digest);

        blake2b(&personal, &all)
    }
}

/// BLAKE2b-256 with a 16-byte personalization.
fn blake2b(personal: &[u8], data: &[u8]) -> [u8; 32] {
    let hash = Params::new().hash_length(32).personal(personal).hash(data);
    hash.as_bytes().try_into().expect("32 bytes")
}

/// The address of a P2PKH or P2SH output script, for showing payouts.
pub fn script_address(script: &[u8], network: Network) -> Option<String> {
    let (p2pkh, p2sh) = match network {
        Network::Mainnet => (MAINNET_P2PKH, MAINNET_P2SH),
        Network::Testnet | Network::Regtest => (TESTNET_P2PKH, TESTNET_P2SH),
    };

    let (prefix, hash) = match script {
        [0x76, 0xa9, 0x14, hash @ .., 0x88, 0xac] if hash.len() == 20 => (p2pkh, hash),
        [0xa9, 0x14, hash @ .., 0x87] if hash.len() == 20 => (p2sh, hash),
        _ => return None,
    };

    let mut payload = prefix.to_vec();
    payload.extend_from_slice(hash);
    Some(base58check_encode(&payload))
}
