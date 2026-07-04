use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cli::CliError;

type Val = Result<Arc<Vec<u8>>, CliError>;

struct Slot {
    fetched_at: Option<Instant>,
    val: Option<Val>,
}

pub struct Cache {
    ttl: Duration,
    slots: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Slot>>>>,
}

const SWEEP_THRESHOLD: usize = 4096;

impl Cache {
    pub fn new(ttl: Duration) -> Self {
        Cache {
            ttl,
            slots: Mutex::new(HashMap::new()),
        }
    }

    pub async fn get_or_fetch<F, Fut>(&self, key: &str, fetch: F) -> Val
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Vec<u8>, CliError>>,
    {
        if self.ttl.is_zero() {
            return fetch().await.map(Arc::new);
        }

        let slot = {
            let mut slots = self.slots.lock().expect("cache lock poisoned");
            if slots.len() > SWEEP_THRESHOLD {
                let ttl = self.ttl;
                slots.retain(|_, s| match s.try_lock() {
                    Ok(g) => g.fetched_at.is_none_or(|at| at.elapsed() < ttl),
                    Err(_) => true, // in use, keep
                });
            }
            slots
                .entry(key.to_string())
                .or_insert_with(|| {
                    Arc::new(tokio::sync::Mutex::new(Slot {
                        fetched_at: None,
                        val: None,
                    }))
                })
                .clone()
        };

        let mut guard = slot.lock().await;
        if let (Some(at), Some(val)) = (guard.fetched_at, guard.val.as_ref())
            && at.elapsed() < self.ttl
        {
            return val.clone();
        }

        match fetch().await {
            Ok(bytes) => {
                let val: Val = Ok(Arc::new(bytes));
                guard.fetched_at = Some(Instant::now());
                guard.val = Some(val.clone());
                val
            }
            Err(e @ CliError::NotFound(_)) => {
                let val: Val = Err(e);
                guard.fetched_at = Some(Instant::now());
                guard.val = Some(val.clone());
                val
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[tokio::test]
    async fn caches_hits_within_ttl() {
        let cache = Cache::new(Duration::from_secs(60));
        let calls = AtomicU32::new(0);
        for _ in 0..3 {
            let v = cache
                .get_or_fetch("k", || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(b"v".to_vec())
                })
                .await
                .unwrap();
            assert_eq!(&**v, b"v");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn caches_not_found_but_not_transient_errors() {
        let cache = Cache::new(Duration::from_secs(60));
        let calls = AtomicU32::new(0);
        for _ in 0..2 {
            let r = cache
                .get_or_fetch("missing", || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err(CliError::NotFound("x".into()))
                })
                .await;
            assert!(matches!(r, Err(CliError::NotFound(_))));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1, "NotFound should be cached");

        for _ in 0..2 {
            let r = cache
                .get_or_fetch("flaky", || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err(CliError::Failed("boom".into()))
                })
                .await;
            assert!(matches!(r, Err(CliError::Failed(_))));
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "transient errors must not be cached"
        );
    }

    #[tokio::test]
    async fn ttl_zero_bypasses_cache() {
        let cache = Cache::new(Duration::ZERO);
        let calls = AtomicU32::new(0);
        for _ in 0..2 {
            cache
                .get_or_fetch("k", || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(vec![1])
                })
                .await
                .unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn expired_entries_are_refetched() {
        let cache = Cache::new(Duration::from_millis(20));
        let calls = AtomicU32::new(0);
        let fetch = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(b"v".to_vec())
        };
        cache.get_or_fetch("k", fetch).await.unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        cache.get_or_fetch("k", fetch).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
