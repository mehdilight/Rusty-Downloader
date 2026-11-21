use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A token bucket shared by every connection it limits. A rate of 0 means unlimited; the rate can
/// change while downloads run.
#[derive(Debug)]
pub struct SpeedLimiter {
    rate: AtomicU64,
    bucket: Mutex<Bucket>,
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Default for SpeedLimiter {
    fn default() -> Self {
        Self::new(0)
    }
}

impl SpeedLimiter {
    /// `bytes_per_sec` = 0 for unlimited.
    pub fn new(bytes_per_sec: u64) -> Self {
        Self {
            rate: AtomicU64::new(bytes_per_sec),
            bucket: Mutex::new(Bucket {
                tokens: 0.0,
                last: Instant::now(),
            }),
        }
    }

    pub fn set_rate(&self, bytes_per_sec: u64) {
        self.rate.store(bytes_per_sec, Ordering::Relaxed);
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// Waits until `bytes` may be passed on.
    pub async fn acquire(&self, bytes: usize) {
        loop {
            let rate = self.rate();
            if rate == 0 {
                return;
            }
            let wait = {
                let mut b = self.bucket.lock().unwrap();
                let now = Instant::now();
                let elapsed = now.duration_since(b.last).as_secs_f64();
                b.last = now;
                // At most a quarter second of burst.
                b.tokens = (b.tokens + elapsed * rate as f64).min(rate as f64 / 4.0 + bytes as f64);
                if b.tokens >= bytes as f64 {
                    b.tokens -= bytes as f64;
                    None
                } else {
                    Some(Duration::from_secs_f64(
                        (bytes as f64 - b.tokens) / rate as f64,
                    ))
                }
            };
            match wait {
                None => return,
                Some(d) => tokio::time::sleep(d.min(Duration::from_millis(500))).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_does_not_wait() {
        let l = SpeedLimiter::new(0);
        let t = Instant::now();
        for _ in 0..1000 {
            l.acquire(1 << 20).await;
        }
        assert!(t.elapsed() < Duration::from_millis(100));
    }

    #[tokio::test]
    async fn limits_rate() {
        let l = SpeedLimiter::new(100_000);
        let t = Instant::now();
        for _ in 0..30 {
            l.acquire(10_000).await;
        }
        // 300 KB at 100 KB/s, minus the initial burst allowance.
        assert!(
            t.elapsed() >= Duration::from_millis(2000),
            "{:?}",
            t.elapsed()
        );
    }
}
