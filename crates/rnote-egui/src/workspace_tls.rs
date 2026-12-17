use anyhow::{Result, ensure};
use std::{ffi::OsString, time::Duration};
use ureq::tls::{Certificate, RootCerts, TlsConfig};

/// Private trust is scoped to one workspace. Never install a CA system-wide.
pub fn agent(base: &str, origin: Option<OsString>, ca: Option<OsString>) -> Result<ureq::Agent> {
    let mut config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(120)));
    // Local HTTP must never send a bearer token through an environment proxy.
    if base.parse::<ureq::http::Uri>()?.scheme_str() == Some("http") {
        config = config.proxy(None);
    }
    if origin.is_some() || ca.is_some() {
        let uri = base.parse::<ureq::http::Uri>()?;
        ensure!(
            uri.scheme_str() == Some("https")
                && uri.host().is_some()
                && !base.contains(['@', '#', '?'])
                && origin.as_deref().and_then(|v| v.to_str()) == Some(base),
            "Use the exact HTTPS address configured in RNOTE_WORKSPACE_URL"
        );
        let ca =
            ca.ok_or_else(|| anyhow::anyhow!("Set RNOTE_WORKSPACE_CA to a public CA certificate"))?;
        let pem = std::fs::read_to_string(ca)?;
        ensure!(
            pem.trim().starts_with("-----BEGIN CERTIFICATE-----")
                && pem.trim().ends_with("-----END CERTIFICATE-----")
                && pem.matches("-----BEGIN").count() == 1,
            "Expected one public PEM certificate"
        );
        let root = Certificate::from_pem(pem.as_bytes())?;
        config = config.proxy(None).tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::from([root]))
                .build(),
        );
    }
    Ok(ureq::Agent::new_with_config(config.build()))
}
