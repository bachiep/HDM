//! In-memory store for pending browser-download prompts ("Download File Info" windows).
//!
//! Each browser capture gets an opaque prompt id; the standalone confirm window fetches the
//! payload by id, then removes it when the user starts, postpones, or cancels the download.

use crate::models::IncomingBrowserDownload;
use std::collections::HashMap;
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Default)]
pub struct PromptStore {
    inner: RwLock<HashMap<String, IncomingBrowserDownload>>,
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
        self.inner.write().await.remove(id).is_some()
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
