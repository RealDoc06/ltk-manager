/// Installs aws-lc-rs as the process-wide rustls provider so every rustls client negotiates
/// the X25519MLKEM768 hybrid post-quantum key exchange. Must run before any HTTP client is
/// built: tauri-plugin-updater otherwise installs `ring` (classical X25519 only) on first use.
pub fn install_crypto_provider() {
    // Only fails if a provider is already installed.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    /// The hybrid group must be offered first so the initial ClientHello carries an ML-KEM
    /// key share; otherwise servers can settle on classical X25519 without a retry.
    #[test]
    fn provider_prefers_pq_hybrid() {
        super::install_crypto_provider();
        let provider = rustls::crypto::CryptoProvider::get_default().unwrap();
        assert_eq!(
            provider.kx_groups[0].name(),
            rustls::NamedGroup::X25519MLKEM768
        );
    }

    /// Network-dependent, so ignored by default.
    /// Run with `cargo test -p ltk-manager pq_kex -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn pq_kex() {
        super::install_crypto_provider();
        let trace = reqwest::blocking::get("https://cloudflare.com/cdn-cgi/trace")
            .unwrap()
            .text()
            .unwrap();
        println!("{trace}");
        assert!(trace.lines().any(|l| l == "kex=X25519MLKEM768"));
    }
}
