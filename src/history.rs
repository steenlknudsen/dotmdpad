//! Local version history (desktop): earlier versions of each file, kept in the app's data
//! folder, so any version can be compared with and restored, whatever auto-save did.
//!
//! * A version is stored whenever a file is saved (by hand or by auto-save). Saves within
//!   [`MERGE_WINDOW`] of each other update the newest version instead of adding one, so a busy
//!   editing session doesn't produce hundreds of near-identical copies.
//! * The file as it was before dotMDpad first saved it is kept as the "original" version and
//!   is never merged away.
//! * Changes made by other programs are stored as versions of their own.
//! * At most [`MAX_VERSIONS`] versions are kept per file; the oldest go first.
//!
//! Layout: `<root>/<hash of the file's path>/<unix milliseconds>[-original].md`, plus `path.txt`
//! naming the file the folder belongs to.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MERGE_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const MAX_VERSIONS: usize = 100;

/// Why a version was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Saved in dotMDpad (by hand or auto-save).
    Saved,
    /// The file as it was before dotMDpad first saved it.
    Original,
    /// Changed by another program.
    Outside,
    /// The text just before an older version was restored.
    BeforeRestore,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Saved, Kind::Original, Kind::Outside, Kind::BeforeRestore];

    fn suffix(self) -> &'static str {
        match self {
            Kind::Saved => "",
            Kind::Original => "-original",
            Kind::Outside => "-outside",
            Kind::BeforeRestore => "-before-restore",
        }
    }

    /// A short explanation for the version list (empty for ordinary saves).
    pub fn label(self) -> &'static str {
        match self {
            Kind::Saved => "",
            Kind::Original => "original",
            Kind::Outside => "changed elsewhere",
            Kind::BeforeRestore => "before restore",
        }
    }
}

/// One stored version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub file: PathBuf,
    pub time: SystemTime,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub struct History {
    root: PathBuf,
}

/// FNV-1a: a stable hash (unlike std's, which may change between Rust versions).
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

fn millis(time: SystemTime) -> u128 {
    time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

impl History {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub(crate) fn save_backup_dir(&self) -> PathBuf {
        self.root.join("save-backups")
    }

    pub(crate) fn save_lock_path(&self, doc: &Path) -> PathBuf {
        let key = strip_windows_verbatim(&canonical_preserving_missing(doc));
        self.root.join("save-locks").join(format!("{:016x}.lock", Self::key_hash(&key)))
    }

    fn key_hash(key: &str) -> u64 {
        let key = if cfg!(windows) { key.to_lowercase() } else { key.to_owned() };
        fnv1a(&key)
    }

    fn folder_for_key(&self, key: &str) -> PathBuf {
        self.root.join(format!("{:016x}", Self::key_hash(key)))
    }

    /// The folder holding the versions of `doc`.
    fn folder(&self, doc: &Path) -> PathBuf {
        let path = canonical_preserving_missing(doc);
        let key = strip_windows_verbatim(&path);
        self.folder_for_key(&key)
    }

    fn legacy_folder(&self, doc: &Path) -> PathBuf {
        let path = canonical_preserving_missing(doc);
        self.folder_for_key(&path.to_string_lossy())
    }

    fn existing_folder(&self, doc: &Path) -> PathBuf {
        let current = self.folder(doc);
        if current.is_dir() {
            return current;
        }
        let legacy = self.legacy_folder(doc);
        if legacy.is_dir() { legacy } else { current }
    }

    /// Versions of `doc`, newest first.
    pub fn versions(&self, doc: &Path) -> Vec<Version> {
        let Ok(entries) = fs::read_dir(self.existing_folder(doc)) else { return Vec::new() };
        let mut versions: Vec<Version> = entries
            .flatten()
            .filter_map(|e| {
                let file = e.path();
                let stem = file.file_stem()?.to_str()?;
                if file.extension()? != "md" {
                    return None;
                }
                let (ms, kind) = Kind::ALL
                    .iter()
                    .rev() // "" (Saved) matches everything: try it last
                    .find_map(|k| stem.strip_suffix(k.suffix()).filter(|ms| ms.bytes().all(|b| b.is_ascii_digit())).map(|ms| (ms, *k)))?;
                let ms: u64 = ms.parse().ok()?;
                Some(Version { time: SystemTime::UNIX_EPOCH + Duration::from_millis(ms), kind, file })
            })
            .collect();
        versions.sort_by_key(|v| std::cmp::Reverse((v.time, std::cmp::Reverse(v.kind))));
        versions
    }

    pub fn read(&self, version: &Version) -> io::Result<String> {
        fs::read_to_string(&version.file)
    }

    fn write_version(&self, doc: &Path, text: &str, time: SystemTime, kind: Kind) -> io::Result<()> {
        let folder = self.existing_folder(doc);
        fs::create_dir_all(&folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        }
        let label = folder.join("path.txt");
        if !label.exists() {
            let tmp_label = folder.join(format!("path-{}.tmp", std::process::id()));
            fs::write(&tmp_label, doc.to_string_lossy().as_bytes())?;
            let _ = fs::rename(&tmp_label, &label);
            let _ = fs::remove_file(&tmp_label);
        }
        // Never two versions with the same name: step forward a millisecond if needed.
        let mut ms = millis(time);
        let name = |ms: u128| folder.join(format!("{ms:013}{}.md", kind.suffix()));
        while name(ms).exists() {
            ms += 1;
        }
        let dest = name(ms);
        let tmp = folder.join(format!("{ms:013}{}-{}.tmp", kind.suffix(), std::process::id()));
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &dest)
    }

    /// `doc` was saved with `saved`. `before` is what the file held before (if it existed).
    pub fn record_save(&self, doc: &Path, before: Option<&str>, saved: &str, now: SystemTime) -> io::Result<()> {
        if self.versions(doc).is_empty()
            && let Some(before) = before.filter(|b| *b != saved && !b.is_empty())
        {
            self.write_version(doc, before, now - Duration::from_millis(1), Kind::Original)?;
        }
        let mut replace = None;
        if let Some(newest) = self.versions(doc).first() {
            if self.read(newest).is_ok_and(|t| t == saved) {
                return Ok(());
            }
            let recent = now.duration_since(newest.time).is_ok_and(|age| age < MERGE_WINDOW);
            if recent && newest.kind == Kind::Saved {
                // Same editing session: remove the old file only after the replacement succeeds.
                replace = Some(newest.file.clone());
            }
        }
        self.write_version(doc, saved, now, Kind::Saved)?;
        if let Some(old) = replace {
            let _ = fs::remove_file(old);
        }
        self.prune(doc)
    }

    /// Keep `text` as a version of its own (never merged with later saves), unless the newest
    /// version already has exactly this text.
    fn record_separately(&self, doc: &Path, text: &str, now: SystemTime, kind: Kind) -> io::Result<()> {
        if let Some(newest) = self.versions(doc).first()
            && self.read(newest).is_ok_and(|t| t == text)
        {
            // Already the newest version: make sure a later save can't merge it away.
            if newest.kind == Kind::Saved {
                let stem = newest.file.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
                fs::rename(&newest.file, newest.file.with_file_name(format!("{stem}{}.md", kind.suffix())))?;
            }
            return Ok(());
        }
        self.write_version(doc, text, now, kind)?;
        self.prune(doc)
    }

    /// Another program changed `doc` to `text`.
    pub fn record_outside_change(&self, doc: &Path, text: &str, now: SystemTime) -> io::Result<()> {
        self.record_separately(doc, text, now, Kind::Outside)
    }

    /// Keep the current text before replacing it with an older version, so restoring can be
    /// undone from the history too.
    pub fn record_before_restore(&self, doc: &Path, current: &str, now: SystemTime) -> io::Result<()> {
        self.record_separately(doc, current, now, Kind::BeforeRestore)
    }

    fn prune(&self, doc: &Path) -> io::Result<()> {
        for old in self.versions(doc).into_iter().skip(MAX_VERSIONS) {
            fs::remove_file(old.file)?;
        }
        Ok(())
    }
}

fn canonical_preserving_missing(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut suffix = Vec::new();
    let mut cur = abs.as_path();
    while !cur.exists() {
        let Some(name) = cur.file_name() else { break };
        suffix.push(name.to_os_string());
        let Some(parent) = cur.parent() else { break };
        cur = parent;
    }
    let mut out = fs::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
    for part in suffix.into_iter().rev() {
        out.push(part);
    }
    out
}

fn strip_windows_verbatim(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(windows) {
        if raw.get(..8).is_some_and(|p| p.eq_ignore_ascii_case(r"\\?\UNC\")) {
            return format!(r"\\{}", &raw[8..]);
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return rest.to_owned();
        }
    }
    raw.into_owned()
}

/// "Today 14:05", "Yesterday 09:12", "Mon 17 Nov 08:30" or "17 Nov 2025 08:30", in local time.
pub fn describe_time(time: SystemTime, now: SystemTime) -> String {
    let zone = jiff::tz::TimeZone::system();
    let to_local = |t: SystemTime| jiff::Timestamp::try_from(t).ok().map(|ts| ts.to_zoned(zone.clone()));
    let (Some(when), Some(today)) = (to_local(time), to_local(now)) else { return "?".to_owned() };
    let days = (today.date() - when.date()).get_days();
    let clock = when.strftime("%H:%M");
    match days {
        0 => format!("Today {clock}"),
        1 => format!("Yesterday {clock}"),
        2..=6 => format!("{} {clock}", when.strftime("%a %-d %b")),
        _ if when.year() == today.year() => format!("{} {clock}", when.strftime("%-d %b")),
        _ => format!("{} {clock}", when.strftime("%-d %b %Y")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Setup {
        dir: PathBuf,
        history: History,
        doc: PathBuf,
    }

    impl Setup {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("dotmdpad-history-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let doc = dir.join("notes.md");
            fs::write(&doc, "x").unwrap();
            Self { history: History::new(dir.join("history")), doc, dir }
        }
        fn texts(&self) -> Vec<String> {
            self.history.versions(&self.doc).iter().map(|v| self.history.read(v).unwrap()).collect()
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn at(minutes: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + minutes * 60)
    }

    #[test]
    fn the_original_is_kept_and_saves_in_one_session_merge() {
        let s = Setup::new("merge");
        s.history.record_save(&s.doc, Some("original text"), "edit 1", at(0)).unwrap();
        s.history.record_save(&s.doc, Some("edit 1"), "edit 2", at(3)).unwrap();
        s.history.record_save(&s.doc, Some("edit 2"), "edit 3", at(6)).unwrap();
        assert_eq!(s.texts(), ["edit 3", "original text"], "one version per editing session, plus the original");
        assert_eq!(s.history.versions(&s.doc)[1].kind, Kind::Original);
        // After a pause, a new version starts.
        s.history.record_save(&s.doc, Some("edit 3"), "edit 4", at(30)).unwrap();
        assert_eq!(s.texts(), ["edit 4", "edit 3", "original text"]);
    }

    #[test]
    fn unchanged_saves_add_nothing() {
        let s = Setup::new("same");
        s.history.record_save(&s.doc, None, "text", at(0)).unwrap();
        s.history.record_save(&s.doc, Some("text"), "text", at(60)).unwrap();
        assert_eq!(s.texts(), ["text"]);
    }

    #[test]
    fn new_files_have_no_original() {
        let s = Setup::new("new");
        s.history.record_save(&s.doc, None, "first", at(0)).unwrap();
        assert_eq!(s.texts(), ["first"]);
        assert_eq!(s.history.versions(&s.doc)[0].kind, Kind::Saved);
    }

    #[test]
    fn outside_changes_and_restores_are_never_merged() {
        let s = Setup::new("outside");
        s.history.record_save(&s.doc, None, "mine", at(0)).unwrap();
        s.history.record_outside_change(&s.doc, "theirs", at(1)).unwrap();
        s.history.record_save(&s.doc, Some("theirs"), "mine again", at(2)).unwrap();
        assert_eq!(s.texts(), ["mine again", "theirs", "mine"], "the other program's version is kept");
        s.history.record_before_restore(&s.doc, "before restore", at(3)).unwrap();
        s.history.record_save(&s.doc, Some("restored"), "restored", at(4)).unwrap();
        assert_eq!(s.texts(), ["restored", "before restore", "mine again", "theirs", "mine"]);
        let kinds: Vec<Kind> = s.history.versions(&s.doc).iter().map(|v| v.kind).collect();
        assert_eq!(kinds, [Kind::Saved, Kind::BeforeRestore, Kind::Saved, Kind::Outside, Kind::Saved]);
    }

    #[test]
    fn restoring_right_after_a_save_keeps_the_text_before_the_restore() {
        let s = Setup::new("restore-after-save");
        s.history.record_save(&s.doc, Some("old"), "latest", at(0)).unwrap();
        // The current text is already the newest version…
        s.history.record_before_restore(&s.doc, "latest", at(1)).unwrap();
        // …and saving the restored text within the merge window must not replace it.
        s.history.record_save(&s.doc, Some("latest"), "old", at(2)).unwrap();
        assert_eq!(s.texts(), ["old", "latest", "old"]);
        let kinds: Vec<Kind> = s.history.versions(&s.doc).iter().map(|v| v.kind).collect();
        assert_eq!(kinds, [Kind::Saved, Kind::BeforeRestore, Kind::Original]);
    }

    #[test]
    fn old_versions_are_pruned() {
        let s = Setup::new("prune");
        for i in 0..(MAX_VERSIONS as u64 + 5) {
            s.history.record_save(&s.doc, None, &format!("v{i}"), at(i * 20)).unwrap();
        }
        let texts = s.texts();
        assert_eq!(texts.len(), MAX_VERSIONS);
        assert_eq!(texts[0], format!("v{}", MAX_VERSIONS + 4));
    }

    #[test]
    fn each_file_has_its_own_history() {
        let s = Setup::new("separate");
        let other = s.dir.join("other.md");
        fs::write(&other, "y").unwrap();
        s.history.record_save(&s.doc, None, "a", at(0)).unwrap();
        s.history.record_save(&other, None, "b", at(0)).unwrap();
        assert_eq!(s.texts(), ["a"]);
        assert_eq!(s.history.versions(&other).len(), 1);
    }

    #[test]
    fn times_are_described_relative_to_today() {
        let now = SystemTime::now();
        assert!(describe_time(now, now).starts_with("Today "));
        assert!(describe_time(now - Duration::from_secs(86_400), now).starts_with("Yesterday "));
        let long_ago = describe_time(now - Duration::from_secs(400 * 86_400), now);
        assert!(long_ago.chars().filter(char::is_ascii_digit).count() >= 8, "includes the year: {long_ago}");
    }

    #[test]
    fn deleted_file_keeps_its_history_and_canonical_parent() {
        let s = Setup::new("deleted-history");
        s.history.record_save(&s.doc, Some("v0"), "v1", at(0)).unwrap();
        assert_eq!(s.texts(), ["v1", "v0"]);
        fs::remove_file(&s.doc).unwrap();
        assert_eq!(s.texts(), ["v1", "v0"]);
    }
}
