//! In-memory store for pending browser-download prompts ("Download File Info" windows).
//!
//! Each browser capture gets an opaque prompt id; the standalone confirm window fetches the
//! payload by id, then removes it when the user starts, postpones, or cancels the download.

use crate::models::IncomingBrowserDownload;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::sync::RwLock;
use uuid::Uuid;

static POOL_COUNTER: AtomicU64 = AtomicU64::new(0);
static PROGRESS_POOL_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct PromptStore {
    inner: RwLock<HashMap<String, IncomingBrowserDownload>>,
    active_windows: RwLock<HashMap<String, String>>,
    standby_label: Mutex<Option<String>>,
    standby_ready: AtomicBool,
    active_progress_windows: RwLock<HashMap<String, String>>,
    progress_standby_label: Mutex<Option<String>>,
    progress_standby_ready: AtomicBool,
}

impl PromptStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores the payload and returns its freshly generated prompt id.
    pub async fn insert(&self, payload: IncomingBrowserDownload) -> String {
        let id = Uuid::new_v4().simple().to_string();
        self.inner.write().await.insert(id.clone(), payload);
        id
    }

    pub async fn get(&self, id: &str) -> Option<IncomingBrowserDownload> {
        self.inner.read().await.get(id).cloned()
    }

    pub async fn remove(&self, id: &str) -> bool {
        self.active_windows.write().await.remove(id);
        self.inner.write().await.remove(id).is_some()
    }

    pub async fn set_window_label(&self, id: &str, label: String) {
        self.active_windows
            .write()
            .await
            .insert(id.to_string(), label);
    }

    pub async fn window_label(&self, id: &str) -> Option<String> {
        self.active_windows.read().await.get(id).cloned()
    }

    pub async fn remove_by_label(&self, label: &str) -> Option<String> {
        let mut windows = self.active_windows.write().await;
        let matched_id = windows
            .iter()
            .find(|(_, v)| v.as_str() == label)
            .map(|(k, _)| k.clone());
        if let Some(ref id) = matched_id {
            windows.remove(id);
            drop(windows);
            self.inner.write().await.remove(id);
            return matched_id;
        }
        drop(windows);
        if let Some(raw_id) = label.strip_prefix("confirm-") {
            if !raw_id.starts_with("pool-") && self.inner.write().await.remove(raw_id).is_some() {
                return Some(raw_id.to_string());
            }
        }
        None
    }

    /// Atomically reserves the standby slot if empty and returns the new `confirm-pool-<n>` label.
    pub fn try_reserve_standby(&self) -> Option<String> {
        let mut guard = self.standby_label.lock().unwrap();
        if guard.is_some() {
            return None;
        }
        let n = POOL_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
        let label = format!("confirm-pool-{}", n);
        self.standby_ready.store(false, Ordering::Release);
        *guard = Some(label.clone());
        Some(label)
    }

    pub fn mark_standby_ready(&self, label: &str) -> bool {
        let guard = self.standby_label.lock().unwrap();
        if guard.as_deref() == Some(label) {
            self.standby_ready.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }

    pub fn take_ready_standby(&self) -> Option<String> {
        let mut guard = self.standby_label.lock().unwrap();
        if self.standby_ready.swap(false, Ordering::AcqRel) {
            guard.take()
        } else {
            None
        }
    }

    pub fn clear_standby_if_matches(&self, label: &str) {
        let mut guard = self.standby_label.lock().unwrap();
        if guard.as_deref() == Some(label) {
            self.standby_ready.store(false, Ordering::Release);
            *guard = None;
        }
    }

    pub fn take_standby_label(&self) -> Option<String> {
        let mut guard = self.standby_label.lock().unwrap();
        self.standby_ready.store(false, Ordering::Release);
        guard.take()
    }

    pub fn try_reserve_progress_standby(&self) -> Option<String> {
        let mut guard = self.progress_standby_label.lock().unwrap();
        if guard.is_some() {
            return None;
        }
        let n = PROGRESS_POOL_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
        let label = format!("progress-pool-{}", n);
        self.progress_standby_ready.store(false, Ordering::Release);
        *guard = Some(label.clone());
        Some(label)
    }

    pub fn mark_progress_standby_ready(&self, label: &str) -> bool {
        let guard = self.progress_standby_label.lock().unwrap();
        if guard.as_deref() == Some(label) {
            self.progress_standby_ready.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }

    pub fn take_ready_progress_standby(&self) -> Option<String> {
        let mut guard = self.progress_standby_label.lock().unwrap();
        if self.progress_standby_ready.swap(false, Ordering::AcqRel) {
            guard.take()
        } else {
            None
        }
    }

    pub fn clear_progress_standby_if_matches(&self, label: &str) {
        let mut guard = self.progress_standby_label.lock().unwrap();
        if guard.as_deref() == Some(label) {
            self.progress_standby_ready.store(false, Ordering::Release);
            *guard = None;
        }
    }

    pub fn take_progress_standby_label(&self) -> Option<String> {
        let mut guard = self.progress_standby_label.lock().unwrap();
        self.progress_standby_ready.store(false, Ordering::Release);
        guard.take()
    }

    pub async fn set_progress_window_label(&self, download_id: &str, label: String) {
        self.active_progress_windows
            .write()
            .await
            .insert(download_id.to_string(), label);
    }

    pub async fn progress_window_label(&self, download_id: &str) -> Option<String> {
        self.active_progress_windows
            .read()
            .await
            .get(download_id)
            .cloned()
    }

    pub async fn remove_progress_by_label(&self, label: &str) {
        let mut guard = self.active_progress_windows.write().await;
        guard.retain(|_, v| v.as_str() != label);
    }

    pub async fn find_by_url(&self, url: &str) -> Option<String> {
        self.inner
            .read()
            .await
            .iter()
            .find(|(_, p)| p.url == url)
            .map(|(id, _)| id.clone())
    }

    pub async fn any_id(&self) -> Option<String> {
        self.inner.read().await.keys().next().cloned()
    }

    pub async fn len(&self) -> usize {
        self.inner.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.inner.read().await.is_empty()
    }
}

/// Window labels / prompt ids / download ids are interpolated into window labels and URLs, so
/// only allow a conservative token alphabet.
pub fn is_safe_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(url: &str) -> IncomingBrowserDownload {
        IncomingBrowserDownload {
            url: url.to_string(),
            filename: Some("a.zip".to_string()),
            headers: None,
            is_media: false,
            file_size: None,
            content_type: None,
            referer: None,
        }
    }

    #[tokio::test]
    async fn test_pending_prompts_store_get_remove() {
        let store = PromptStore::new();
        assert!(store.is_empty().await);

        let id1 = store.insert(sample("https://example.com/a.zip")).await;
        let id2 = store.insert(sample("https://example.com/b.zip")).await;
        assert_ne!(id1, id2);
        assert!(is_safe_token(&id1));
        assert_eq!(store.len().await, 2);

        let got = store.get(&id1).await.unwrap();
        assert_eq!(got.url, "https://example.com/a.zip");
        assert!(store.get("nope").await.is_none());

        assert!(store.remove(&id1).await);
        assert!(!store.remove(&id1).await, "second remove must report absent");
        assert!(store.get(&id1).await.is_none());
        assert_eq!(store.len().await, 1);
        assert!(store.get(&id2).await.is_some());
        assert_eq!(
            store.find_by_url("https://example.com/b.zip").await.as_deref(),
            Some(id2.as_str())
        );
        assert_eq!(store.find_by_url("https://example.com/a.zip").await, None);
    }

    #[tokio::test]
    async fn test_prompt_store_pool_and_window_label_mapping() {
        let store = PromptStore::new();
        let standby = store.try_reserve_standby().unwrap();
        assert!(standby.starts_with("confirm-pool-"));
        // Second reserve while occupied returns None
        assert!(store.try_reserve_standby().is_none());
        // Not ready yet
        assert!(store.take_ready_standby().is_none());
        // Wrong label cannot mark ready
        assert!(!store.mark_standby_ready("confirm-pool-999999"));
        // Matching label marks ready and can be taken once
        assert!(store.mark_standby_ready(&standby));
        assert_eq!(store.take_ready_standby().as_deref(), Some(standby.as_str()));
        assert!(store.take_ready_standby().is_none());

        // Track active window label for activated pool prompt
        let id = store.insert(sample("https://example.com/video.mp4")).await;
        store.set_window_label(&id, standby.clone()).await;
        assert_eq!(store.window_label(&id).await.as_deref(), Some(standby.as_str()));

        let removed = store.remove_by_label(&standby).await;
        assert_eq!(removed.as_deref(), Some(id.as_str()));
        assert!(store.get(&id).await.is_none());
        assert!(store.window_label(&id).await.is_none());

        // Standby clear_if_matches
        let standby2 = store.try_reserve_standby().unwrap();
        assert!(store.mark_standby_ready(&standby2));
        store.clear_standby_if_matches(&standby2);
        assert!(store.take_ready_standby().is_none());
        assert!(store.try_reserve_standby().is_some());

        // Progress window standby pool lifecycle
        let p_standby = store.try_reserve_progress_standby().unwrap();
        assert!(p_standby.starts_with("progress-pool-"));
        assert!(store.try_reserve_progress_standby().is_none());
        assert!(store.take_ready_progress_standby().is_none());
        assert!(store.mark_progress_standby_ready(&p_standby));
        assert_eq!(store.take_ready_progress_standby().as_deref(), Some(p_standby.as_str()));
        assert!(store.take_ready_progress_standby().is_none());
        store.set_progress_window_label("dl-1", p_standby.clone()).await;
        assert_eq!(store.progress_window_label("dl-1").await.as_deref(), Some(p_standby.as_str()));
        store.remove_progress_by_label(&p_standby).await;
        assert!(store.progress_window_label("dl-1").await.is_none());
    }

    #[test]
    fn test_is_safe_token() {
        assert!(is_safe_token("6e5be548-e662-4a3c-a176-978a76da306b"));
        assert!(is_safe_token("abc_DEF-123"));
        assert!(!is_safe_token(""));
        assert!(!is_safe_token("../evil"));
        assert!(!is_safe_token("a b"));
        assert!(!is_safe_token("a&window=main"));
        assert!(!is_safe_token(&"a".repeat(65)));
    }
}
