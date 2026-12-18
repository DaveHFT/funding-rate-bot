use std::time::Duration;

use reqwest::Client;

use crate::BYBIT_MAINNET_URL;

/// HTTP client tuned for latency rather than throughput.
///
/// - keeps idle connections open, so requests skip the TCP and TLS handshakes
/// - TCP_NODELAY: small packets go out at once instead of waiting for Nagle's algorithm
/// - short keep-alive intervals so the pooled connections do not go stale
/// - tight timeouts: a late answer is useless when the trade lasts a second
pub fn build_client() -> reqwest::Result<Client> {
    build_client_with(Duration::from_millis(1000), Duration::from_millis(500))
}

/// Same client with custom timeouts (the probe uses looser ones, so it also
/// works far away from the exchange).
pub fn build_client_with(timeout: Duration, connect_timeout: Duration) -> reqwest::Result<Client> {
    Client::builder()
        .timeout(timeout)
        .connect_timeout(connect_timeout)
        .pool_max_idle_per_host(50)
        .pool_idle_timeout(Duration::from_secs(5))
        .http2_keep_alive_interval(Duration::from_millis(100))
        .http2_keep_alive_timeout(Duration::from_secs(1))
        .tcp_keepalive(Some(Duration::from_secs(2)))
        .tcp_nodelay(true)
        .build()
}

/// Opens connections before they are needed, so the first order does not pay
/// for the TLS handshake (most of the ~86 ms of a cold request).
pub async fn warm_connections(client: &Client) {
    let urls = [
        format!("{BYBIT_MAINNET_URL}/v5/market/time"),
        format!("{BYBIT_MAINNET_URL}/v5/market/tickers?category=linear&limit=1"),
    ];
    for url in urls {
        if let Ok(res) = client.get(url).send().await {
            // read the body so the connection goes back to the pool
            let _ = res.bytes().await;
        }
    }
}
