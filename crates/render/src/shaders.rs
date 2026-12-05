//! WGSL source with development hot reload.
//!
//! Every shader is compiled into the binary (`embedded`). In development the
//! same file on disk can override it, and edits are picked up while running.
//! Changes are detected by modification time (polled), which is robust across
//! editors that replace files instead of writing in place.

use std::path::PathBuf;
use std::time::SystemTime;

pub struct ShaderFile {
    path: Option<PathBuf>,
    embedded: &'static str,
    seen: Option<SystemTime>,
}

impl ShaderFile {
    pub fn embedded(src: &'static str) -> Self {
        Self { path: None, embedded: src, seen: None }
    }

    /// Uses the file on disk when it exists, otherwise the embedded copy.
    pub fn with_override(src: &'static str, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let seen = mtime(&path);
        Self { path: Some(path), embedded: src, seen }
    }

    /// The current source text.
    pub fn source(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_else(|| self.embedded.to_string())
    }

    /// `Some(new text)` if the file changed since the last call.
    pub fn poll_changed(&mut self) -> Option<String> {
        let path = self.path.as_ref()?;
        let now = mtime(path);
        if now == self.seen {
            return None;
        }
        self.seen = now;
        now?; // file vanished: keep what we have
        std::fs::read_to_string(path).ok()
    }
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_never_reports_change() {
        let mut s = ShaderFile::embedded("a");
        assert_eq!(s.source(), "a");
        assert!(s.poll_changed().is_none());
    }

    #[test]
    fn override_is_read_and_changes_are_reported_once() {
        let dir = std::env::temp_dir().join(format!("hv-shader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.wgsl");
        std::fs::write(&f, "one").unwrap();
        let mut s = ShaderFile::with_override("embedded", &f);
        assert_eq!(s.source(), "one");
        assert!(s.poll_changed().is_none());
        std::thread::sleep(std::time::Duration::from_millis(1100)); // mtime granularity
        std::fs::write(&f, "two").unwrap();
        assert_eq!(s.poll_changed().as_deref(), Some("two"));
        assert!(s.poll_changed().is_none());
        std::fs::remove_file(&f).unwrap();
        assert!(s.poll_changed().is_none());
        assert_eq!(s.source(), "embedded");
        let _ = std::fs::remove_dir_all(dir);
    }
}
