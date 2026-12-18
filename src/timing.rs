use tokio::time::{sleep_until, Duration, Instant};

/// How long before the target to stop sleeping and start spinning. Tokio's
/// timer has ~1 ms resolution on Linux, but Windows wakes up on a ~15.6 ms tick.
#[cfg(windows)]
const SPIN_MARGIN: Duration = Duration::from_millis(16);
#[cfg(not(windows))]
const SPIN_MARGIN: Duration = Duration::from_millis(2);

/// Sleeps until `target` with sub-millisecond accuracy.
///
/// A plain `tokio::time::sleep` often wakes up late, which is too coarse when
/// an order has to leave at an exact moment. So the task sleeps until shortly
/// before the target and spins for the rest.
pub async fn precise_sleep_until(target: Instant) {
    if let Some(wake) = target.checked_sub(SPIN_MARGIN) {
        if wake > Instant::now() {
            sleep_until(wake).await;
        }
    }
    while Instant::now() < target {
        std::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn never_wakes_up_early() {
        for ms in [0u64, 1, 3, 15] {
            let target = Instant::now() + Duration::from_millis(ms);
            precise_sleep_until(target).await;
            assert!(Instant::now() >= target);
        }
    }
}
