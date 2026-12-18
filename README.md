# funding-rate-bot

Execution layer of a low-latency funding-rate bot for Bybit perpetual futures, written in Rust. The strategy (pair selection, entry filters, timings) is not included.

## How it trades

Perpetual futures pay funding between longs and shorts every few hours. The bot takes the receiving side of extreme funding rates for about one second around the funding timestamp:

1. scan USDT perpetuals for extreme rates
2. enter with a market order seconds before funding
3. exit in three reduce-only market orders within ~1.3 s after funding

## Latency

- request to the exchange: under 5 ms on a warm connection from a server near it, ~86 ms cold
- timer wake-up error: 0.5 µs with sleep + spin-wait, ~3 ms with plain tokio sleep

## Modules

| File | Purpose |
|---|---|
| `timing.rs` | sleep + spin-wait timer |
| `clock.rs` | local vs exchange clock offset (median of samples) |
| `http.rs` | pooled, pre-warmed HTTP client with TCP_NODELAY |
| `signing.rs` | Bybit v5 HMAC-SHA256 signing |
| `orders.rs` | market orders, fill lookup, latency tracking |
| `sizing.rs` | lot-size rounding |
| `exit.rs` | staged reduce-only exit |
| `main.rs` | latency probe (public endpoints, no keys) |

## Run

```
cargo test
cargo run --release
```

API keys are read from `BYBIT_API_KEY` and `BYBIT_API_SECRET`.

Stack: Rust, tokio, reqwest, HMAC-SHA256, Bybit v5 REST API.
