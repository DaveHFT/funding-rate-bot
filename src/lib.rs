//! Execution layer of a funding-rate bot for Bybit perpetual futures.
//!
//! The strategy itself (pair selection, entry filters, entry and exit timing)
//! is not in this repository. What is here is the part that has to be fast
//! and exact: clock sync with the exchange, a precise timer, warm HTTP
//! connections, request signing, order placement and the staged exit.

pub mod clock;
pub mod exit;
pub mod http;
pub mod orders;
pub mod signing;
pub mod sizing;
pub mod timing;

pub const BYBIT_MAINNET_URL: &str = "https://api.bybit.com";
