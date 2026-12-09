//! The HTTP client the adapters share settings through.

/// Set (to anything but `0`) to connect to providers over IPv4 only; the
/// clients set it from `[network] force_ipv4`.
pub const FORCE_IPV4_ENV: &str = "STARLINGS_FORCE_IPV4";

/// A client for provider requests. Proxies come from the usual
/// `HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY` variables.
pub fn client() -> reqwest::Client {
    let ipv4 = std::env::var(FORCE_IPV4_ENV).is_ok_and(|value| !value.is_empty() && value != "0");
    let mut builder = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(crate::PROVIDER_IDLE_TIMEOUT);
    if ipv4 {
        builder = builder.local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
    }
    builder.build().unwrap_or_default()
}
