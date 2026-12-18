//! Stratum over TLS: the certificate and key from PEM files, read again when
//! the certificate file changes, so a renewed certificate (Let's Encrypt every
//! 60 to 90 days) is used without a restart.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::TlsAcceptor;

/// How often at most the certificate file is looked at for a change.
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// The TLS side of the stratum listener.
pub struct Tls {
    cert: PathBuf,
    key: PathBuf,
    state: Mutex<State>,
}

struct State {
    acceptor: TlsAcceptor,
    modified: Option<SystemTime>,
    checked: Instant,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// Reads the certificate chain and the key and builds an acceptor.
pub fn load(cert: &Path, key: &Path) -> Result<TlsAcceptor, String> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|error| format!("{}: {error}", cert.display()))?
        .collect::<Result<_, _>>()
        .map_err(|error| format!("{}: {error}", cert.display()))?;
    if chain.is_empty() {
        return Err(format!("{}: no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|error| format!("{}: {error}", key.display()))?;

    // ring rather than aws-lc-rs: no C toolchain beyond what RandomX needs. Deprecated only for
    // lacking post-quantum key exchange, which xmrig (OpenSSL 3.0) does not offer anyway.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|error| error.to_string())?;

    Ok(TlsAcceptor::from(Arc::new(config)))
}

impl Tls {
    /// Loads `cert` and `key`. Fails if they cannot be read or do not match,
    /// so a broken setup stops the bridge at the start rather than later.
    pub fn new(cert: PathBuf, key: PathBuf) -> Result<Self, String> {
        let acceptor = load(&cert, &key)?;
        let modified = modified(&cert);
        Ok(Self {
            cert,
            key,
            state: Mutex::new(State {
                acceptor,
                modified,
                checked: Instant::now(),
            }),
        })
    }

    /// The acceptor for the next connection. Every [`CHECK_EVERY`] it looks
    /// whether the certificate file changed and loads it again. A file that
    /// cannot be loaded keeps the old certificate, with an error in the log.
    pub fn acceptor(&self) -> TlsAcceptor {
        let mut state = self.state.lock().expect("tls lock is never poisoned");
        if state.checked.elapsed() >= CHECK_EVERY {
            state.checked = Instant::now();
            let now = modified(&self.cert);
            if now != state.modified {
                match load(&self.cert, &self.key) {
                    Ok(acceptor) => {
                        state.acceptor = acceptor;
                        state.modified = now;
                        tracing::info!(cert = %self.cert.display(), "loaded the renewed TLS certificate");
                    }
                    Err(error) => {
                        tracing::error!(%error, "could not load the renewed TLS certificate, keeping the old one");
                    }
                }
            }
        }
        state.acceptor.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A self-signed certificate and key from the openssl command, or None
    /// where it is missing (the test then checks nothing).
    fn self_signed(dir: &Path, name: &str) -> Option<(PathBuf, PathBuf)> {
        let cert = dir.join(format!("{name}.crt"));
        let key = dir.join(format!("{name}.key"));
        let status = std::process::Command::new("openssl")
            .args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj"])
            .arg(format!("/CN={name}"))
            .arg("-keyout")
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        status.success().then_some((cert, key))
    }

    #[test]
    fn loads_reloads_and_refuses_what_does_not_fit() {
        let dir = std::env::temp_dir().join(format!("zecnero-pool-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (Some((cert, key)), Some((cert2, key2))) = (self_signed(&dir, "one"), self_signed(&dir, "two")) else {
            eprintln!("no openssl, skipped");
            return;
        };

        assert!(Tls::new(cert.clone(), key.clone()).is_ok());
        assert!(Tls::new(cert.clone(), key2.clone()).is_err(), "key of another certificate");
        assert!(Tls::new(dir.join("missing.crt"), key.clone()).is_err());
        assert!(Tls::new(key.clone(), key.clone()).is_err(), "no certificate in the file");

        // A renewed certificate is picked up on the next check; a broken one keeps the old.
        let tls = Tls::new(cert.clone(), key.clone()).unwrap();
        std::fs::write(&cert, "broken").unwrap();
        tls.state.lock().unwrap().checked -= CHECK_EVERY;
        tls.state.lock().unwrap().modified = None;
        let _ = tls.acceptor();
        assert_eq!(tls.state.lock().unwrap().modified, None, "broken file not taken");

        std::fs::copy(&cert2, &cert).unwrap();
        std::fs::copy(&key2, &key).unwrap();
        tls.state.lock().unwrap().checked -= CHECK_EVERY;
        let _ = tls.acceptor();
        assert_eq!(tls.state.lock().unwrap().modified, modified(&cert));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
