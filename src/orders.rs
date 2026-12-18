use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use chrono::Utc;
use reqwest::header::HeaderMap;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio::time::{sleep, Duration, Instant};

use crate::clock::ServerClock;
use crate::signing::sign_request;
use crate::BYBIT_MAINNET_URL;

/// How long (ms) a signed request stays valid on the exchange side.
pub const RECV_WINDOW: &str = "20000";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Buy => "Buy",
            Side::Sell => "Sell",
        }
    }

    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OrderAck {
    pub order_id: String,
    /// Exchange timestamp of the response, if it had one.
    pub server_ts: Option<i64>,
    pub rtt: Duration,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Fill {
    pub qty: f64,
    pub avg_price: f64,
}

/// Signed order client for Bybit v5 linear perpetuals.
pub struct Trader {
    client: Client,
    api_key: String,
    api_secret: String,
    clock: Arc<ServerClock>,
    limiter: Semaphore,
    oneway_est_ms: AtomicI64,
}

impl Trader {
    pub fn new(
        client: Client,
        api_key: String,
        api_secret: String,
        clock: Arc<ServerClock>,
        max_in_flight: usize,
    ) -> Self {
        Self {
            client,
            api_key,
            api_secret,
            clock,
            limiter: Semaphore::new(max_in_flight),
            oneway_est_ms: AtomicI64::new(150),
        }
    }

    /// Keys come from BYBIT_API_KEY and BYBIT_API_SECRET, never from the code.
    pub fn from_env(client: Client, clock: Arc<ServerClock>) -> Result<Self> {
        let key = std::env::var("BYBIT_API_KEY").context("BYBIT_API_KEY is not set")?;
        let secret = std::env::var("BYBIT_API_SECRET").context("BYBIT_API_SECRET is not set")?;
        Ok(Self::new(client, key, secret, clock, 10))
    }

    pub fn clock(&self) -> &ServerClock {
        &self.clock
    }

    /// Smoothed one-way latency to the exchange (half of the order round trip).
    pub fn oneway_estimate_ms(&self) -> i64 {
        self.oneway_est_ms.load(Ordering::Relaxed)
    }

    fn record_rtt(&self, rtt: Duration) {
        // moving average, 1/8 weight on the newest order
        let oneway = rtt.as_millis() as i64 / 2;
        let est = self.oneway_est_ms.load(Ordering::Relaxed);
        self.oneway_est_ms
            .store((est * 7 + oneway) / 8, Ordering::Relaxed);
    }

    fn auth_headers(&self, ts: i64, payload: &str) -> Result<HeaderMap> {
        let sign = sign_request(&self.api_secret, &self.api_key, RECV_WINDOW, ts, payload);
        let mut headers = HeaderMap::new();
        headers.insert("X-BAPI-API-KEY", self.api_key.trim().parse()?);
        headers.insert("X-BAPI-SIGN", sign.parse()?);
        headers.insert("X-BAPI-TIMESTAMP", ts.to_string().parse()?);
        headers.insert("X-BAPI-RECV-WINDOW", RECV_WINDOW.parse()?);
        Ok(headers)
    }

    /// Sends a market order. With `reduce_only` it can only shrink a position,
    /// never open or flip one.
    pub async fn market_order(
        &self,
        symbol: &str,
        side: Side,
        qty: &str,
        reduce_only: bool,
    ) -> Result<OrderAck> {
        let body = if reduce_only {
            json!({
                "category": "linear",
                "symbol": symbol,
                "side": side.as_str(),
                "orderType": "Market",
                "qty": qty,
                "reduceOnly": true,
            })
        } else {
            json!({
                "category": "linear",
                "symbol": symbol,
                "side": side.as_str(),
                "orderType": "Market",
                "qty": qty,
                "marketUnit": "baseCurrency",
                "timeInForce": "GTC",
            })
        };
        let body = serde_json::to_string(&body)?;

        let _permit = self.limiter.acquire().await?;
        let send_local = Utc::now().timestamp_millis();
        let headers = self.auth_headers(self.clock.local_to_server(send_local), &body)?;

        let started = Instant::now();
        let res = self
            .client
            .post(format!("{BYBIT_MAINNET_URL}/v5/order/create"))
            .headers(headers)
            .body(body)
            .send()
            .await?;
        let rtt = started.elapsed();
        self.record_rtt(rtt);

        let status = res.status();
        let text = res.text().await?;
        if status == StatusCode::TOO_MANY_REQUESTS {
            sleep(Duration::from_secs(1)).await;
            bail!("rate limited on {} {symbol}", side.as_str());
        }
        if !status.is_success() {
            bail!("HTTP {status}: {text}");
        }
        let v: Value =
            serde_json::from_str(&text).with_context(|| format!("bad response: {text}"))?;
        if v["retCode"] != 0 {
            bail!("Bybit error: {text}");
        }

        let server_ts = v.get("time").and_then(Value::as_i64);
        if let Some(server_ts) = server_ts {
            // every response carries the exchange clock: one more skew sample
            self.clock.add_sample(server_ts - send_local).await;
        }
        let order_id = v
            .pointer("/result/orderId")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("no orderId in response: {text}"))?
            .to_string();

        Ok(OrderAck {
            order_id,
            server_ts,
            rtt,
        })
    }

    /// Filled quantity and average price of an order (/v5/order/realtime).
    pub async fn order_fill(&self, symbol: &str, order_id: &str) -> Result<Fill> {
        let query = format!("category=linear&symbol={symbol}&orderId={order_id}");
        let headers = self.auth_headers(self.clock.server_now(), &query)?;

        let res = self
            .client
            .get(format!("{BYBIT_MAINNET_URL}/v5/order/realtime?{query}"))
            .headers(headers)
            .send()
            .await?;
        let status = res.status();
        let text = res.text().await?;
        if !status.is_success() {
            bail!("HTTP {status}: {text}");
        }
        let v: Value = serde_json::from_str(&text)?;
        if v["retCode"] != 0 {
            bail!("Bybit error: {text}");
        }
        Ok(parse_fill(&v))
    }
}

/// Fill data from an /v5/order/realtime response. Unfilled or unknown -> zero.
pub fn parse_fill(v: &Value) -> Fill {
    let Some(order) = v.pointer("/result/list/0") else {
        return Fill::default();
    };
    let status = order
        .get("orderStatus")
        .and_then(Value::as_str)
        .unwrap_or("");
    if status != "Filled" && status != "PartiallyFilled" {
        return Fill::default();
    }

    let num = |key: &str| {
        order
            .get(key)
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let qty = num("cumExecQty");
    if qty <= 0.0 {
        return Fill::default();
    }
    let mut avg_price = num("avgPrice");
    if avg_price == 0.0 {
        // avgPrice is sometimes still empty right after the fill
        avg_price = num("cumExecValue") / qty;
    }
    Fill { qty, avg_price }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_with_avg_price() {
        let v = json!({"result": {"list": [{"orderStatus": "Filled", "cumExecQty": "12.5", "avgPrice": "0.4012", "cumExecValue": "5.015"}]}});
        assert_eq!(
            parse_fill(&v),
            Fill {
                qty: 12.5,
                avg_price: 0.4012
            }
        );
    }

    #[test]
    fn fill_without_avg_price_uses_value() {
        let v = json!({"result": {"list": [{"orderStatus": "PartiallyFilled", "cumExecQty": "4", "avgPrice": "", "cumExecValue": "10"}]}});
        assert_eq!(
            parse_fill(&v),
            Fill {
                qty: 4.0,
                avg_price: 2.5
            }
        );
    }

    #[test]
    fn open_or_missing_order_is_empty() {
        let v = json!({"result": {"list": [{"orderStatus": "New", "cumExecQty": "0"}]}});
        assert_eq!(parse_fill(&v), Fill::default());
        assert_eq!(
            parse_fill(&json!({"result": {"list": []}})),
            Fill::default()
        );
    }

    #[test]
    fn opposite_side() {
        assert_eq!(Side::Buy.opposite(), Side::Sell);
        assert_eq!(Side::Sell.opposite(), Side::Buy);
    }
}
