use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use a2a_protocol_server::store::{InMemoryTaskStore, TaskStore};
use a2a_protocol_types::error::A2aResult;
use a2a_protocol_types::message::Message;
use a2a_protocol_types::params::ListTasksParams;
use a2a_protocol_types::responses::TaskListResponse;
use a2a_protocol_types::task::{Task, TaskId};
use tokio::sync::Mutex;

pub const MAX_FINISHED_TASKS: usize = 1000;

/// In-memory task store keeping only the newest finished tasks.
///
/// Active (non-terminal) tasks are never evicted.
pub struct BoundedTaskStore {
    inner: Arc<InMemoryTaskStore>,
    finished: Mutex<VecDeque<TaskId>>,
}

impl Default for BoundedTaskStore {
    fn default() -> Self {
        Self::new()
    }
}

impl BoundedTaskStore {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(InMemoryTaskStore::new()),
            finished: Mutex::new(VecDeque::new()),
        }
    }

    pub fn with_inner(inner: Arc<InMemoryTaskStore>) -> Self {
        Self {
            inner,
            finished: Mutex::new(VecDeque::new()),
        }
    }

    async fn track(&self, task: &Task) {
        if !task.status.state.is_terminal() {
            return;
        }
        let mut finished = self.finished.lock().await;
        if let Some(pos) = finished.iter().position(|id| id == &task.id) {
            finished.remove(pos);
        }
        finished.push_back(task.id.clone());
        while finished.len() > MAX_FINISHED_TASKS {
            if let Some(oldest) = finished.pop_front() {
                let _ = self.inner.delete(&oldest).await;
            }
        }
    }
}

impl TaskStore for BoundedTaskStore {
    fn save<'a>(
        &'a self,
        task: &'a Task,
    ) -> Pin<Box<dyn Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            self.inner.save(task).await?;
            self.track(task).await;
            Ok(())
        })
    }

    fn get<'a>(
        &'a self,
        id: &'a TaskId,
    ) -> Pin<Box<dyn Future<Output = A2aResult<Option<Task>>> + Send + 'a>> {
        self.inner.get(id)
    }

    fn list<'a>(
        &'a self,
        params: &'a ListTasksParams,
    ) -> Pin<Box<dyn Future<Output = A2aResult<TaskListResponse>> + Send + 'a>> {
        self.inner.list(params)
    }

    fn insert_if_absent<'a>(
        &'a self,
        task: &'a Task,
    ) -> Pin<Box<dyn Future<Output = A2aResult<bool>> + Send + 'a>> {
        Box::pin(async move {
            let inserted = self.inner.insert_if_absent(task).await?;
            if inserted {
                self.track(task).await;
            }
            Ok(inserted)
        })
    }

    fn delete<'a>(
        &'a self,
        id: &'a TaskId,
    ) -> Pin<Box<dyn Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut finished = self.finished.lock().await;
                if let Some(pos) = finished.iter().position(|existing| existing == id) {
                    finished.remove(pos);
                }
            }
            self.inner.delete(id).await
        })
    }

    fn count<'a>(&'a self) -> Pin<Box<dyn Future<Output = A2aResult<u64>> + Send + 'a>> {
        self.inner.count()
    }

    fn is_process_local(&self) -> bool {
        true
    }

    fn save_appending_history<'a>(
        &'a self,
        task: &'a Task,
        messages: &'a [Message],
        limit: a2a_protocol_server::store::HistoryLimit,
    ) -> Pin<Box<dyn Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            self.inner
                .save_appending_history(task, messages, limit)
                .await?;
            self.track(task).await;
            Ok(())
        })
    }

    fn save_status_delta<'a>(
        &'a self,
        task: &'a Task,
    ) -> Pin<Box<dyn Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            self.inner.save_status_delta(task).await?;
            self.track(task).await;
            Ok(())
        })
    }

    fn save_artifact_delta<'a>(
        &'a self,
        task: &'a Task,
        delta: a2a_protocol_server::store::ArtifactDelta,
    ) -> Pin<Box<dyn Future<Output = A2aResult<()>> + Send + 'a>> {
        self.inner.save_artifact_delta(task, delta)
    }

    fn supports_event_log(&self) -> bool {
        self.inner.supports_event_log()
    }

    fn append_event<'a>(
        &'a self,
        task_id: &'a TaskId,
        seq: u64,
        event: &'a a2a_protocol_types::events::StreamResponse,
    ) -> Pin<Box<dyn Future<Output = A2aResult<()>> + Send + 'a>> {
        self.inner.append_event(task_id, seq, event)
    }

    fn last_event_seq<'a>(
        &'a self,
        task_id: &'a TaskId,
    ) -> Pin<Box<dyn Future<Output = A2aResult<u64>> + Send + 'a>> {
        self.inner.last_event_seq(task_id)
    }

    fn read_events<'a>(
        &'a self,
        task_id: &'a TaskId,
        after_seq: u64,
        limit: usize,
    ) -> Pin<
        Box<
            dyn Future<Output = A2aResult<Vec<a2a_protocol_server::store::RecordedEvent>>>
                + Send
                + 'a,
        >,
    > {
        self.inner.read_events(task_id, after_seq, limit)
    }

    fn earliest_event_seq<'a>(
        &'a self,
        task_id: &'a TaskId,
    ) -> Pin<Box<dyn Future<Output = A2aResult<Option<u64>>> + Send + 'a>> {
        self.inner.earliest_event_seq(task_id)
    }

    fn supports_idempotency(&self) -> bool {
        self.inner.supports_idempotency()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use a2a_protocol_types::task::{ContextId, TaskState, TaskStatus};

    fn finished_task(index: usize) -> Task {
        Task::new(
            format!("t-{index}"),
            ContextId::new("c"),
            TaskStatus::new(TaskState::Completed),
        )
    }

    #[tokio::test]
    async fn delegates_delta_history_list_count_delete_and_log() {
        let store = BoundedTaskStore::new();
        let task = finished_task(1);
        store.save(&task).await.unwrap();
        let params = ListTasksParams::default();
        let listed = store.list(&params).await.unwrap();
        assert_eq!(listed.tasks.len(), 1);
        assert_eq!(store.count().await.unwrap(), 1);
        let mut working = Task::new(
            "w",
            ContextId::new("c"),
            TaskStatus::new(TaskState::Working),
        );
        working.status = TaskStatus::new(TaskState::Completed);
        store.save_status_delta(&working).await.unwrap();
        let delta = a2a_protocol_server::store::ArtifactDelta::Pushed { index: 0 };
        let _ = store.save_artifact_delta(&task, delta).await;
        let history = vec![a2a_protocol_types::message::Message::user_text("m", "hi")];
        store
            .save_appending_history(
                &task,
                &history,
                a2a_protocol_server::store::HistoryLimit::new(10, 1024),
            )
            .await
            .unwrap();
        assert!(store.supports_event_log());
        let event = a2a_protocol_types::events::StreamResponse::Task(task.clone());
        store.append_event(&task.id, 1, &event).await.unwrap();
        assert!(store.last_event_seq(&task.id).await.unwrap() >= 1);
        let events = store.read_events(&task.id, 0, 10).await.unwrap();
        assert!(!events.is_empty());
        let _ = store.earliest_event_seq(&task.id).await;
        store.delete(&task.id).await.unwrap();
        assert!(store.get(&task.id).await.unwrap().is_none());
        let store2 = BoundedTaskStore::new();
        let inserted = store2.insert_if_absent(&task).await.unwrap();
        assert!(inserted);
        assert!(!store2.insert_if_absent(&task).await.unwrap());
        assert!(store2.supports_idempotency());
    }

    #[tokio::test]
    async fn evicts_oldest_finished_but_keeps_active() {
        let store = BoundedTaskStore::new();
        let active = Task::new(
            "active",
            ContextId::new("c"),
            TaskStatus::new(TaskState::Working),
        );
        store.save(&active).await.unwrap();
        for i in 0..MAX_FINISHED_TASKS + 5 {
            store.save(&finished_task(i)).await.unwrap();
        }
        assert!(store.get(&TaskId::new("active")).await.unwrap().is_some());
        assert!(store.get(&TaskId::new("t-0")).await.unwrap().is_none());
        assert!(store.get(&TaskId::new("t-4")).await.unwrap().is_none());
        assert!(
            store
                .get(&TaskId::new(format!("t-{}", MAX_FINISHED_TASKS + 4)))
                .await
                .unwrap()
                .is_some()
        );
    }
}
