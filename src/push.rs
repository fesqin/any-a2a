use std::pin::Pin;
use std::time::Duration;

use a2a_protocol_server::push::{InMemoryPushConfigStore, PushConfigStore, PushSender};
use a2a_protocol_types::error::{A2aError, A2aResult};
use a2a_protocol_types::events::StreamResponse;
use a2a_protocol_types::push::TaskPushNotificationConfig;

pub const PUSH_URL_REJECTED: &str =
    "Rejected push notification URL: only public http(s) URLs are allowed";
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

/// Validate a push notification URL.
///
/// With private URLs disallowed, the URL must be http(s) and every resolved
/// address must be public.
pub async fn validate_push_url(url: &str, allow_private: bool) -> Result<(), String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| "push URL must use http or https".to_owned())?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err("push URL must use http or https".to_owned());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "push URL has no host".to_owned())?;
    if allow_private {
        return Ok(());
    }
    a2a_protocol_server::url_guard::resolve_public_addrs(url, RESOLVE_TIMEOUT)
        .await
        .map(|_| ())
        .map_err(|e| {
            tracing::warn!(host = %host, reason = %e.message, "rejected push notification URL");
            PUSH_URL_REJECTED.to_owned()
        })
}

/// Push sender wrapper enforcing URL validation at delivery time.
pub struct SafePushSender {
    inner: a2a_protocol_server::push::HttpPushSender,
    allow_private: bool,
}

impl SafePushSender {
    pub fn new(allow_private: bool) -> Self {
        let mut inner = a2a_protocol_server::push::HttpPushSender::new();
        if allow_private {
            inner = inner.allow_private_urls();
        }
        Self {
            inner,
            allow_private,
        }
    }
}

impl PushSender for SafePushSender {
    fn send<'a>(
        &'a self,
        url: &'a str,
        event: &'a StreamResponse,
        config: &'a TaskPushNotificationConfig,
    ) -> Pin<Box<dyn std::future::Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            if let Err(reason) = validate_push_url(url, self.allow_private).await {
                return Err(A2aError::invalid_params(reason));
            }
            self.inner.send(url, event, config).await
        })
    }

    fn allows_private_urls(&self) -> bool {
        // Our wrapper performs the SSRF check in `send` and in
        // `SafePushConfigStore::set` so the rejection message matches the
        // documented one; the crate skips its own sync check.
        true
    }

    fn allows_webhook_url(&self, url: &str) -> bool {
        self.inner.allows_webhook_url(url)
    }

    fn requires_https(&self) -> bool {
        false
    }

    fn max_delivery_duration(&self) -> Option<Duration> {
        self.inner.max_delivery_duration()
    }
}

/// Push config store wrapper rejecting invalid URLs at config creation time.
pub struct SafePushConfigStore {
    inner: InMemoryPushConfigStore,
    allow_private: bool,
}

impl SafePushConfigStore {
    pub fn new(allow_private: bool) -> Self {
        Self {
            inner: InMemoryPushConfigStore::new(),
            allow_private,
        }
    }
}

impl PushConfigStore for SafePushConfigStore {
    fn is_process_local(&self) -> bool {
        true
    }

    fn set<'a>(
        &'a self,
        config: TaskPushNotificationConfig,
    ) -> Pin<Box<dyn std::future::Future<Output = A2aResult<TaskPushNotificationConfig>> + Send + 'a>>
    {
        Box::pin(async move {
            if let Err(reason) = validate_push_url(&config.url, self.allow_private).await {
                return Err(A2aError::invalid_params(reason));
            }
            self.inner.set(config).await
        })
    }

    fn get<'a>(
        &'a self,
        task_id: &'a str,
        id: &'a str,
    ) -> Pin<
        Box<
            dyn std::future::Future<Output = A2aResult<Option<TaskPushNotificationConfig>>>
                + Send
                + 'a,
        >,
    > {
        self.inner.get(task_id, id)
    }

    fn list<'a>(
        &'a self,
        task_id: &'a str,
    ) -> Pin<
        Box<
            dyn std::future::Future<Output = A2aResult<Vec<TaskPushNotificationConfig>>>
                + Send
                + 'a,
        >,
    > {
        self.inner.list(task_id)
    }

    fn delete<'a>(
        &'a self,
        task_id: &'a str,
        id: &'a str,
    ) -> Pin<Box<dyn std::future::Future<Output = A2aResult<()>> + Send + 'a>> {
        self.inner.delete(task_id, id)
    }

    fn count(
        &self,
    ) -> Pin<Box<dyn std::future::Future<Output = A2aResult<Option<usize>>> + Send + '_>> {
        self.inner.count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn safe_store_validates_urls_and_delegates() {
        let store = SafePushConfigStore::new(true);
        assert!(store.is_process_local());
        let config = TaskPushNotificationConfig::new("t1", "http://127.0.0.1/hook");
        let stored = store.set(config.clone()).await.unwrap();
        assert_eq!(stored.url, "http://127.0.0.1/hook");
        let stored = store
            .get("t1", stored.id.as_deref().unwrap_or("t1"))
            .await
            .unwrap();
        assert!(stored.is_some());
        assert_eq!(store.list("t1").await.unwrap().len(), 1);
        let _ = store.count().await.unwrap();
        let id = store.list("t1").await.unwrap()[0]
            .id
            .clone()
            .unwrap_or_else(|| "t1".to_owned());
        store.delete("t1", &id).await.unwrap();
        assert!(store.list("t1").await.unwrap().is_empty());

        let strict = SafePushConfigStore::new(false);
        let err = strict
            .set(TaskPushNotificationConfig::new(
                "t1",
                "http://127.0.0.1/hook",
            ))
            .await
            .unwrap_err();
        assert_eq!(err.message, PUSH_URL_REJECTED);
        let err = strict
            .set(TaskPushNotificationConfig::new("t1", "ftp://example.com/x"))
            .await
            .unwrap_err();
        assert_eq!(err.message, "push URL must use http or https");
    }

    #[tokio::test]
    async fn safe_sender_validates_before_delivery() {
        use a2a_protocol_types::events::StreamResponse;
        use a2a_protocol_types::task::{ContextId, Task, TaskState, TaskStatus};
        let sender = SafePushSender::new(false);
        assert!(sender.allows_private_urls());
        assert!(sender.allows_webhook_url("https://example.com/h"));
        assert!(!sender.requires_https());
        let _ = sender.max_delivery_duration();
        let event = StreamResponse::Task(Task::new(
            "t",
            ContextId::new("c"),
            TaskStatus::new(TaskState::Completed),
        ));
        let config = TaskPushNotificationConfig::new("t", "http://127.0.0.1/hook");
        let err = sender
            .send("http://127.0.0.1/hook", &event, &config)
            .await
            .unwrap_err();
        assert_eq!(err.message, PUSH_URL_REJECTED);
        let permissive = SafePushSender::new(true);
        assert!(permissive.allows_private_urls());
    }

    #[tokio::test]
    async fn rejects_bad_schemes_and_private_urls() {
        assert_eq!(
            validate_push_url("ftp://example.com/x", true)
                .await
                .unwrap_err(),
            "push URL must use http or https"
        );
        assert!(validate_push_url("http://", true).await.is_err());
        assert!(validate_push_url("http://127.0.0.1/x", true).await.is_ok());
        assert_eq!(
            validate_push_url("http://127.0.0.1/x", false)
                .await
                .unwrap_err(),
            PUSH_URL_REJECTED
        );
        assert_eq!(
            validate_push_url("http://169.254.169.254/latest", false)
                .await
                .unwrap_err(),
            PUSH_URL_REJECTED
        );
        assert_eq!(
            validate_push_url("http://[::1]/x", false)
                .await
                .unwrap_err(),
            PUSH_URL_REJECTED
        );
        assert_eq!(
            validate_push_url("http://localhost/x", false)
                .await
                .unwrap_err(),
            PUSH_URL_REJECTED
        );
        assert!(validate_push_url("http://8.8.8.8/x", false).await.is_ok());
    }
}
