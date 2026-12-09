//! Recursive filesystem watcher built on `notify`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::FsError;

/// Normalized filesystem change event emitted by [`ProjectWatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// File or directory created.
    Created(PathBuf),
    /// File contents or metadata modified.
    Modified(PathBuf),
    /// File or directory removed.
    Removed(PathBuf),
}

/// Active recursive directory watcher. Watching stops when dropped.
pub struct ProjectWatcher {
    _watcher: RecommendedWatcher,
}

impl ProjectWatcher {
    /// Starts watching `root` recursively and returns `(watcher, event_receiver)`.
    pub fn new(root: &Path) -> Result<(Self, Receiver<WatchEvent>), FsError> {
        let (tx, rx) = mpsc::channel();
        let mut watcher =
            notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
                let Ok(event) = res else {
                    return;
                };
                for path in event.paths {
                    if path.components().any(|c| c.as_os_str() == ".git") {
                        continue;
                    }
                    let mapped = match event.kind {
                        EventKind::Create(_) => Some(WatchEvent::Created(path)),
                        EventKind::Modify(_) => Some(WatchEvent::Modified(path)),
                        EventKind::Remove(_) => Some(WatchEvent::Removed(path)),
                        _ => None,
                    };
                    if let Some(ev) = mapped {
                        let _ = tx.send(ev);
                    }
                }
            })
            .map_err(|err| FsError::Watch(err.to_string()))?;

        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|err| FsError::Watch(err.to_string()))?;

        Ok((Self { _watcher: watcher }, rx))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::ProjectWatcher;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("openide-watch-test-{label}-{nanos}"))
    }

    #[test]
    fn emits_events_on_file_creation_and_modification() {
        let root = temp_dir("watch");
        fs::create_dir_all(&root).unwrap();

        let (_watcher, rx) = ProjectWatcher::new(&root).unwrap();
        let target = root.join("watched.txt");
        fs::write(&target, "v1").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        fs::write(&target, "v2").unwrap();

        let mut received = false;
        for _ in 0..20 {
            if rx.recv_timeout(Duration::from_millis(100)).is_ok() {
                received = true;
                break;
            }
        }
        assert!(received);

        let _ = fs::remove_dir_all(&root);
    }
}
