use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::CertificateDer;

pub const CA_CERT_ENV: &str = "BLIP_CA_CERT";
pub const SSL_CERT_FILE_ENV: &str = "SSL_CERT_FILE";

#[derive(Debug, Clone)]
pub struct TlsTrustSummary {
    pub system_certs: usize,
    pub system_errors: usize,
    pub bundled_roots: usize,
    pub custom_ca_path: Option<PathBuf>,
    pub custom_certs: usize,
}

impl TlsTrustSummary {
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.system_certs > 0 {
            parts.push(format!("system: {}", self.system_certs));
        } else if self.system_errors > 0 {
            parts.push("system: unavailable".to_string());
        }
        parts.push(format!("bundled: {}", self.bundled_roots));
        if let Some(ref path) = self.custom_ca_path {
            parts.push(format!(
                "custom: {} ({})",
                self.custom_certs,
                path.display()
            ));
        }
        format!("rustls ({})", parts.join(", "))
    }
}

enum TlsInitState {
    Ready {
        config: Arc<ClientConfig>,
        summary: TlsTrustSummary,
    },
    Failed(String),
}

static TLS_STATE: OnceLock<TlsInitState> = OnceLock::new();

/// Parse one or more PEM-encoded X.509 certificates from a file.
pub fn load_pem_certs(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let bytes = fs::read(path).map_err(|e| {
        format!(
            "failed to read CA certificate file '{}': {e}",
            path.display()
        )
    })?;
    load_pem_certs_from_bytes(&bytes, &path.display().to_string())
}

/// Parse one or more PEM-encoded X.509 certificates from an in-memory PEM buffer.
pub fn load_pem_certs_from_bytes(
    bytes: &[u8],
    source_label: &str,
) -> Result<Vec<CertificateDer<'static>>, String> {
    let mut certs = Vec::new();
    for item in CertificateDer::pem_slice_iter(bytes) {
        match item {
            Ok(cert) => certs.push(cert),
            Err(e) => {
                return Err(format!("invalid PEM certificate in '{source_label}': {e}"));
            }
        }
    }
    if certs.is_empty() {
        return Err(format!(
            "no valid PEM certificates found in '{source_label}'"
        ));
    }
    Ok(certs)
}

pub(crate) fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    // ureq 2.x pins rustls to the ring provider (which rustls 0.23.49 marks deprecated solely
    // for lacking post-quantum key exchange).
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

/// Build a `rustls::ClientConfig` trusting:
/// 1. OS native certificate store (when `load_system` is true)
/// 2. Bundled `webpki-roots` fallback/union (keeps minimal containers working)
/// 3. Optional explicit custom PEM CA bundle (`ca_cert`)
///
/// Always preserves strict certificate chain and hostname validation.
pub fn build_client_config(
    ca_cert: Option<&Path>,
    load_system: bool,
) -> Result<(Arc<ClientConfig>, TlsTrustSummary), String> {
    let mut roots = RootCertStore::empty();
    let mut system_certs = 0usize;
    let mut system_errors = 0usize;

    if load_system {
        let native = rustls_native_certs::load_native_certs();
        system_errors = native.errors.len();
        let (added, _ignored) = roots.add_parsable_certificates(native.certs);
        system_certs = added;
    }

    let bundled_roots = webpki_roots::TLS_SERVER_ROOTS.len();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let mut custom_certs = 0usize;
    let mut custom_ca_path = None;
    if let Some(path) = ca_cert {
        let parsed = load_pem_certs(path)?;
        for cert in parsed {
            roots.add(cert).map_err(|e| {
                format!(
                    "failed to add CA certificate from '{}': {e}",
                    path.display()
                )
            })?;
            custom_certs += 1;
        }
        custom_ca_path = Some(path.to_path_buf());
    }

    let config = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("failed to configure TLS protocol versions: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();

    let summary = TlsTrustSummary {
        system_certs,
        system_errors,
        bundled_roots,
        custom_ca_path,
        custom_certs,
    };
    Ok((Arc::new(config), summary))
}

/// Initialize the process-wide TLS configuration once at startup.
pub fn init_tls(ca_cert: Option<&Path>) -> Result<TlsTrustSummary, String> {
    match build_client_config(ca_cert, true) {
        Ok((config, summary)) => {
            let _ = TLS_STATE.set(TlsInitState::Ready {
                config,
                summary: summary.clone(),
            });
            Ok(summary)
        }
        Err(err) => {
            let _ = TLS_STATE.set(TlsInitState::Failed(err.clone()));
            Err(err)
        }
    }
}

fn ensure_tls_state() -> &'static TlsInitState {
    TLS_STATE.get_or_init(|| match build_client_config(None, true) {
        Ok((config, summary)) => TlsInitState::Ready { config, summary },
        Err(err) => TlsInitState::Failed(err),
    })
}

/// Return a `ureq::AgentBuilder` pre-configured with `blip`'s active TLS trust store.
pub fn agent_builder() -> ureq::AgentBuilder {
    match ensure_tls_state() {
        TlsInitState::Ready { config, .. } => {
            ureq::AgentBuilder::new().tls_config(Arc::clone(config))
        }
        TlsInitState::Failed(_) => ureq::AgentBuilder::new(),
    }
}

/// Return a `ureq::AgentBuilder` using an explicit `rustls::ClientConfig` (useful for tests).
#[cfg(test)]
pub fn agent_builder_with_tls(config: Arc<ClientConfig>) -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_config(config)
}

/// Status tuple for `blip --doctor`.
pub fn doctor_check() -> (&'static str, String) {
    match ensure_tls_state() {
        TlsInitState::Ready { summary, .. } => ("ok", summary.describe()),
        TlsInitState::Failed(err) => ("fail", err.clone()),
    }
}
