use tokio::time::{sleep, Duration};

use crate::orders::{Fill, Side, Trader};
use crate::sizing::{floor_to_step, format_qty};
use crate::timing::precise_sleep_until;

#[derive(Debug, Default)]
pub struct ExitReport {
    pub fills: Vec<Fill>,
    pub errors: Vec<String>,
    pub remaining_qty: f64,
}

impl ExitReport {
    pub fn avg_exit_price(&self) -> Option<f64> {
        let qty: f64 = self.fills.iter().map(|f| f.qty).sum();
        let value: f64 = self.fills.iter().map(|f| f.qty * f.avg_price).sum();
        (qty > 0.0).then(|| value / qty)
    }
}

/// Closes a position in reduce-only market orders, the k-th one sent exactly
/// `offsets_ms[k]` after `t0_server_ms` (exchange time, e.g. the funding timestamp).
///
/// Each stage tries to close whatever is still open, so a full fill ends the
/// exit early and a failed stage leaves the rest to the next one. If a fill
/// cannot be confirmed, the quantity is kept: reduce-only makes sending it
/// again harmless, while assuming it closed could leave a position open.
///
/// The offsets used live are not part of this repository.
pub async fn staged_exit(
    trader: &Trader,
    symbol: &str,
    close_side: Side,
    qty: f64,
    qty_step: f64,
    t0_server_ms: i64,
    offsets_ms: &[u64],
) -> ExitReport {
    let t0 = trader.clock().instant_at(t0_server_ms);
    let mut report = ExitReport {
        remaining_qty: qty,
        ..Default::default()
    };

    for (stage, &offset) in offsets_ms.iter().enumerate() {
        let exit_qty = floor_to_step(report.remaining_qty, qty_step);
        if exit_qty <= 0.0 {
            break;
        }

        precise_sleep_until(t0 + Duration::from_millis(offset)).await;

        match trader
            .market_order(symbol, close_side, &format_qty(exit_qty, qty_step), true)
            .await
        {
            Ok(ack) => {
                if let Some(fill) = confirm_fill(trader, symbol, &ack.order_id).await {
                    report.remaining_qty = (report.remaining_qty - fill.qty).max(0.0);
                    report.fills.push(fill);
                } else {
                    report
                        .errors
                        .push(format!("stage {}: fill not confirmed", stage + 1));
                }
            }
            Err(e) => report.errors.push(format!("stage {}: {e:#}", stage + 1)),
        }
    }
    report
}

/// Polls the order a few times, since market fills can show up with a delay.
async fn confirm_fill(trader: &Trader, symbol: &str, order_id: &str) -> Option<Fill> {
    for attempt in 1..=3u64 {
        sleep(Duration::from_millis(200 * attempt)).await;
        if let Ok(fill) = trader.order_fill(symbol, order_id).await {
            if fill.qty > 0.0 && fill.avg_price > 0.0 {
                return Some(fill);
            }
        }
    }
    None
}
