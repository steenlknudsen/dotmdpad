//! Crash recovery (desktop). While documents have unsaved changes, copies are kept in the
//! app's data folder. If dotMDpad ends without saving (crash, power cut, killed by the
//! system), the next start brings them back.
//!
//! Every running instance holds an exclusive lock on its own `<id>.lock` file and writes one
//! `<id>~<key>.txt` copy per unsaved document (`key` identifies the tab). The operating system
//! releases the lock when the process ends, however it ends, so copies whose lock can be taken
//! belong to an instance that is gone, and a running window's work is never taken over.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

const HEADER: &str = "dotmdpad-recovery 1\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIdentity(u64, u128);

#[cfg(unix)]
pub fn file_identity(file: &File) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = file.metadata()?;
    Ok(FileIdentity(meta.dev(), meta.ino().into()))
}

#[cfg(windows)]
pub fn file_identity(file: &File) -> io::Result<FileIdentity> {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx};

    let mut id = FILE_ID_INFO::default();
    // SAFETY: `file` owns this live handle and `id` is a writable buffer of the requested type.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(io::Error::other)?;
    Ok(FileIdentity(id.VolumeSerialNumber, u128::from_le_bytes(id.FileId.Identifier)))
}

#[cfg(not(any(unix, windows)))]
pub fn file_identity(_file: &File) -> io::Result<FileIdentity> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// An unsaved document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The file the document belongs to (`None` for a new document).
    pub path: Option<PathBuf>,
    pub identity: Option<FileIdentity>,
    pub name: String,
    pub crlf: bool,
    pub text: String,
}

impl Snapshot {
    pub(crate) fn detach(&mut self) {
        if self.path.take().is_some() {
            self.name = format!("Recovered copy of {}", self.name);
        }
        self.identity = None;
    }

    fn encode(&self, moving: bool) -> String {
        let path = self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let marker = if moving { "moving: true\n" } else { "" };
        let identity = self.identity.map_or_else(String::new, |FileIdentity(volume, file)| {
            format!("file-id: {volume}:{file}\n")
        });
        format!("{HEADER}path: {path}\nname: {}\ncrlf: {}\n{identity}{marker}\n{}", self.name, self.crlf, self.text)
    }

    fn decode(data: &str) -> Option<Self> {
        let (header, text) = data.strip_prefix(HEADER)?.split_once("\n\n")?;
        let mut snapshot = Self { path: None, identity: None, name: String::new(), crlf: false, text: text.to_owned() };
        let mut moving = false;
        for line in header.lines() {
            if let Some(path) = line.strip_prefix("path: ") {
                snapshot.path = (!path.is_empty()).then(|| PathBuf::from(path));
            } else if let Some(name) = line.strip_prefix("name: ") {
                name.clone_into(&mut snapshot.name);
            } else if let Some(crlf) = line.strip_prefix("crlf: ") {
                snapshot.crlf = crlf == "true";
            } else if let Some((volume, file)) = line.strip_prefix("file-id: ").and_then(|id| id.split_once(':')) {
                snapshot.identity = volume.parse().ok().zip(file.parse().ok()).map(|(v, f)| FileIdentity(v, f));
            } else if line == "moving: true" {
                moving = true;
            }
        }
        if moving {
            // Neither path can be trusted after an interrupted rename; keep the draft separate.
            snapshot.detach();
        }
        (!snapshot.name.is_empty()).then_some(snapshot)
    }
}

/// This instance's recovery slot.
pub struct Recovery {
    dir: PathBuf,
    id: String,
    lock: Option<File>,
    /// Keys with a copy on disk, and whether the filename marks it as a detached draft.
    written: HashMap<u64, bool>,
}

type ClaimSnapshot<'a> = dyn FnMut(u64, bool) -> io::Result<()> + 'a;

impl Recovery {
    /// Claim a recovery slot in `dir` (created if needed).
    pub fn start(dir: PathBuf) -> io::Result<Self> {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fs::create_dir_all(&dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("{}-{nanos}-{seq}", std::process::id());
        let tmp_lock = dir.join(format!("{id}.lock.tmp"));
        let lock = fs::OpenOptions::new().write(true).create_new(true).open(&tmp_lock)?;
        // Lock before publishing `{id}.lock` so no racing `take_orphans` can lock and unlink it.
        if let Err(e) = lock.try_lock().map_err(io::Error::other) {
            drop(lock);
            let _ = fs::remove_file(&tmp_lock);
            return Err(e);
        }
        let lock_path = dir.join(format!("{id}.lock"));
        if let Err(e) = fs::rename(&tmp_lock, &lock_path) {
            drop(lock);
            let _ = fs::remove_file(&tmp_lock);
            return Err(e);
        }
        Ok(Self { dir, id, lock: Some(lock), written: HashMap::new() })
    }

    fn copy_path(&self, key: u64, detached: bool) -> PathBuf {
        let suffix = if detached { ".detached.txt" } else { ".txt" };
        self.dir.join(format!("{}~{key}{suffix}", self.id))
    }

    /// Visit snapshots left by dead instances, in their original tab order. The callback
    /// can claim a snapshot for a tab, optionally detaching it from its original file.
    pub fn take_orphans(&mut self, mut restore: impl FnMut(Snapshot, &mut ClaimSnapshot<'_>)) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        let locks: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| lock_id(p).is_some()).collect();
        for lock in locks {
            let Some(owner) = lock_id(&lock) else { continue };
            if owner == self.id {
                continue;
            }
            let Ok(guard) = fs::OpenOptions::new().write(true).open(&lock) else { continue };
            if guard.try_lock().is_err() {
                continue;
            }
            let prefix = format!("{owner}~");
            let Ok(entries) = fs::read_dir(&self.dir).and_then(|entries| entries.collect::<io::Result<Vec<_>>>()) else {
                continue;
            };
            let mut copies: Vec<(u64, bool, PathBuf)> = Vec::new();
            let mut stale_temps: Vec<PathBuf> = Vec::new();
            for entry in entries {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let Some(rest) = name.strip_prefix(&prefix) else { continue };
                if rest.ends_with(".tmp") {
                    stale_temps.push(entry.path());
                    continue;
                }
                let Some(key) = rest.strip_suffix(".txt") else { continue };
                let (key, detached) = key.strip_suffix(".detached").map_or((key, false), |key| (key, true));
                if let Ok(key) = key.parse() {
                    copies.push((key, detached, entry.path()));
                }
            }
            for tmp in stale_temps {
                let _ = fs::remove_file(tmp);
            }
            copies.sort();
            let mut left = 0;
            for (_, detached, path) in copies {
                let mut claimed = false;
                let mut corrupt = false;
                match fs::read_to_string(&path) {
                    Ok(data) => match Snapshot::decode(&data) {
                        Some(mut snapshot) => {
                            if detached {
                                snapshot.detach();
                            }
                            restore(snapshot, &mut |key, detach| {
                                if claimed || self.written.contains_key(&key) {
                                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                                }
                                // The filename records the decision in the same atomic move as the claim.
                                let detached = detached || detach;
                                fs::rename(&path, self.copy_path(key, detached))?;
                                self.written.insert(key, detached);
                                claimed = true;
                                Ok(())
                            });
                        }
                        None => corrupt = true,
                    },
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => corrupt = true,
                    Err(_) => {}
                }
                if corrupt {
                    let _ = fs::remove_file(&path);
                } else if !claimed {
                    left += 1;
                }
            }
            drop(guard);
            if left == 0 {
                let _ = fs::remove_file(lock);
            }
        }
    }

    /// Keep a copy of the unsaved document `key` (atomically replacing the previous one).
    pub fn write(&mut self, key: u64, snapshot: &Snapshot) -> io::Result<()> {
        self.write_snapshot(key, snapshot, false)
    }

    pub fn write_before_move(&mut self, key: u64, snapshot: &Snapshot) -> io::Result<()> {
        self.write_snapshot(key, snapshot, true)
    }

    fn write_snapshot(&mut self, key: u64, snapshot: &Snapshot, moving: bool) -> io::Result<()> {
        let tmp = self.dir.join(format!("{}~{key}.tmp", self.id));
        let detached = self.written.get(&key).copied().unwrap_or(false);
        let result = (|| {
            let mut file = File::create(&tmp)?;
            file.write_all(snapshot.encode(moving).as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, self.copy_path(key, detached))
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        self.written.insert(key, detached);
        Ok(())
    }

    /// Document `key` was saved, discarded or closed: forget its copy.
    pub fn clear(&mut self, key: u64) {
        if let Err(e) = self.try_clear(key) {
            log::warn!("Could not clear the recovery copy: {e}");
        }
    }

    pub fn try_clear(&mut self, key: u64) -> io::Result<()> {
        if let Some(&detached) = self.written.get(&key) {
            match fs::remove_file(self.copy_path(key, detached)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            self.written.remove(&key);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn has_copy(&self, key: u64) -> bool {
        self.written.contains_key(&key)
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
        for (key, detached) in std::mem::take(&mut self.written) {
            let _ = fs::remove_file(self.copy_path(key, detached));
        }
        self.lock = None;
        let _ = fs::remove_file(self.dir.join(format!("{}.lock", self.id)));
    }
}

fn lock_id(path: &Path) -> Option<String> {
    (path.extension()? == "lock").then(|| path.file_stem().map(|s| s.to_string_lossy().into_owned())).flatten()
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
        Snapshot { path: path.map(PathBuf::from), identity: path.map(|_| FileIdentity(42, 123)), name: "notes.md".into(), crlf: true, text: text.into() }
    }

    fn claim_all(recovery: &mut Recovery) -> Vec<String> {
        let mut texts = Vec::new();
        recovery.take_orphans(|snapshot, claim| {
            claim(texts.len() as u64 + 1, false).unwrap();
            texts.push(snapshot.text);
        });
        texts
    }

    #[test]
    fn snapshots_round_trip() {
        for s in [snap("# Hi\n\nText\n\n\nwith blank lines\n", Some(r"C:\Docs\notes.md")), snap("", None)] {
            assert_eq!(Snapshot::decode(&s.encode(false)), Some(s));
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

        let mut second = Recovery::start(dir.clone()).unwrap();
        assert_eq!(claim_all(&mut second), ["tab one", "tab two"], "in tab order");
        assert!(claim_all(&mut second).is_empty(), "only once");
        second.crash();

        let mut third = Recovery::start(dir.clone()).unwrap();
        assert_eq!(claim_all(&mut third), ["tab one", "tab two"], "still recoverable before any new edit");
        drop(third);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "everything cleaned up");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_instance_is_never_taken_over() {
        let dir = temp_dir("alive");
        let mut first = Recovery::start(dir.clone()).unwrap();
        first.write(1, &snap("still editing", None)).unwrap();
        let mut second = Recovery::start(dir.clone()).unwrap();
        assert!(claim_all(&mut second).is_empty());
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
        let mut second = Recovery::start(dir.clone()).unwrap();
        second.take_orphans(|snapshot, _| assert_eq!(snapshot.path.as_deref(), Some(Path::new("b.md"))));
        drop(second);
        let mut third = Recovery::start(dir.clone()).unwrap();
        assert_eq!(claim_all(&mut third), ["work on b"]);
        drop(third);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_move_leaves_the_original_snapshot() {
        let dir = temp_dir("failed-move");
        let mut first = Recovery::start(dir.clone()).unwrap();
        first.write(1, &snap("unsaved", None)).unwrap();
        first.crash();

        let mut second = Recovery::start(dir.clone()).unwrap();
        let destination = second.copy_path(1, false);
        fs::create_dir(&destination).unwrap();
        let mut visited = false;
        second.take_orphans(|_, claim| {
            visited = true;
            assert!(claim(1, false).is_err());
        });
        assert!(visited);
        fs::remove_dir(destination).unwrap();
        assert_eq!(claim_all(&mut second), ["unsaved"]);
        drop(second);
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

    #[test]
    fn corrupt_snapshots_and_stale_temps_are_cleaned_up() {
        let dir = temp_dir("corrupt");
        let first = Recovery::start(dir.clone()).unwrap();
        let corrupt_txt = first.copy_path(1, false);
        let stale_tmp = dir.join(format!("{}~2.tmp", first.id));
        fs::write(&corrupt_txt, "not a valid recovery snapshot").unwrap();
        fs::write(&stale_tmp, "partial write").unwrap();
        first.crash();

        let mut second = Recovery::start(dir.clone()).unwrap();
        assert!(claim_all(&mut second).is_empty());
        assert!(!corrupt_txt.exists());
        assert!(!stale_tmp.exists());
        drop(second);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_crashed_session_lock_is_cleaned_up_and_same_tick_ids_are_unique() {
        let dir = temp_dir("empty-lock");
        let a = Recovery::start(dir.clone()).unwrap();
        let b = Recovery::start(dir.clone()).unwrap();
        assert_ne!(a.id, b.id);
        a.crash();
        b.crash();

        let mut c = Recovery::start(dir.clone()).unwrap();
        assert!(claim_all(&mut c).is_empty());
        drop(c);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
