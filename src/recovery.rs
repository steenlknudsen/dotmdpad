//! Crash recovery (desktop). While documents have unsaved changes, copies are kept in the
//! app's data folder. If dotMDpad ends without saving (crash, power cut, killed by the
//! system), the next start brings them back.
//!
//! Every running instance holds an exclusive lock on its own `<id>.lock` file and writes one
//! `<id>~<key>.txt` copy per unsaved document (`key` identifies the tab). The operating system
//! releases the lock when the process ends, however it ends, so copies whose lock can be taken
//! belong to an instance that is gone, and a running window's work is never taken over.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

const HEADER: &str = "dotmdpad-recovery 1\n";

/// An unsaved document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The file the document belongs to (`None` for a new document).
    pub path: Option<PathBuf>,
    pub name: String,
    pub crlf: bool,
    pub text: String,
}

impl Snapshot {
    fn encode(&self) -> String {
        let path = self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{HEADER}path: {path}\nname: {}\ncrlf: {}\n\n{}", self.name, self.crlf, self.text)
    }

    fn decode(data: &str) -> Option<Self> {
        let (header, text) = data.strip_prefix(HEADER)?.split_once("\n\n")?;
        let mut snapshot = Self { path: None, name: String::new(), crlf: false, text: text.to_owned() };
        for line in header.lines() {
            if let Some(path) = line.strip_prefix("path: ") {
                snapshot.path = (!path.is_empty()).then(|| PathBuf::from(path));
            } else if let Some(name) = line.strip_prefix("name: ") {
                name.clone_into(&mut snapshot.name);
            } else if let Some(crlf) = line.strip_prefix("crlf: ") {
                snapshot.crlf = crlf == "true";
            }
        }
        (!snapshot.name.is_empty()).then_some(snapshot)
    }
}

/// This instance's recovery slot.
pub struct Recovery {
    dir: PathBuf,
    id: String,
    lock: Option<File>,
    /// Keys with a copy on disk.
    written: HashSet<u64>,
}

impl Recovery {
    /// Claim a recovery slot in `dir` (created if needed).
    pub fn start(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let id = format!("{}-{nanos}", std::process::id());
        let lock = File::create(dir.join(format!("{id}.lock")))?;
        // Without a working lock other windows couldn't tell this one is alive: no recovery then.
        lock.try_lock().map_err(io::Error::other)?;
        Ok(Self { dir, id, lock: Some(lock), written: HashSet::new() })
    }

    fn copy_path(&self, owner: &str, key: u64) -> PathBuf {
        self.dir.join(format!("{owner}~{key}.txt"))
    }

    /// Take the unsaved documents left behind by instances that ended without saving and that
    /// `accept` wants (in their original tab order). Taken copies are removed from disk: this
    /// instance keeps its own copies from now on, as the recovered documents are unsaved.
    pub fn take_orphans(&self, accept: impl Fn(&Snapshot) -> bool) -> Vec<Snapshot> {
        let Ok(entries) = fs::read_dir(&self.dir) else { return Vec::new() };
        let files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        let mut taken = Vec::new();
        for lock in &files {
            let Some(owner) = lock_id(lock) else { continue };
            if owner == self.id || !is_orphan(lock) {
                continue;
            }
            let prefix = format!("{owner}~");
            let mut copies: Vec<(u64, PathBuf)> = files
                .iter()
                .filter_map(|p| {
                    let name = p.file_name()?.to_str()?;
                    let key = name.strip_prefix(&prefix)?.strip_suffix(".txt")?.parse().ok()?;
                    Some((key, p.clone()))
                })
                .collect();
            copies.sort();
            let mut left = 0;
            for (_, path) in copies {
                match fs::read_to_string(&path).ok().as_deref().and_then(Snapshot::decode) {
                    Some(snapshot) if accept(&snapshot) => {
                        let _ = fs::remove_file(&path);
                        taken.push(snapshot);
                    }
                    _ => left += 1,
                }
            }
            if left == 0 {
                let _ = fs::remove_file(lock);
            }
        }
        taken
    }

    /// Keep a copy of the unsaved document `key` (atomically replacing the previous one).
    pub fn write(&mut self, key: u64, snapshot: &Snapshot) -> io::Result<()> {
        let tmp = self.dir.join(format!("{}~{key}.tmp", self.id));
        fs::write(&tmp, snapshot.encode())?;
        fs::rename(&tmp, self.copy_path(&self.id, key))?;
        self.written.insert(key);
        Ok(())
    }

    /// Document `key` was saved, discarded or closed: forget its copy.
    pub fn clear(&mut self, key: u64) {
        if self.written.remove(&key) {
            let _ = fs::remove_file(self.copy_path(&self.id, key));
        }
    }

    #[cfg(test)]
    pub fn has_copy(&self, key: u64) -> bool {
        self.written.contains(&key)
    }

    /// Simulate a crash: release the lock but leave the files behind.
    #[cfg(test)]
    pub fn crash(mut self) {
        self.lock = None;
        self.written.clear();
        std::mem::forget(self);
    }
}

impl Drop for Recovery {
    /// A normal exit: nothing to recover.
    fn drop(&mut self) {
        for key in std::mem::take(&mut self.written) {
            let _ = fs::remove_file(self.copy_path(&self.id, key));
        }
        self.lock = None;
        let _ = fs::remove_file(self.dir.join(format!("{}.lock", self.id)));
    }
}

fn lock_id(path: &Path) -> Option<String> {
    (path.extension()? == "lock").then(|| path.file_stem().map(|s| s.to_string_lossy().into_owned())).flatten()
}

/// Can the lock be taken (its owner is gone)?
fn is_orphan(lock: &Path) -> bool {
    fs::OpenOptions::new().write(true).open(lock).is_ok_and(|f| f.try_lock().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dotmdpad-recovery-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn snap(text: &str, path: Option<&str>) -> Snapshot {
        Snapshot { path: path.map(PathBuf::from), name: "notes.md".into(), crlf: true, text: text.into() }
    }

    #[test]
    fn snapshots_round_trip() {
        for s in [snap("# Hi\n\nText\n\n\nwith blank lines\n", Some(r"C:\Docs\notes.md")), snap("", None)] {
            assert_eq!(Snapshot::decode(&s.encode()), Some(s));
        }
        assert_eq!(Snapshot::decode("random text"), None);
    }

    #[test]
    fn a_crashed_instance_is_recovered_once_with_all_its_documents() {
        let dir = temp_dir("crash");
        let mut first = Recovery::start(dir.clone()).unwrap();
        first.write(7, &snap("tab two", None)).unwrap();
        first.write(3, &snap("tab one", Some("a.md"))).unwrap();
        first.crash();

        let second = Recovery::start(dir.clone()).unwrap();
        let texts: Vec<String> = second.take_orphans(|_| true).into_iter().map(|s| s.text).collect();
        assert_eq!(texts, ["tab one", "tab two"], "in tab order");
        assert!(second.take_orphans(|_| true).is_empty(), "only once");
        drop(second);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "everything cleaned up");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_instance_is_never_taken_over() {
        let dir = temp_dir("alive");
        let mut first = Recovery::start(dir.clone()).unwrap();
        first.write(1, &snap("still editing", None)).unwrap();
        let second = Recovery::start(dir.clone()).unwrap();
        assert!(second.take_orphans(|_| true).is_empty());
        drop(second);
        drop(first);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn declined_copies_stay_for_later() {
        let dir = temp_dir("declined");
        let mut first = Recovery::start(dir.clone()).unwrap();
        first.write(1, &snap("work on b", Some("b.md"))).unwrap();
        first.crash();
        let second = Recovery::start(dir.clone()).unwrap();
        assert!(second.take_orphans(|s| s.path.as_deref() == Some(Path::new("a.md"))).is_empty());
        drop(second);
        let third = Recovery::start(dir.clone()).unwrap();
        assert_eq!(third.take_orphans(|_| true).len(), 1);
        drop(third);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_clears_the_copy() {
        let dir = temp_dir("clear");
        let mut r = Recovery::start(dir.clone()).unwrap();
        r.write(5, &snap("x", None)).unwrap();
        assert!(r.has_copy(5));
        r.clear(5);
        assert!(!r.has_copy(5));
        assert_eq!(fs::read_dir(&dir).unwrap().filter(|e| lock_id(&e.as_ref().unwrap().path()).is_none()).count(), 0);
        drop(r);
        let _ = fs::remove_dir_all(&dir);
    }
}
