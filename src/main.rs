//! Latency probe. Public endpoints only, no API keys needed.
//!
//!     cargo run --release
//!
//! Prints how late each timer wakes up, cold vs warm request time to Bybit,
//! and the offset between the local clock and the exchange clock.

use anyhow::Result;
use tokio::time::{sleep, sleep_until, Duration, Instant};

use funding_rate_bot::clock::ServerClock;
use funding_rate_bot::http::{build_client_with, warm_connections};
use funding_rate_bot::timing::precise_sleep_until;
use funding_rate_bot::BYBIT_MAINNET_URL;

// The bot itself uses 1 s / 0.5 s timeouts (see http::build_client).
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> Result<()> {
    let time_url = format!("{BYBIT_MAINNET_URL}/v5/market/time");

    // 1. timer accuracy: plain tokio sleep vs sleep + spin-wait
    let mut plain = Vec::new();
    let mut spin = Vec::new();
    for _ in 0..20 {
        let target = Instant::now() + Duration::from_millis(37);
        sleep_until(target).await;
        plain.push(Instant::now().saturating_duration_since(target));

        let target = Instant::now() + Duration::from_millis(37);
        precise_sleep_until(target).await;
        spin.push(Instant::now().saturating_duration_since(target));
    }
    println!("timer, median wake-up delay");
    println!(
        "  tokio sleep          {:>9.1} us",
        median(&mut plain).as_secs_f64() * 1e6
    );
    println!(
        "  sleep + spin-wait    {:>9.1} us",
        median(&mut spin).as_secs_f64() * 1e6
    );

    // 2. cold request: a new client pays for the TCP and TLS handshakes
    let cold_client = build_client_with(PROBE_TIMEOUT, PROBE_TIMEOUT)?;
    let started = Instant::now();
    cold_client.get(&time_url).send().await?.bytes().await?;
    let cold = started.elapsed();

    // 3. warm requests over connections opened in advance
    let client = build_client_with(PROBE_TIMEOUT, PROBE_TIMEOUT)?;
    warm_connections(&client).await;
    let mut warm = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        client.get(&time_url).send().await?.bytes().await?;
        warm.push(started.elapsed());
        sleep(Duration::from_millis(50)).await;
    }
    warm.sort();
    println!("request to {BYBIT_MAINNET_URL}");
    println!("  cold (new connection) {:>8.2} ms", ms(cold));
    println!("  warm, min             {:>8.2} ms", ms(warm[0]));
    println!(
        "  warm, median          {:>8.2} ms",
        ms(warm[warm.len() / 2])
    );
    println!(
        "  warm, p90             {:>8.2} ms",
        ms(warm[warm.len() * 9 / 10])
    );

    // 4. local clock vs exchange clock
    let clock = ServerClock::new(0);
    let adjust = clock.calibrate(&client).await?;
    println!("clock offset (local - exchange): {adjust} ms, median of 12 samples");

    Ok(())
}

fn median(v: &mut [Duration]) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}
