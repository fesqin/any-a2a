use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

const MAX_SESSIONS: usize = 10_000;

/// Persistent LRU mapping from A2A context id to an agent-native session id.
#[derive(Debug)]
pub struct SessionStore {
    path: Option<PathBuf>,
    inner: Mutex<SessionMap>,
    locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

#[derive(Debug, Default)]
struct SessionMap {
    entries: Vec<(String, String)>,
}

impl SessionMap {
    fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            let entry = self.entries.remove(pos);
            self.entries.push(entry);
        }
    }

    fn remember(&mut self, key: &str, value: &str) {
        self.entries.retain(|(k, _)| k != key);
        self.entries.push((key.to_owned(), value.to_owned()));
        while self.entries.len() > MAX_SESSIONS {
            self.entries.remove(0);
        }
    }

    fn forget(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }

    fn to_json(&self) -> serde_json::Map<String, serde_json::Value> {
        self.entries
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect()
    }

    fn from_json(value: &serde_json::Value) -> Self {
        let mut map = Self::default();
        if let Some(obj) = value.as_object() {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    map.entries.push((k.clone(), s.to_owned()));
                }
            }
        }
        let len = map.entries.len();
        if len > MAX_SESSIONS {
            map.entries.drain(0..len - MAX_SESSIONS);
        }
        map
    }
}

impl SessionStore {
    pub fn new(path: Option<PathBuf>) -> Self {
        let map = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .map(|v| SessionMap::from_json(&v))
            .unwrap_or_default();
        Self {
            path,
            inner: Mutex::new(map),
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn get(&self, key: Option<&str>) -> Option<String> {
        let key = key?;
        self.inner
            .lock()
            .ok()
            .and_then(|m| m.get(key).map(str::to_owned))
    }

    pub fn touch(&self, key: Option<&str>) {
        if let Some(key) = key
            && let Ok(mut m) = self.inner.lock()
        {
            m.touch(key);
        }
    }

    pub fn remember(&self, key: Option<&str>, value: &str) {
        let Some(key) = key else { return };
        let snapshot = {
            let Ok(mut m) = self.inner.lock() else { return };
            m.remember(key, value);
            m.to_json()
        };
        self.save(&snapshot);
    }

    pub fn forget(&self, key: Option<&str>) {
        let Some(key) = key else { return };
        let snapshot = {
            let Ok(mut m) = self.inner.lock() else { return };
            m.forget(key);
            m.to_json()
        };
        self.save(&snapshot);
    }

    fn save(&self, data: &serde_json::Map<String, serde_json::Value>) {
        let Some(path) = &self.path else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(text) = serde_json::to_string_pretty(data) else {
            return;
        };
        let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// Per-context lock guarding a whole turn.
    pub fn context_lock(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.locks.lock().expect("locks mutex poisoned");
        locks
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }
}

/// Default state directory for an agent and working directory.
pub fn default_state_dir(agent: &str, working_dir: &Path) -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| Path::new(v).is_absolute())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|h| PathBuf::from(h).join("any-a2a/state"))
        })
        .unwrap_or_else(|| PathBuf::from(".any-a2a-state"));
    let canonical =
        std::fs::canonicalize(working_dir).unwrap_or_else(|_| working_dir.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let short: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    base.join("a2a-adapter").join(agent).join(short)
}

pub fn default_session_store(agent: &str, working_dir: &Path) -> SessionStore {
    SessionStore::new(Some(
        default_state_dir(agent, working_dir).join("sessions.json"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_forgets_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.json");
        let store = SessionStore::new(Some(path.clone()));
        store.remember(Some("ctx"), "sess-1");
        assert_eq!(store.get(Some("ctx")).as_deref(), Some("sess-1"));
        assert_eq!(store.get(None), None);
        let reloaded = SessionStore::new(Some(path.clone()));
        assert_eq!(reloaded.get(Some("ctx")).as_deref(), Some("sess-1"));
        reloaded.forget(Some("ctx"));
        assert_eq!(reloaded.get(Some("ctx")), None);
        let reloaded2 = SessionStore::new(Some(path));
        assert_eq!(reloaded2.get(Some("ctx")), None);
    }

    #[test]
    fn session_store_is_bounded() {
        let mut map = SessionMap::default();
        for i in 0..MAX_SESSIONS + 5 {
            map.remember(&format!("c{i}"), "s");
        }
        assert_eq!(map.entries.len(), MAX_SESSIONS);
        assert_eq!(map.get("c0"), None);
        assert_eq!(map.get("c4"), None);
        assert!(map.get(&format!("c{}", MAX_SESSIONS + 4)).is_some());
    }

    #[test]
    fn context_locks_are_shared_per_key() {
        let store = SessionStore::new(None);
        let a = store.context_lock("x");
        let b = store.context_lock("x");
        let c = store.context_lock("y");
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!Arc::ptr_eq(&a, &c));
    }
}
