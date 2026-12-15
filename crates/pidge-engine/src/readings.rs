//! What has been read from receipts, kept so that each is read by AI once:
//! locally a file beside the preferences, hosted a blob per user. (The index
//! will not do: a hosted one starts over with every release.)

use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;

use crate::ctx::User;
use crate::receipts::{Reading, SCHEMA_VERSION};

/// Readings by mailbox and message ([`key`]).
pub type Readings = BTreeMap<String, Reading>;

/// Where a user's readings are kept.
#[async_trait]
pub trait ReadingsStore: Send + Sync {
    async fn load(&self) -> Result<Option<Readings>, String>;
    async fn save(&self, readings: &Readings) -> Result<(), String>;
}

/// Readings in a JSON file.
pub struct FileReadings(PathBuf);

impl FileReadings {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }
}

#[async_trait]
impl ReadingsStore for FileReadings {
    async fn load(&self) -> Result<Option<Readings>, String> {
        crate::prefs::read_json(&self.0).await
    }
    async fn save(&self, readings: &Readings) -> Result<(), String> {
        crate::prefs::write_json(&self.0, readings).await
    }
}

/// Readings kept in memory only.
#[derive(Default)]
pub struct MemoryReadings(std::sync::Mutex<Option<Readings>>);

#[async_trait]
impl ReadingsStore for MemoryReadings {
    async fn load(&self) -> Result<Option<Readings>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.clone())
    }
    async fn save(&self, readings: &Readings) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = Some(readings.clone());
        Ok(())
    }
}

/// How a message's reading is found.
pub fn key(account: &str, message: &str) -> String {
    format!("{}|{message}", account.to_lowercase())
}

impl User {
    /// The readings there are for `keys`. Those made with an older form are
    /// left out: they are made again.
    pub(crate) async fn readings(&self, keys: &[String]) -> Readings {
        let mut cached = self.readings.lock().await;
        if cached.is_none() {
            match self.readings_store().load().await {
                Ok(r) => *cached = Some(r.unwrap_or_default()),
                // Tried again by the next call.
                Err(e) => tracing::warn!(error = %e, "could not load receipt readings"),
            }
        }
        let Some(all) = cached.as_ref() else {
            return Readings::new();
        };
        keys.iter()
            .filter_map(|k| all.get_key_value(k))
            .filter(|(_, r)| r.schema == SCHEMA_VERSION)
            .map(|(k, r)| (k.clone(), r.clone()))
            .collect()
    }

    /// Keep readings. What is stored is read first: another process may have
    /// added to it, and what cannot be read is never saved over.
    pub(crate) async fn keep_readings(&self, new: Readings) {
        if new.is_empty() {
            return;
        }
        self.change_readings(|all| all.extend(new.clone())).await;
    }

    /// Forget what was read in a mailbox (it is being disconnected).
    pub(crate) async fn forget_readings(&self, account: &str) {
        let prefix = key(account, "");
        self.change_readings(|all| all.retain(|k, _| !k.starts_with(&prefix)))
            .await;
    }

    async fn change_readings(&self, change: impl Fn(&mut Readings)) {
        let mut cached = self.readings.lock().await;
        let store = self.readings_store();
        let saved = match store.load().await {
            Ok(stored) => {
                let mut all = stored.unwrap_or_default();
                change(&mut all);
                let saved = store.save(&all).await;
                *cached = Some(all);
                saved
            }
            Err(e) => {
                // This process still knows them.
                change(cached.get_or_insert_with(Readings::new));
                Err(e)
            }
        };
        if let Err(e) = saved {
            tracing::warn!(error = %e, "could not save receipt readings");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(schema: u32) -> Reading {
        Reading {
            schema,
            receipts: vec![],
            unreadable: vec![],
            read_at: chrono::Utc::now(),
        }
    }

    /// Cannot be read; remembers whether it was written to.
    #[derive(Default)]
    struct Broken(std::sync::atomic::AtomicBool);

    #[async_trait]
    impl ReadingsStore for Broken {
        async fn load(&self) -> Result<Option<Readings>, String> {
            Err("down".into())
        }
        async fn save(&self, _: &Readings) -> Result<(), String> {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn readings_outlive_the_process_and_go_with_their_mailbox() {
        let store = std::sync::Arc::new(MemoryReadings::default());
        let (a, _) = crate::tests::setup().await;
        a.set_readings(store.clone());
        let (one, old, other) = (
            key("Me@x.se", "1"),
            key("me@x.se", "2"),
            key("me@x.se.no", "1"),
        );
        a.keep_readings(
            [
                (one.clone(), reading(SCHEMA_VERSION)),
                (old.clone(), reading(SCHEMA_VERSION - 1)),
                (other.clone(), reading(SCHEMA_VERSION)),
            ]
            .into(),
        )
        .await;

        let (b, _) = crate::tests::setup().await;
        b.set_readings(store.clone());
        let keys = [one.clone(), old, other.clone()];
        let got = b.readings(&keys).await;
        assert_eq!(got.keys().collect::<Vec<_>>(), [&other, &one]);

        b.forget_readings("me@x.se").await;
        assert_eq!(b.readings(&keys).await.len(), 1);
        assert_eq!(store.load().await.unwrap().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn what_cannot_be_read_is_never_saved_over() {
        let store = std::sync::Arc::new(Broken::default());
        let (u, _) = crate::tests::setup().await;
        u.set_readings(store.clone());
        u.keep_readings([("a|1".to_string(), reading(SCHEMA_VERSION))].into())
            .await;
        assert!(!store.0.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(u.readings(&["a|1".into()]).await.len(), 1);
    }

    #[tokio::test]
    async fn two_hundred_readings_a_day_beside_the_other_questions() {
        let (u, _) = crate::tests::setup().await;
        assert_eq!(u.receipt_allowance(150).await, 150);
        assert_eq!(u.receipt_allowance(150).await, 50);
        assert_eq!(u.receipt_allowance(1).await, 0);
        assert_eq!(u.ai_allowance(10).await, 10);
    }
}
