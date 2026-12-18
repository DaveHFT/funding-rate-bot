use anyhow::Result;
use reqwest::Client;
use serde_json::Value;

use crate::BYBIT_MAINNET_URL;

/// Lot size of a linear perpetual (e.g. 0.001 for BTCUSDT).
pub async fn fetch_qty_step(client: &Client, symbol: &str) -> Result<f64> {
    let text = client
        .get(format!("{BYBIT_MAINNET_URL}/v5/market/instruments-info"))
        .query(&[("category", "linear"), ("symbol", symbol)])
        .send()
        .await?
        .text()
        .await?;
    let v: Value = serde_json::from_str(&text)?;
    let step = v
        .pointer("/result/list/0/lotSizeFilter/qtyStep")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.001);
    Ok(step)
}

/// Rounds down to a whole number of lot steps.
pub fn floor_to_step(qty: f64, step: f64) -> f64 {
    if step <= 0.0 || qty <= 0.0 {
        return 0.0;
    }
    // the epsilon keeps 0.3 / 0.1 = 2.9999999999999996 at 3 steps
    ((qty / step) + 1e-9).floor() * step
}

/// Number of decimals implied by a lot step: 0.001 -> 3, 1 -> 0.
pub fn precision_from_step(step: f64) -> usize {
    if step >= 1.0 {
        return 0;
    }
    let s = format!("{step:.8}");
    s.split('.')
        .nth(1)
        .unwrap_or("")
        .trim_end_matches('0')
        .len()
}

/// Quantity as the exchange wants it: right decimals, no trailing zeros.
pub fn format_qty(qty: f64, step: f64) -> String {
    let s = format!("{:.*}", precision_from_step(step), qty);
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Order size for a given notional in USDT, or `None` if it rounds to zero.
pub fn qty_for_notional(notional: f64, price: f64, step: f64) -> Option<String> {
    if price <= 0.0 {
        return None;
    }
    let qty = floor_to_step(notional / price, step);
    (qty > 0.0).then(|| format_qty(qty, step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precision() {
        assert_eq!(precision_from_step(0.001), 3);
        assert_eq!(precision_from_step(0.5), 1);
        assert_eq!(precision_from_step(1.0), 0);
        assert_eq!(precision_from_step(100.0), 0);
    }

    #[test]
    fn floors_without_float_noise() {
        assert_eq!(format_qty(floor_to_step(0.3, 0.1), 0.1), "0.3");
        assert_eq!(format_qty(floor_to_step(0.2999, 0.1), 0.1), "0.2");
        assert_eq!(format_qty(2.5, 0.001), "2.5");
    }

    #[test]
    fn notional_to_qty() {
        assert_eq!(qty_for_notional(100.0, 3.0, 0.1).as_deref(), Some("33.3"));
        assert_eq!(
            qty_for_notional(1000.0, 0.0123, 1.0).as_deref(),
            Some("81300")
        );
        assert_eq!(qty_for_notional(1.0, 50_000.0, 0.001), None);
        assert_eq!(qty_for_notional(100.0, 0.0, 0.1), None);
    }
}
