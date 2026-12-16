//! Desktop file handling: adding images, crash recovery, auto-save, and noticing when another
//! program changes an open file. Auto-save, watching and recovery cover every tab, not just
//! the visible one.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use egui::{Align, Id, Layout, RichText};

use super::tabs::{Tab, editor_id};
use super::{DotMdPadApp, ToastAction, dialog_frame};
use crate::document::{Document, decode_text};
use crate::history::History;
use crate::recovery::{FileIdentity, Recovery, Snapshot, file_identity};
use crate::settings::ViewMode;
use crate::{editing, images};

/// Seconds after the last change before a recovery copy is written.
const SNAPSHOT_DELAY: f64 = 2.0;
/// Seconds after the last change before auto-save writes the file.
pub(super) const AUTOSAVE_DELAY: f64 = 1.5;
/// How often to look at the files on disk, in seconds.
const WATCH_INTERVAL: f64 = 1.0;
static TEMP_SAVE_ID: AtomicU64 = AtomicU64::new(0);

/// An image to add to the document.
pub enum NewImage {
    Pasted(Arc<egui::ColorImage>),
    Files(Vec<PathBuf>),
}

/// A file's modification time and size, to notice changes made by other programs.
type Stamp = (SystemTime, u64);

fn stamp_of(path: &Path) -> std::io::Result<Stamp> {
    stamp_from_metadata(&std::fs::metadata(path)?)
}

fn stamp_from_metadata(meta: &std::fs::Metadata) -> std::io::Result<Stamp> {
    Ok((meta.modified()?, meta.len()))
}

fn identity_of(path: &Path) -> Option<FileIdentity> {
    file_identity(&File::open(path).ok()?).ok()
}

pub(super) fn read_document_file(path: &Path) -> std::io::Result<(Vec<u8>, Option<FileIdentity>)> {
    let file = File::open(path)?;
    read_open_document(file)
}

fn read_open_document(mut file: File) -> std::io::Result<(Vec<u8>, Option<FileIdentity>)> {
    let identity = file_identity(&file).ok();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok((bytes, identity))
}

// Preserve each terminator separately; a single CRLF flag misses edits to mixed-ending files.
fn newline_signature(bytes: &[u8]) -> Vec<u8> {
    let text = decode_text(bytes);
    let mut chars = text.chars().peekable();
    let mut signature = Vec::new();
    while let Some(character) = chars.next() {
        match character {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                signature.push(2);
            }
            '\r' => signature.push(1),
            '\n' => signature.push(0),
            _ => {}
        }
    }
    signature
}

fn lock_for_update(file: &File) -> std::io::Result<()> {
    // This coordinates cooperating writers; callers revalidate after preparing the replacement.
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "file is locked by another application",
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn lock_save_path(history: Option<&History>, path: &Path) -> std::io::Result<File> {
    let default_history;
    let history = if let Some(history) = history {
        history
    } else {
        let dir = eframe::storage_dir("dotmdpad")
            .ok_or_else(|| std::io::Error::other("no directory available for save locks"))?;
        default_history = History::new(dir.join("history"));
        &default_history
    };
    let lock_path = history.save_lock_path(path);
    std::fs::create_dir_all(lock_path.parent().expect("save lock has a parent directory"))?;
    // Keep the lock file: removing it could let two writers lock different files for the same path.
    let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(lock_path)?;
    lock_for_update(&lock)?;
    Ok(lock)
}

struct PendingWrite {
    path: PathBuf,
    identity: Option<FileIdentity>,
}

struct CheckedWrite<'a> {
    expected: &'a [u8],
    identity: Option<FileIdentity>,
    contents: &'a str,
    before: &'a str,
}

impl Drop for PendingWrite {
    fn drop(&mut self) {
        let removed = std::fs::remove_file(&self.path);
        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        if removed.is_err()
            && let Ok(meta) = std::fs::metadata(&self.path)
        {
            let mut perms = meta.permissions();
            if perms.readonly() {
                perms.set_readonly(false);
                let _ = std::fs::set_permissions(&self.path, perms);
                let _ = std::fs::remove_file(&self.path);
            }
        }
        #[cfg(not(windows))]
        let _ = removed;
    }
}

fn write_temporary(path: &Path, contents: &str, permissions: Option<std::fs::Permissions>) -> std::io::Result<PendingWrite> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for _ in 0..100 {
        let id = TEMP_SAVE_ID.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".dotmdpad-save-{}-{id}.tmp", std::process::id()));
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = (|| {
            file.write_all(contents.as_bytes())?;
            if let Some(permissions) = permissions {
                file.set_permissions(permissions)?;
            }
            file.sync_all()?;
            Ok(())
        })();
        if let Err(e) = result {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        let identity = file_identity(&file).ok();
        drop(file);
        return Ok(PendingWrite { path: tmp, identity });
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "could not create a unique temporary save file"))
}

#[cfg(windows)]
fn win32_io_error(error: windows::core::Error) -> std::io::Error {
    let code = error.code().0 as u32;
    if (code & 0xFFFF_0000) == 0x8007_0000 {
        std::io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        std::io::Error::other(error)
    }
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_WRITE_THROUGH, MoveFileExW, REPLACE_FILE_FLAGS, ReplaceFileW,
    };
    use windows::core::PCWSTR;

    let target_exists = target.exists();
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let mut path: Vec<_> = std::path::absolute(path)?.as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        path.push(0);
        Ok(path)
    };
    let (source, target) = (wide(source)?, wide(target)?);
    if target_exists {
        // SAFETY: Both pointers refer to live, NUL-terminated UTF-16 path buffers.
        unsafe {
            ReplaceFileW(PCWSTR(target.as_ptr()), PCWSTR(source.as_ptr()), PCWSTR::null(), REPLACE_FILE_FLAGS(0), None, None)
        }
        .map_err(win32_io_error)
    } else {
        // Without REPLACE_EXISTING, a path created after the existence check is not overwritten.
        // SAFETY: Both pointers refer to live, NUL-terminated UTF-16 path buffers.
        unsafe { MoveFileExW(PCWSTR(source.as_ptr()), PCWSTR(target.as_ptr()), MOVEFILE_WRITE_THROUGH) }
            .map_err(win32_io_error)
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::rename(source, target)
}

#[cfg(target_os = "linux")]
fn atomic_replacement_preserves_metadata(original: &Path, temporary: &Path, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let no_xattrs = |path: &Path| matches!(rustix::fs::listxattr_query(path), Ok(0));
    let Ok(temp_metadata) = std::fs::metadata(temporary) else { return false };
    no_xattrs(original)
        && no_xattrs(temporary)
        && metadata.nlink() == 1
        && temp_metadata.nlink() == 1
        && metadata.uid() == temp_metadata.uid()
        && metadata.gid() == temp_metadata.gid()
        && metadata.mode() & 0o7777 == temp_metadata.mode() & 0o7777
}

#[cfg(target_os = "macos")]
fn atomic_replacement_preserves_metadata(original: &Path, temporary: &Path, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let Ok(temp_metadata) = std::fs::metadata(temporary) else { return false };
    if metadata.nlink() != 1
        || temp_metadata.nlink() != 1
        || metadata.uid() != temp_metadata.uid()
        || metadata.gid() != temp_metadata.gid()
        || metadata.mode() & 0o7777 != temp_metadata.mode() & 0o7777
    {
        return false;
    }
    // macOS keeps ACLs and extended attributes outside the standard permission bits.
    copy_macos_acl_and_xattrs(original, temporary).is_ok()
}

#[cfg(target_os = "macos")]
fn copy_macos_acl_and_xattrs(original: &Path, temporary: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;

    const COPYFILE_ACL: u32 = 1 << 0;
    const COPYFILE_XATTR: u32 = 1 << 2;

    #[link(name = "System")]
    unsafe extern "C" {
        fn copyfile(from: *const std::ffi::c_char, to: *const std::ffi::c_char, state: *mut std::ffi::c_void, flags: u32) -> i32;
    }

    let source = CString::new(original.as_os_str().as_bytes()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let target = CString::new(temporary.as_os_str().as_bytes()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    // SAFETY: Both pointers are valid C strings and `state` is null as required by copyfile.
    let result = unsafe { copyfile(source.as_ptr(), target.as_ptr(), std::ptr::null_mut(), COPYFILE_ACL | COPYFILE_XATTR) };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn atomic_replacement_preserves_metadata(
    _original: &Path,
    _temporary: &Path,
    _metadata: &std::fs::Metadata,
) -> bool {
    false
}

#[cfg(windows)]
fn atomic_replacement_preserves_metadata(original: &Path, _temporary: &Path, _metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx};

    let Ok(file) = File::open(original) else { return false };
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: `file` owns the live handle and `info` is a writable output buffer of the requested type.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    }
    .is_ok()
        && info.NumberOfLinks == 1
}

#[cfg(all(not(unix), not(windows)))]
fn atomic_replacement_preserves_metadata(_original: &Path, _temporary: &Path, _metadata: &std::fs::Metadata) -> bool {
    false
}

fn can_fallback_in_place(error: &std::io::Error) -> bool {
    if matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem | std::io::ErrorKind::Unsupported
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_UNABLE_TO_MOVE_REPLACEMENT,
            ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, ERROR_UNABLE_TO_REMOVE_REPLACED,
        };
        if let Some(code) = error.raw_os_error()
            && [
                ERROR_INVALID_FUNCTION.0,
                ERROR_NOT_SUPPORTED.0,
                ERROR_UNABLE_TO_REMOVE_REPLACED.0,
                ERROR_UNABLE_TO_MOVE_REPLACEMENT.0,
                ERROR_UNABLE_TO_MOVE_REPLACEMENT_2.0,
            ]
            .contains(&(code as u32))
        {
            return true;
        }
    }
    false
}

fn write_existing_in_place_if_unchanged(
    history: Option<&History>,
    path: &Path,
    expected: &[u8],
    expected_identity: Option<FileIdentity>,
    contents: &str,
) -> std::io::Result<bool> {
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    lock_for_update(&file)?;
    let identity = file_identity(&file).ok();
    file.rewind()?;
    let mut current = Vec::new();
    file.read_to_end(&mut current)?;
    if current != expected || identity != expected_identity {
        return Ok(false);
    }
    with_save_backup(history, path, &current, || {
        // The backup can take time; recheck after it for writers that don't honor the lock.
        let mut latest = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut latest)?;
        if latest != expected || identity_of(path) != expected_identity {
            return Ok(false);
        }
        write_open_file(&mut file, contents)?;
        file.sync_all()?;
        drop(file);
        let (written, identity) = match read_document_file(path) {
            Ok(current) => current,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        Ok(written == contents.as_bytes() && identity == expected_identity)
    })
}

fn write_existing_in_place_locked(history: Option<&History>, path: &Path, contents: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    lock_for_update(&file)?;
    let mut original = Vec::new();
    file.read_to_end(&mut original)?;
    with_save_backup(history, path, &original, || {
        write_open_file(&mut file, contents)?;
        file.sync_all()?;
        Ok(true)
    }).map(|_| ())
}

fn with_save_backup(
    history: Option<&History>,
    path: &Path,
    original: &[u8],
    write: impl FnOnce() -> std::io::Result<bool>,
) -> std::io::Result<bool> {
    let dir = history.map(History::save_backup_dir)
        .or_else(|| eframe::storage_dir("dotmdpad").map(|dir| dir.join("save-backups")))
        .ok_or_else(|| std::io::Error::other("no backup directory available for an in-place save"))?;
    std::fs::create_dir_all(&dir)?;
    let stem: String = path.file_stem().and_then(|name| name.to_str()).unwrap_or("document")
        .chars().take(40).map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let mut backup = tempfile::Builder::new().prefix(&format!("{stem}-")).suffix(".bak").tempfile_in(&dir)?;
    backup.write_all(original)?;
    backup.as_file().sync_all()?;
    #[cfg(unix)]
    for parent in dir.ancestors().take(if history.is_some() { 3 } else { 2 }) {
        if !parent.as_os_str().is_empty() {
            File::open(parent)?.sync_all()?;
        }
    }
    // Keep the original bytes if the process dies or the update cannot be verified.
    let (backup, backup_path) = backup.keep().map_err(|e| e.error)?;
    drop(backup);
    match write() {
        Ok(true) => {
            if let Err(e) = std::fs::remove_file(&backup_path) {
                log::warn!("Could not remove save backup {}: {e}", backup_path.display());
            }
            Ok(true)
        }
        Ok(false) => {
            log::warn!("In-place save could not be verified; original file backed up at {}", backup_path.display());
            Ok(false)
        }
        Err(e) => Err(std::io::Error::new(e.kind(), format!("{e}; original file backed up at {}", backup_path.display()))),
    }
}

fn atomic_write_file(history: Option<&History>, path: &Path, contents: &str) -> std::io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let existing = std::fs::metadata(&target).ok();
    if existing.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return write_existing_in_place_locked(history, &target, contents);
    }
    let permissions = existing.as_ref().map(std::fs::Metadata::permissions);
    let pending = match write_temporary(&target, contents, permissions) {
        Ok(pending) => pending,
        Err(e) if existing.is_some() && can_fallback_in_place(&e) => {
            return write_existing_in_place_locked(history, &target, contents);
        }
        Err(e) => return Err(e),
    };
    if let Some(meta) = existing.as_ref()
        && !atomic_replacement_preserves_metadata(&target, &pending.path, meta)
    {
        drop(pending);
        return write_existing_in_place_locked(history, &target, contents);
    }
    if let Err(e) = replace_file(&pending.path, &target) {
        drop(pending);
        if existing.is_some() && can_fallback_in_place(&e) {
            return write_existing_in_place_locked(history, &target, contents);
        }
        return Err(e);
    }
    Ok(())
}

fn repaint_in(ctx: &egui::Context, seconds: f64) {
    ctx.request_repaint_after(Duration::from_secs_f64(seconds.max(0.05)));
}

/// Write `doc` to `path`, keeping a version in the history.
pub fn write_file(history: Option<&History>, path: &Path, doc: &Document) -> Result<(), String> {
    let _path_lock = lock_save_path(history, path).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    // What the file held before, in case it is the first version the history sees.
    let before = history.and_then(|_| std::fs::read(path).ok()).map(|b| Document::from_bytes(String::new(), None, &b).text);
    atomic_write_file(history, path, &doc.contents_for_saving())
        .map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    record_save(history, path, doc, before.as_deref());
    Ok(())
}

pub(super) fn write_file_if_unchanged(
    history: Option<&History>,
    path: &Path,
    doc: &Document,
    expected: &[u8],
    expected_identity: Option<FileIdentity>,
) -> Result<bool, String> {
    let _path_lock = lock_save_path(history, path).map_err(|e| format!("Could not update {}: {e}", path.display()))?;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("Could not update {}: {e}", path.display()))?;
    lock_for_update(&file).map_err(|e| format!("Could not update {}: {e}", path.display()))?;
    let identity = file_identity(&file).ok();
    let mut current = Vec::new();
    file.read_to_end(&mut current)
        .map_err(|e| format!("Could not update {}: {e}", path.display()))?;
    if current != expected || identity != expected_identity {
        return Ok(false);
    }

    let before = Document::from_bytes(String::new(), None, &current).text;
    let metadata = file.metadata().map_err(|e| format!("Could not update {}: {e}", path.display()))?;
    let contents = doc.contents_for_saving();
    let replace_path = std::fs::canonicalize(path).map_err(|e| format!("Could not update {}: {e}", path.display()))?;
    let pending = match write_temporary(&replace_path, &contents, Some(metadata.permissions())) {
        Ok(pending) => pending,
        Err(e) if can_fallback_in_place(&e) => {
            drop(file);
            let written = match write_existing_in_place_if_unchanged(history, path, expected, expected_identity, &contents) {
                Ok(written) => written,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(format!("Could not update {}: {e}", path.display())),
            };
            if written {
                record_save(history, path, doc, Some(&before));
            }
            return Ok(written);
        }
        Err(e) => return Err(format!("Could not update {}: {e}", path.display())),
    };
    drop(file);
    let latest_metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Could not update {}: {e}", path.display())),
    };
    if !atomic_replacement_preserves_metadata(&replace_path, &pending.path, &latest_metadata) {
        drop(pending);
        let written = match write_existing_in_place_if_unchanged(history, path, expected, expected_identity, &contents) {
            Ok(written) => written,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("Could not update {}: {e}", path.display())),
        };
        if written {
            record_save(history, path, doc, Some(&before));
        }
        return Ok(written);
    }
    let (latest, latest_identity) = match read_document_file(path) {
        Ok(latest) => latest,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Could not update {}: {e}", path.display())),
    };
    if latest != expected || latest_identity != expected_identity {
        return Ok(false);
    }
    if let Err(e) = replace_file(&pending.path, &replace_path) {
        drop(pending);
        if e.kind() == std::io::ErrorKind::NotFound {
            return Ok(false);
        }
        if can_fallback_in_place(&e) {
            let written = match write_existing_in_place_if_unchanged(history, path, expected, expected_identity, &contents) {
                Ok(written) => written,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(format!("Could not update {}: {e}", path.display())),
            };
            if written {
                record_save(history, path, doc, Some(&before));
            }
            return Ok(written);
        }
        return Err(format!("Could not update {}: {e}", path.display()));
    }
    let (written, identity) = read_document_file(path)
        .map_err(|e| format!("Could not verify {} after updating: {e}", path.display()))?;
    if written != contents.as_bytes() || identity != pending.identity {
        return Ok(false);
    }
    drop(pending);
    record_save(history, path, doc, Some(&before));
    Ok(true)
}

fn write_open_file(file: &mut File, contents: &str) -> std::io::Result<()> {
    file.rewind()?;
    file.write_all(contents.as_bytes())?;
    file.set_len(contents.len() as u64)
}

fn record_save(history: Option<&History>, path: &Path, doc: &Document, before: Option<&str>) {
    if let Some(history) = history
        && let Err(e) = history.record_save(path, before, &doc.text, SystemTime::now())
    {
        log::warn!("Could not keep a version of {}: {e}", path.display());
    }
}

/// Disk state of one document.
#[derive(Default)]
pub struct DocDisk {
    /// Document revision of the last recovery copy (or of the last clean state).
    snapshot_revision: u64,
    snapshot_path_changed: bool,
    snapshot_retry_at: Option<f64>,
    /// When the document last changed: (revision, time in seconds).
    changed: (u64, f64),
    /// The file on disk as last seen.
    stamp: Option<Stamp>,
    identity: Option<FileIdentity>,
    newline_signature: Option<Vec<u8>>,
    conflict_identity: Option<FileIdentity>,
    conflict_newline_signature: Option<Vec<u8>>,
    /// The file changed on disk while there were unsaved changes here.
    pub conflict: Option<Document>,
    pub(super) conflict_deferred: bool,
    /// Auto-save failed for this revision: don't retry until the next change.
    autosave_failed: Option<u64>,
    /// The file was deleted or moved by another program: auto-save must not bring it back,
    /// only an explicit save does.
    missing: bool,
    /// Restored from crash recovery at this revision: hold off on auto-save until the user
    /// saves, discards, or edits this tab again.
    recovered_revision: Option<u64>,
}

impl DocDisk {
    fn remember_current_conflict(&mut self, path: &Path, name: &str) -> std::io::Result<()> {
        let (bytes, identity) = match read_document_file(path) {
            Ok(current) => current,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing = true;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        self.stamp = stamp_of(path).ok();
        self.conflict_identity = identity;
        self.conflict_newline_signature = Some(newline_signature(&bytes));
        self.conflict = Some(Document::from_bytes(name.to_owned(), Some(path.to_path_buf()), &bytes));
        self.conflict_deferred = false;
        Ok(())
    }

    fn fallback_save_in_place(
        &mut self,
        path: &Path,
        doc: &Document,
        history: Option<&History>,
        checked: CheckedWrite<'_>,
    ) -> std::io::Result<bool> {
        let written = match write_existing_in_place_if_unchanged(history, path, checked.expected, checked.identity, checked.contents) {
            Ok(written) => written,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing = true;
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if !written {
            self.remember_current_conflict(path, &doc.name)?;
            return Ok(false);
        }
        if !self.verify_written_path(path, &doc.name, checked.identity, checked.contents.as_bytes())? {
            return Ok(false);
        }
        record_save(history, path, doc, Some(checked.before));
        Ok(true)
    }

    fn verify_written_path(
        &mut self,
        path: &Path,
        name: &str,
        written_identity: Option<FileIdentity>,
        contents: &[u8],
    ) -> std::io::Result<bool> {
        let (current, identity) = match read_document_file(path) {
            Ok(current) => current,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing = true;
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if identity != written_identity || current != contents {
            self.stamp = stamp_of(path).ok();
            self.conflict_identity = identity;
            self.conflict_newline_signature = Some(newline_signature(&current));
            self.conflict = Some(Document::from_bytes(name.to_owned(), Some(path.to_path_buf()), &current));
            self.conflict_deferred = false;
            return Ok(false);
        }
        self.newline_signature = Some(newline_signature(&current));
        self.remember_stamp(stamp_of(path).ok());
        self.identity = identity;
        Ok(true)
    }

    pub(super) fn save_checked(
        &mut self,
        path: &Path,
        doc: &Document,
        history: Option<&History>,
        create_missing: bool,
    ) -> std::io::Result<bool> {
        if self.conflict.is_some() {
            self.conflict_deferred = false;
            return Ok(false);
        }
        let _path_lock = lock_save_path(history, path)?;
        let mut file = match std::fs::OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !create_missing {
                    self.missing = true;
                    return Ok(false);
                }
                let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
                lock_for_update(&file)?;
                let contents = doc.contents_for_saving();
                write_open_file(&mut file, &contents)?;
                let identity = file_identity(&file).ok();
                drop(file);
                if !self.verify_written_path(path, &doc.name, identity, contents.as_bytes())? {
                    return Ok(false);
                }
                record_save(history, path, doc, None);
                return Ok(true);
            }
            Err(e) => return Err(e),
        };
        lock_for_update(&file)?;
        let metadata = file.metadata()?;
        let stamp = stamp_from_metadata(&metadata)?;
        let identity = file_identity(&file).ok();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let current = Document::from_bytes(doc.name.clone(), Some(path.to_path_buf()), &bytes);
        let current_newline_signature = newline_signature(&bytes);
        let newline_style_changed = self.newline_signature.as_ref().map_or_else(
            || current.crlf != doc.crlf || self.stamp.is_some_and(|(_, size)| size != stamp.1),
            |previous| previous != &current_newline_signature,
        );
        if self.missing
            || identity != self.identity
            || current.text != doc.saved_text()
            || newline_style_changed
        {
            self.stamp = Some(stamp);
            self.conflict_identity = identity;
            self.conflict_newline_signature = Some(current_newline_signature);
            self.conflict = Some(current);
            self.conflict_deferred = false;
            return Ok(false);
        }

        let before = current.text;
        let contents = doc.contents_for_saving();
        let replace_path = std::fs::canonicalize(path)?;
        let pending = match write_temporary(&replace_path, &contents, Some(metadata.permissions())) {
            Ok(pending) => pending,
            Err(e) if can_fallback_in_place(&e) => {
                drop(file);
                return self.fallback_save_in_place(
                    path,
                    doc,
                    history,
                    CheckedWrite { expected: &bytes, identity, contents: &contents, before: &before },
                );
            }
            Err(e) => return Err(e),
        };
        drop(file);

        let latest_metadata = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing = true;
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if !atomic_replacement_preserves_metadata(&replace_path, &pending.path, &latest_metadata) {
            drop(pending);
            return self.fallback_save_in_place(
                path,
                doc,
                history,
                CheckedWrite { expected: &bytes, identity, contents: &contents, before: &before },
            );
        }

        let (latest, latest_identity) = match read_document_file(path) {
            Ok(latest) => latest,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing = true;
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if latest != bytes || latest_identity != identity {
            self.stamp = stamp_of(path).ok();
            self.conflict_identity = latest_identity;
            self.conflict_newline_signature = Some(newline_signature(&latest));
            self.conflict = Some(Document::from_bytes(doc.name.clone(), Some(path.to_path_buf()), &latest));
            self.conflict_deferred = false;
            return Ok(false);
        }

        if let Err(e) = replace_file(&pending.path, &replace_path) {
            drop(pending);
            if e.kind() == std::io::ErrorKind::NotFound {
                self.missing = true;
                return Ok(false);
            }
            if can_fallback_in_place(&e) {
                return self.fallback_save_in_place(
                    path,
                    doc,
                    history,
                    CheckedWrite { expected: &bytes, identity, contents: &contents, before: &before },
                );
            }
            return Err(e);
        }
        if !self.verify_written_path(path, &doc.name, pending.identity, contents.as_bytes())? {
            return Ok(false);
        }
        record_save(history, path, doc, Some(&before));
        Ok(true)
    }

    pub(super) fn path_moved(&mut self, doc: &mut Document, path: PathBuf) {
        doc.name = super::file_name_of(&path);
        if let Some(conflict) = &mut self.conflict {
            conflict.name.clone_from(&doc.name);
            conflict.path = Some(path.clone());
        }
        doc.path = Some(path);
        self.snapshot_path_changed = true;
    }

    pub(super) fn retargeted_links(&mut self, doc: &mut Document, text: String) {
        let was_recovered = self.recovered_revision == Some(doc.revision);
        doc.text = text;
        doc.mark_changed();
        if was_recovered {
            self.recovered_revision = Some(doc.revision);
            self.snapshot_path_changed = true;
        }
    }

    /// The document was loaded from or saved to `path`: remember how the file looks now.
    pub fn remember(&mut self, path: Option<&Path>) {
        let current = path.and_then(|p| read_document_file(p).ok());
        self.remember_stamp(path.and_then(|p| stamp_of(p).ok()));
        self.identity = current
            .as_ref()
            .and_then(|(_, identity)| *identity)
            .or_else(|| path.and_then(identity_of));
        self.newline_signature = current.map(|(bytes, _)| newline_signature(&bytes));
    }

    fn remember_stamp(&mut self, stamp: Option<Stamp>) {
        self.stamp = stamp;
        self.conflict = None;
        self.conflict_deferred = false;
        self.conflict_identity = None;
        self.conflict_newline_signature = None;
        self.autosave_failed = None;
        self.missing = false;
        self.recovered_revision = None;
    }
}

#[derive(Default)]
pub struct DiskState {
    recovery: Option<Recovery>,
    pub history: Option<History>,
    /// The active tab's disk state (the others are in their tabs).
    pub doc: DocDisk,
    next_check: f64,
    was_focused: bool,
    /// Tabs restored from a session that ended without saving (for "Discard").
    recovered: Vec<u64>,
}

impl DiskState {
    /// Start crash recovery and version history in the data folder `dir`.
    pub fn start(dir: Option<PathBuf>) -> Self {
        let history = dir.as_ref().map(|d| History::new(d.join("history")));
        let recovery = match dir.map(|d| Recovery::start(d.join("recovery"))) {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                log::warn!("Crash recovery is off: {e}");
                None
            }
            None => None,
        };
        Self { recovery, history, ..Self::default() }
    }

    /// The active document was loaded from or saved to `path`.
    pub fn remember(&mut self, path: Option<&Path>) {
        self.doc.remember(path);
    }

    pub(super) fn set_identity(&mut self, identity: Option<FileIdentity>) {
        self.doc.identity = identity;
    }

    /// A tab was closed: drop its recovery copy.
    pub fn forget(&mut self, uid: u64) {
        if let Some(r) = &mut self.recovery {
            r.clear(uid);
        }
        self.recovered.retain(|&u| u != uid);
    }

    /// Normal exit: forget all recovery copies.
    pub fn finish(&mut self) {
        self.recovery = None;
    }

    /// Simulate a crash (tests): keep the copies on disk, release the lock.
    #[cfg(test)]
    pub fn crash(&mut self) {
        if let Some(r) = self.recovery.take() {
            r.crash();
        }
    }
}

/// What happened to one tab's file during a check.
enum Watched {
    Nothing,
    Reloaded,
    Conflict,
    Deleted,
}

/// Look at a tab's file on disk and react to changes made by other programs, keeping their
/// version in the history.
fn watch(tab: &mut Tab, history: Option<&History>) -> Watched {
    let Some(path) = tab.doc.path.clone() else { return Watched::Nothing };
    if tab.disk.conflict.is_some() {
        return Watched::Nothing;
    }
    match stamp_of(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if tab.disk.stamp.take().is_some() {
                tab.doc.set_saved_text(String::new());
                tab.disk.missing = true;
                // Trigger an immediate recovery snapshot even when a previously clean tab was deleted.
                tab.disk.snapshot_path_changed = true;
                return Watched::Deleted;
            }
            Watched::Nothing
        }
        Err(_) => Watched::Nothing,
        Ok(stamp) if Some(stamp) == tab.disk.stamp && identity_of(&path) == tab.disk.identity => Watched::Nothing,
        Ok(stamp) => {
            let same_size = tab.disk.stamp.is_some_and(|(_, size)| size == stamp.1);
            let Ok((bytes, identity)) = read_document_file(&path) else { return Watched::Nothing };
            tab.disk.stamp = Some(stamp);
            let mut fresh = Document::from_bytes(tab.doc.name.clone(), Some(path.clone()), &bytes);
            let current_newline_signature = newline_signature(&bytes);
            let newline_style_unchanged = tab.disk.newline_signature.as_ref().map_or_else(
                || fresh.crlf == tab.doc.crlf && same_size,
                |previous| previous == &current_newline_signature,
            );
            if fresh.text == tab.doc.saved_text()
                && identity == tab.disk.identity
                && newline_style_unchanged
            {
                return Watched::Nothing; // only touched
            }
            if let Some(history) = history
                && let Err(e) = history.record_outside_change(&path, &fresh.text, SystemTime::now())
            {
                log::warn!("Could not keep a version of {}: {e}", path.display());
            }
            if tab.doc.is_dirty() {
                tab.disk.conflict = Some(fresh);
                tab.disk.conflict_identity = identity;
                tab.disk.conflict_newline_signature = Some(current_newline_signature);
                return Watched::Conflict;
            }
            fresh.revision = tab.doc.revision + 1;
            tab.doc = fresh;
            tab.disk.newline_signature = Some(current_newline_signature);
            let len = tab.doc.text.chars().count();
            tab.selection = tab.selection.start.min(len)..tab.selection.end.min(len);
            tab.disk.remember_stamp(Some(stamp));
            tab.disk.identity = identity;
            Watched::Reloaded
        }
    }
}

/// Auto-save a tab once it has been left alone for a moment (or the window lost focus).
/// Returns how long to wait before trying again, or an error to show.
fn autosave(tab: &mut Tab, now: f64, lost_focus: bool, history: Option<&History>) -> Result<Option<f64>, String> {
    let Some(path) = tab.doc.path.clone() else { return Ok(None) };
    if !tab.doc.is_dirty()
        || tab.disk.missing
        || tab.disk.conflict.is_some()
        || tab.disk.autosave_failed == Some(tab.doc.revision)
        || tab.disk.recovered_revision == Some(tab.doc.revision)
    {
        return Ok(None);
    }
    let idle = now - tab.disk.changed.1;
    if idle < AUTOSAVE_DELAY && !lost_focus {
        return Ok(Some(AUTOSAVE_DELAY - idle));
    }
    // Never overwrite changes another program just made (or recreate a file we never saw on disk).
    match tab.disk.save_checked(&path, &tab.doc, history, false) {
        Ok(true) => {
            tab.doc.mark_saved();
            Ok(None)
        }
        Ok(false) => Ok(None),
        Err(e) => {
            tab.disk.autosave_failed = Some(tab.doc.revision);
            Err(format!("Auto-save failed. {e}"))
        }
    }
}

/// Keep a recovery copy of a tab's unsaved changes. Returns how long to wait, if waiting.
fn keep_recovery_copy(tab: &mut Tab, recovery: &mut Recovery, now: f64) -> Option<f64> {
    if !tab.doc.is_dirty() {
        recovery.clear(tab.uid);
        tab.disk.snapshot_revision = tab.doc.revision;
        tab.disk.snapshot_path_changed = false;
        tab.disk.snapshot_retry_at = None;
        return None;
    }
    let path_changed = tab.disk.snapshot_path_changed;
    if !path_changed && tab.disk.snapshot_revision == tab.doc.revision {
        return None;
    }
    let idle = now - tab.disk.changed.1;
    if !path_changed && idle < SNAPSHOT_DELAY {
        return Some(SNAPSHOT_DELAY - idle);
    }
    if let Some(retry_at) = tab.disk.snapshot_retry_at
        && now < retry_at
    {
        return Some(retry_at - now);
    }
    let snapshot = snapshot_of(&tab.doc, &tab.disk);
    if let Err(e) = recovery.write(tab.uid, &snapshot) {
        log::warn!("Could not write the recovery copy: {e}");
        tab.disk.snapshot_retry_at = Some(now + SNAPSHOT_DELAY);
        return Some(SNAPSHOT_DELAY);
    }
    tab.disk.snapshot_revision = tab.doc.revision;
    tab.disk.snapshot_path_changed = false;
    tab.disk.snapshot_retry_at = None;
    None
}

fn snapshot_of(doc: &Document, disk: &DocDisk) -> Snapshot {
    Snapshot { path: doc.path.clone(), identity: disk.identity, name: doc.name.clone(), crlf: doc.crlf, text: doc.text.clone() }
}

impl DotMdPadApp {
    pub(super) fn prepare_recovery_for_move(&mut self, moved: &HashMap<PathBuf, PathBuf>) -> std::io::Result<()> {
        if self.disk.recovery.is_none() {
            return Ok(());
        }
        self.park();
        let result = if let Some(recovery) = &mut self.disk.recovery {
            self.tabs.iter_mut().try_for_each(|tab| {
                if !tab.doc.path.as_deref().is_some_and(|p| moved.contains_key(p)) {
                    return Ok(());
                }
                if !tab.doc.is_dirty() {
                    return recovery.try_clear(tab.uid);
                }
                recovery.write_before_move(tab.uid, &snapshot_of(&tab.doc, &tab.disk))?;
                tab.disk.snapshot_path_changed = true;
                Ok(())
            })
        } else {
            Ok(())
        };
        self.unpark();
        result
    }

    pub(super) fn refresh_moved_recovery_copies(&mut self, ctx: &egui::Context) {
        if self.disk.recovery.is_none() {
            return;
        }
        let now = ctx.input(|i| i.time);
        self.park();
        if let Some(recovery) = &mut self.disk.recovery {
            for tab in self.tabs.iter_mut().filter(|tab| tab.disk.snapshot_path_changed) {
                if let Some(delay) = keep_recovery_copy(tab, recovery, now) {
                    repaint_in(ctx, delay);
                }
            }
        }
        self.unpark();
    }
    // -----------------------------------------------------------------------
    // Images
    // -----------------------------------------------------------------------

    /// Store pasted or dropped images next to the document and link them at the cursor,
    /// each on a line of its own.
    pub(super) fn add_images(&mut self, ctx: &egui::Context, image: NewImage) {
        let Some(dir) = self.doc_dir() else {
            self.pending_image = Some(image);
            self.notify_with_action(
                ctx,
                "Save the document first, so the image can be stored next to it.",
                "Save…",
                ToastAction::SaveForImage,
            );
            return;
        };
        let results = match image {
            NewImage::Pasted(img) => vec![images::add_pasted(&dir, &img, SystemTime::now())],
            NewImage::Files(paths) => paths.iter().map(|p| images::add_file(&dir, p)).collect(),
        };
        let mut markdown = Vec::new();
        let mut copied = Vec::new();
        let mut error = None;
        for result in results {
            match result {
                Ok(added) => {
                    markdown.push(added.markdown);
                    copied.extend(added.copied_to);
                }
                Err(e) => error = Some(e),
            }
        }
        if !markdown.is_empty() {
            self.insert_lines_at_cursor(ctx, &markdown.join("\n"));
        }
        if let Some(e) = error {
            self.notify_error(ctx, e);
        } else {
            let added = markdown.len();
            self.notify(
                ctx,
                match copied.as_slice() {
                    [] if added == 1 => "Image added".to_owned(),
                    [] => format!("{added} images added"),
                    [one] => format!("Image saved as {one}"),
                    many => format!("{} images saved in {}/", many.len(), images::IMAGE_DIR),
                },
            );
        }
    }

    /// Run after the document was saved via the "Save…" button of the image notification.
    pub(super) fn save_for_image(&mut self, ctx: &egui::Context) {
        if self.save(ctx)
            && let Some(image) = self.pending_image.take()
        {
            self.add_images(ctx, image);
        }
    }

    /// Replace the selection with `text`, on lines of its own, and put the cursor after it.
    pub(super) fn insert_lines_at_cursor(&mut self, ctx: &egui::Context, text: &str) {
        if !self.settings.view_mode.shows_editor() {
            self.settings.view_mode = ViewMode::Split;
        }
        let sel = self.current_selection(ctx);
        let bytes = editing::char_to_byte(&self.doc.text, sel.start)..editing::char_to_byte(&self.doc.text, sel.end);
        let mut block = text.to_owned();
        if self.doc.text[..bytes.start].chars().next_back().is_some_and(|c| c != '\n') {
            block.insert(0, '\n');
        }
        if self.doc.text[bytes.end..].chars().next().is_some_and(|c| c != '\n') {
            block.push('\n');
        }
        self.doc.text.replace_range(bytes, &block);
        self.doc.mark_changed();
        let caret = sel.start + block.chars().count();
        self.select_in_editor(ctx, caret..caret, true);
    }

    /// Handle images pasted from the clipboard and image files dropped on the window.
    /// Returns the dropped files that are not images (documents to open).
    pub(super) fn take_new_images(&mut self, ctx: &egui::Context) -> Vec<egui::DroppedFileHandle> {
        let pasted = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::PasteImage(img) => Some(img.clone()),
                _ => None,
            })
        });
        // Only when the editor (or nothing else) has the keyboard: not while typing in a dialog.
        if let Some(img) = pasted
            && ctx.memory(|m| m.focused().is_none_or(|id| id == self.editor_id))
        {
            self.add_images(ctx, NewImage::Pasted(img));
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let (pictures, others): (Vec<_>, Vec<_>) = dropped.into_iter().partition(|f| images::is_image(f.path()));
        if !pictures.is_empty() {
            let paths = pictures.iter().map(|f| f.path().to_path_buf()).collect();
            self.add_images(ctx, NewImage::Files(paths));
        }
        others
    }

    // -----------------------------------------------------------------------
    // Recovery, auto-save and watching the files
    // -----------------------------------------------------------------------

    /// Bring back unsaved work from sessions that ended without saving: into the tab that
    /// already shows the file, or into a new tab.
    pub(super) fn restore(&mut self, ctx: &egui::Context) {
        let Some(mut recovery) = self.disk.recovery.take() else { return };
        let mut count = 0;
        recovery.take_orphans(|mut snapshot, claim| {
            if let Some(path) = &mut snapshot.path {
                if let Ok(absolute) = std::path::absolute(&*path) {
                    *path = absolute;
                } else {
                    snapshot.detach();
                }
            }
            let mut on_disk = snapshot.path.as_deref().map(read_document_file);
            let mut existing = snapshot.path.as_deref().and_then(|p| self.tab_with_path(p));
            let duplicate = existing.is_some_and(|index| self.disk.recovered.contains(&self.tabs[index].uid));
            let unverified_path = match &on_disk {
                Some(Ok((_, identity))) => snapshot.identity.is_none() || snapshot.identity != *identity,
                Some(Err(e)) => e.kind() != std::io::ErrorKind::NotFound,
                None => false,
            };
            let mismatched_tab = existing.is_some_and(|index| {
                let disk = if index == self.active { &self.disk.doc } else { &self.tabs[index].disk };
                disk.identity != snapshot.identity
            });
            let detach = duplicate || unverified_path || mismatched_tab;
            if detach {
                snapshot.detach();
                existing = None;
                on_disk = None;
            }
            let uid = match existing {
                Some(index) => self.tabs[index].uid,
                None if self.active_is_blank() => self.active_uid(),
                None => self.next_uid + 1,
            };
            if let Err(e) = claim(uid, detach) {
                log::warn!("Could not take over a recovery copy: {e}");
                return;
            }

            let on_disk = on_disk.and_then(Result::ok);
            let file_missing = snapshot.path.is_some() && on_disk.is_none();
            match existing {
                Some(index) => self.activate(ctx, index),
                None => {
                    let doc = match (&snapshot.path, on_disk) {
                        (Some(path), Some((bytes, _))) => {
                            Document::from_bytes(snapshot.name.clone(), Some(path.clone()), &bytes)
                        }
                        (path, _) => {
                            let mut doc = Document::default();
                            doc.name.clone_from(&snapshot.name);
                            doc.path.clone_from(path);
                            doc
                        }
                    };
                    self.open_in_tab(ctx, doc);
                    self.disk.set_identity(snapshot.identity);
                }
            }
            self.doc.crlf = snapshot.crlf;
            self.doc.text = snapshot.text;
            self.doc.mark_changed();
            if self.doc.path.is_none() || file_missing {
                self.doc.mark_unsaved();
            }
            self.disk.doc.snapshot_revision = self.doc.revision;
            self.disk.doc.recovered_revision = Some(self.doc.revision);
            if file_missing {
                self.disk.doc.missing = true;
            }
            self.disk.recovered.push(uid);
            count += 1;
        });
        self.disk.recovery = Some(recovery);
        if count > 0 {
            let what = if count == 1 { self.doc.name.clone() } else { format!("{count} documents") };
            self.notify_with_action(
                ctx,
                format!("Recovered unsaved changes to {what} from your last session"),
                "Discard",
                ToastAction::DiscardRecovered,
            );
        }
    }

    /// Throw away recovered changes: back to the file on disk, or close new documents.
    pub(super) fn discard_recovered(&mut self, ctx: &egui::Context) {
        let mut discarded = false;
        let mut error = None;
        for uid in std::mem::take(&mut self.disk.recovered) {
            let Some(index) = self.tabs.iter().position(|t| t.uid == uid) else { continue };
            let (doc, disk) = if index == self.active {
                (&self.doc, &self.disk.doc)
            } else {
                (&self.tabs[index].doc, &self.tabs[index].disk)
            };
            if disk.recovered_revision != Some(doc.revision) {
                continue;
            }
            self.activate(ctx, index);
            let on_disk = self.doc.path.clone().map(|p| (read_document_file(&p), p));
            if let Some((Err(e), _)) = &on_disk
                && e.kind() != std::io::ErrorKind::NotFound
            {
                self.disk.recovered.push(uid);
                error = Some(format!("Could not read {}: {e}", self.doc.name));
                continue;
            }
            if let Some(recovery) = &mut self.disk.recovery
                && let Err(e) = recovery.try_clear(uid)
            {
                self.disk.recovered.push(uid);
                error = Some(format!("Could not discard recovery for {}: {e}", self.doc.name));
                continue;
            }
            match on_disk {
                Some((Ok((bytes, identity)), path)) => {
                    let name = self.doc.name.clone();
                    self.load(ctx, Document::from_bytes(name, Some(path), &bytes));
                    self.disk.set_identity(identity);
                }
                _ => self.remove_active_tab(ctx),
            }
            discarded = true;
        }
        if let Some(error) = error {
            self.notify_with_action(ctx, error, "Retry discard", ToastAction::DiscardRecovered);
        } else if discarded {
            self.notify(ctx, "Recovered changes discarded");
        }
    }

    /// Called every frame: auto-save, look for outside changes and keep recovery copies,
    /// for every tab.
    pub(super) fn disk_tick(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let lost_focus = std::mem::replace(&mut self.disk.was_focused, focused) && !focused;
        let check_files = self.pending.is_none() && now >= self.disk.next_check;
        if check_files {
            self.disk.next_check = now + WATCH_INTERVAL;
        }
        let mut wake = self.tab_docs().any(|d| d.path.is_some()).then_some(self.disk.next_check - now);
        let mut wait = |seconds: f64| wake = Some(wake.map_or(seconds, |w: f64| w.min(seconds)));

        self.park();
        let auto_save = self.settings.auto_save && self.pending.is_none() && !self.allow_close;
        let mut messages: Vec<(bool, String)> = Vec::new();
        let mut reloaded: Vec<(u64, std::ops::Range<usize>)> = Vec::new();
        let Self { tabs, disk, .. } = self;
        for tab in tabs.iter_mut() {
            if tab.doc.revision != tab.disk.changed.0 {
                tab.disk.changed = (tab.doc.revision, now);
                if tab.disk.recovered_revision != Some(tab.doc.revision) {
                    tab.disk.recovered_revision = None;
                }
            }
            if check_files {
                match watch(tab, disk.history.as_ref()) {
                    Watched::Reloaded => {
                        reloaded.push((tab.uid, tab.selection.clone()));
                        messages.push((false, format!("Reloaded {}: it was changed by another program", tab.doc.name)));
                    }
                    Watched::Deleted => messages.push((
                        true,
                        format!("“{}” was deleted or moved by another program. Save to keep it.", tab.doc.name),
                    )),
                    Watched::Conflict | Watched::Nothing => {}
                }
            }
            if auto_save {
                match autosave(tab, now, lost_focus, disk.history.as_ref()) {
                    Ok(Some(seconds)) => wait(seconds),
                    Ok(None) => {}
                    Err(e) => messages.push((true, e)),
                }
            }
            if let Some(recovery) = &mut disk.recovery
                && let Some(seconds) = keep_recovery_copy(tab, recovery, now)
            {
                wait(seconds);
            }
        }
        self.unpark();

        // Keep each reloaded tab's cursor inside its (possibly shorter) text.
        for (uid, sel) in reloaded {
            let id = editor_id(uid);
            if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) {
                let range = egui::text::CCursorRange::two(
                    egui::text::CCursor::new(sel.start),
                    egui::text::CCursor::new(sel.end),
                );
                state.cursor.set_char_range(Some(range));
                state.store(ctx, id);
            }
            if uid == self.active_uid() {
                self.md_cache = egui_commonmark::CommonMarkCache::default();
            }
        }
        for (error, text) in messages {
            if error { self.notify_error(ctx, text) } else { self.notify(ctx, text) }
        }
        if let Some(seconds) = wake {
            repaint_in(ctx, seconds);
        }
    }

    /// "The file changed on disk" question for the active tab, when it has unsaved changes too.
    pub(super) fn disk_dialogs(&mut self, ctx: &egui::Context) {
        if self.disk.doc.conflict.is_none() || self.disk.doc.conflict_deferred || self.pending.is_some() {
            return;
        }
        let mut choice = None;
        let modal = egui::Modal::new(Id::unique("file-changed")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("File changed on disk");
            ui.add_space(4.0);
            ui.label(format!(
                "“{}” was changed by another program, and you have unsaved changes here.",
                self.doc.name
            ));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Reload from disk").on_hover_text("Discard your changes").clicked() {
                    choice = Some(true);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .button(RichText::new("Keep my version").strong())
                        .on_hover_text("Saving will replace the other program's changes")
                        .clicked()
                    {
                        choice = Some(false);
                    }
                });
            });
        });
        if modal.should_close() && choice.is_none() {
            self.disk.doc.conflict_deferred = true;
        }
        if let Some(reload) = choice {
            self.resolve_conflict(ctx, reload);
        }
    }

    /// Answer the "file changed on disk" question for the active tab.
    pub(super) fn resolve_conflict(&mut self, ctx: &egui::Context, reload: bool) {
        if self.disk.doc.conflict.is_none() {
            return;
        }
        if reload {
            let Some(path) = self.doc.path.clone() else { return };
            let result = (|| -> std::io::Result<_> {
                let file = File::open(&path)?;
                let stamp = stamp_from_metadata(&file.metadata()?)?;
                let (bytes, identity) = read_open_document(file)?;
                Ok((bytes, identity, stamp))
            })();
            let (bytes, identity, stamp) = match result {
                Ok(loaded) => loaded,
                Err(e) => {
                    self.disk.doc.conflict_deferred = true;
                    self.notify_error(ctx, format!("Could not reload {}: {e}", path.display()));
                    return;
                }
            };
            let uid = self.active_uid();
            if let Some(recovery) = &mut self.disk.recovery
                && let Err(e) = recovery.try_clear(uid)
            {
                self.disk.doc.conflict_deferred = true;
                self.notify_error(ctx, format!("Could not discard recovery for {}: {e}", self.doc.name));
                return;
            }
            self.disk.forget(uid);

            let sel = self.selection.clone();
            let mut fresh = Document::from_bytes(self.doc.name.clone(), Some(path), &bytes);
            fresh.revision = self.doc.revision + 1;
            self.doc = fresh;
            self.md_cache = egui_commonmark::CommonMarkCache::default();
            let len = self.char_count();
            self.select_in_editor(ctx, sel.start.min(len)..sel.end.min(len), false);
            self.scroll_to_cursor = false;
            self.disk.doc.remember_stamp(Some(stamp));
            self.disk.doc.identity = identity;
            self.disk.doc.newline_signature = Some(newline_signature(&bytes));
        } else if let Some(fresh) = self.disk.doc.conflict.take() {
            self.disk.doc.conflict_deferred = false;
            self.disk.doc.missing = false;
            self.disk.doc.identity = self.disk.doc.conflict_identity.take();
            self.disk.doc.newline_signature = self.disk.doc.conflict_newline_signature.take();
            // The file now holds the other version: ours stays unsaved until saved.
            self.doc.set_saved_text(fresh.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_replace_file_preserves_io_error_kind() {
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NOT_SUPPORTED};

        let denied = win32_io_error(windows::core::Error::from(ERROR_ACCESS_DENIED));
        assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(can_fallback_in_place(&denied));

        let unsupported = win32_io_error(windows::core::Error::from(ERROR_NOT_SUPPORTED));
        assert_eq!(unsupported.raw_os_error(), Some(ERROR_NOT_SUPPORTED.0 as i32));
        assert!(can_fallback_in_place(&unsupported));

        let dir = tempfile::tempdir().unwrap();
        let err = replace_file(&dir.path().join("missing-src.md"), &dir.path().join("missing-dst.md")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn checked_writes_do_not_write_while_another_writer_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let history = History::new(dir.path().join("history"));
        let original = b"original";
        std::fs::write(&path, original).unwrap();
        let mut holder = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        holder.lock().unwrap();

        let link_update = Document::from_bytes("a.md".into(), Some(path.clone()), b"[note](new.md)");
        assert!(write_file_if_unchanged(Some(&history), &path, &link_update, original, file_identity(&holder).ok()).is_err());
        holder.rewind().unwrap();
        let mut current = Vec::new();
        holder.read_to_end(&mut current).unwrap();
        assert_eq!(current, original);

        let mut disk = DocDisk::default();
        disk.remember(Some(&path));
        let mut doc = Document::from_bytes("a.md".into(), Some(path.clone()), original);
        doc.text = "edited".into();
        assert!(disk.save_checked(&path, &doc, Some(&history), false).is_err());
        holder.rewind().unwrap();
        current.clear();
        holder.read_to_end(&mut current).unwrap();
        assert_eq!(current, original);
    }

    #[test]
    fn save_path_lock_survives_replacement_and_blocks_all_save_entry_points() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let data = dir.path().join("history");
        let history = History::new(data.clone());
        let other_history = History::new(data);
        let lock = lock_save_path(Some(&history), &path).unwrap();
        std::fs::write(&path, "original").unwrap();
        let first = identity_of(&path);
        let pending = write_temporary(&path, "updated", None).unwrap();
        replace_file(&pending.path, &path).unwrap();
        let identity = identity_of(&path);
        assert_ne!(identity, first);

        let mut disk = DocDisk::default();
        disk.remember(Some(&path));
        let mut doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"updated");
        doc.text = "edited".into();
        let err = disk.save_checked(&path, &doc, Some(&other_history), false).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
        assert!(write_file_if_unchanged(Some(&other_history), &path, &doc, b"updated", identity).is_err());
        assert!(write_file(Some(&other_history), &path, &doc).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"updated");

        drop(lock);
        assert!(disk.save_checked(&path, &doc, Some(&other_history), false).unwrap());
        assert!(!write_file_if_unchanged(Some(&history), &path, &doc, b"updated", identity).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"edited");
    }

    #[test]
    fn in_place_fallback_preserves_file_identity_and_rechecks_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let history = History::new(dir.path().join("history"));
        let original = b"original";
        std::fs::write(&path, original).unwrap();
        let identity = identity_of(&path);

        assert!(write_existing_in_place_if_unchanged(Some(&history), &path, original, identity, "updated").unwrap());
        assert_eq!(identity_of(&path), identity);
        assert_eq!(std::fs::read(&path).unwrap(), b"updated");

        assert!(!write_existing_in_place_if_unchanged(Some(&history), &path, original, identity, "stale").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"updated");
        assert_eq!(std::fs::read_dir(history.save_backup_dir()).unwrap().count(), 0);
    }

    #[test]
    fn in_place_fallback_refuses_to_write_without_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let history = History::new(dir.path().join("history"));
        let original = b"original";
        std::fs::write(&path, original).unwrap();
        std::fs::create_dir(dir.path().join("history")).unwrap();
        std::fs::write(history.save_backup_dir(), b"blocked").unwrap();

        assert!(write_existing_in_place_if_unchanged(Some(&history), &path, original, identity_of(&path), "updated").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn failed_in_place_save_retains_the_exact_original_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(dir.path().join("history"));
        let path = dir.path().join("a.md");
        let original = b"\xef\xbb\xbfline 1\r\nline 2\n";
        std::fs::write(&path, original).unwrap();
        let error = with_save_backup(Some(&history), &path, original, || {
            std::fs::write(&path, b"partial")?;
            Err(std::io::ErrorKind::StorageFull.into())
        }).unwrap_err();
        let backup = std::fs::read_dir(history.save_backup_dir()).unwrap().next().unwrap().unwrap().path();
        assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
        assert!(error.to_string().contains(&backup.display().to_string()));
        assert_eq!(std::fs::read(backup).unwrap(), original);
    }

    #[cfg(windows)]
    #[test]
    fn checked_save_keeps_windows_hard_link_aliases_in_sync() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let alias = dir.path().join("alias.md");
        std::fs::write(&path, "original").unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let mut disk = DocDisk::default();
        disk.remember(Some(&path));
        let mut doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"original");
        doc.text = "updated".into();

        let history = History::new(dir.path().join("history"));
        assert!(disk.save_checked(&path, &doc, Some(&history), false).unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "updated");
        assert_eq!(std::fs::read_to_string(alias).unwrap(), "updated");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_checked_save_follows_symlinks_and_preserves_permissions() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.md");
        let link = dir.path().join("link.md");
        std::fs::write(&target, "original").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&target, &link).unwrap();

        let mut disk = DocDisk::default();
        disk.remember(Some(&link));
        let mut doc = Document::from_bytes("link.md".into(), Some(link.clone()), b"original");
        doc.text = "updated".into();

        let history = History::new(dir.path().join("history"));
        assert!(disk.save_checked(&link, &doc, Some(&history), false).unwrap());
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "updated");
        assert_eq!(std::fs::metadata(link).unwrap().permissions().mode() & 0o777, 0o640);
    }

    #[cfg(unix)]
    #[test]
    fn checked_save_falls_back_when_the_parent_directory_is_not_writable() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        std::fs::write(&path, "original").unwrap();
        let mut disk = DocDisk::default();
        disk.remember(Some(&path));
        let mut doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"original");
        doc.text = "updated".into();

        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let data = tempfile::tempdir().unwrap();
        let history = History::new(data.path().join("history"));
        let result = disk.save_checked(&path, &doc, Some(&history), false);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(result.unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "updated");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn atomic_replacement_preserves_basic_macos_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("a.md");
        let temporary = dir.path().join(".replacement.tmp");
        std::fs::write(&original, "original").unwrap();
        std::fs::write(&temporary, "updated").unwrap();

        let metadata = std::fs::metadata(&original).unwrap();
        assert!(atomic_replacement_preserves_metadata(&original, &temporary, &metadata));
    }

    #[test]
    fn save_stays_unsaved_if_the_path_moves_during_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let moved = dir.path().join("moved.md");
        std::fs::write(&path, "original").unwrap();
        let mut disk = DocDisk::default();
        disk.remember(Some(&path));
        let mut file = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let identity = file_identity(&file).unwrap();
        write_open_file(&mut file, "new content").unwrap();
        drop(file);
        std::fs::rename(&path, &moved).unwrap();

        assert!(!disk.verify_written_path(&path, "a.md", Some(identity), b"new content").unwrap());
        assert!(disk.missing);
        assert!(disk.stamp.is_some(), "the watcher must still report the removed path");
        assert_eq!(std::fs::read_to_string(moved).unwrap(), "new content");

        std::fs::write(&path, "replacement").unwrap();
        assert!(!disk.verify_written_path(&path, "a.md", Some(identity), b"new content").unwrap());
        assert_eq!(disk.conflict.as_ref().unwrap().text, "replacement");
    }

    #[test]
    fn autosave_does_not_follow_the_path_to_a_replacement_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let history = History::new(dir.path().join("history"));
        std::fs::write(&path, "original").unwrap();
        let mut tab = Tab::new(1);
        tab.doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"original");
        tab.disk.remember(Some(&path));
        tab.doc.text.push_str(" edited");
        tab.doc.mark_changed();

        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "replacement").unwrap();
        assert!(matches!(autosave(&mut tab, 10.0, false, Some(&history)), Ok(None)));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "replacement");
        assert_eq!(tab.disk.conflict.as_ref().unwrap().text, "replacement");
    }

    #[test]
    fn autosave_does_not_overwrite_an_external_newline_style_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let history = History::new(dir.path().join("history"));
        std::fs::write(&path, b"first\r\nsecond\nthird\r\n").unwrap();
        let mut tab = Tab::new(1);
        tab.doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"first\r\nsecond\nthird\r\n");
        tab.disk.remember(Some(&path));
        tab.doc.text.push_str(" edited");
        tab.doc.mark_changed();

        std::fs::write(&path, b"first\nsecond\r\nthird\r\n").unwrap();
        assert!(matches!(autosave(&mut tab, 10.0, false, Some(&history)), Ok(None)));

        assert_eq!(std::fs::read(&path).unwrap(), b"first\nsecond\r\nthird\r\n");
        assert!(tab.disk.conflict.as_ref().unwrap().crlf);
    }

    #[test]
    fn autosave_detects_mixed_newline_changes_even_when_file_size_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let history = History::new(dir.path().join("history"));
        std::fs::write(&path, b"first\r\nsecond\nthird\r\n").unwrap();
        let mut tab = Tab::new(1);
        tab.doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"first\r\nsecond\nthird\r\n");
        tab.disk.remember(Some(&path));
        tab.doc.text.push_str(" edited");
        tab.doc.mark_changed();

        std::fs::write(&path, b"first\nsecond\r\nthird\r\n").unwrap();
        assert!(matches!(autosave(&mut tab, 10.0, false, Some(&history)), Ok(None)));

        assert_eq!(std::fs::read(&path).unwrap(), b"first\nsecond\r\nthird\r\n");
        assert!(tab.disk.conflict.as_ref().unwrap().crlf);
    }

    #[test]
    fn watcher_detects_an_external_newline_style_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        std::fs::write(&path, b"first\r\nsecond\r\nthird\n").unwrap();
        let mut tab = Tab::new(1);
        tab.doc = Document::from_bytes("a.md".into(), Some(path.clone()), b"first\r\nsecond\r\nthird\n");
        tab.disk.remember(Some(&path));
        tab.doc.text.push_str(" edited");
        tab.doc.mark_changed();

        std::fs::write(&path, b"first\nsecond\r\nthird\n").unwrap();

        assert!(matches!(watch(&mut tab, None), Watched::Conflict));
        assert!(tab.disk.conflict.as_ref().unwrap().crlf);
        assert_eq!(std::fs::read(&path).unwrap(), b"first\nsecond\r\nthird\n");
    }

    #[test]
    fn a_failed_recovery_write_retries_without_another_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut recovery = Recovery::start(dir.path().to_path_buf()).unwrap();
        let lock = std::fs::read_dir(dir.path()).unwrap().next().unwrap().unwrap();
        let owner = lock.path();
        let owner = owner.file_stem().unwrap().to_str().unwrap();
        let blocked = dir.path().join(format!("{owner}~1.tmp"));
        std::fs::create_dir(&blocked).unwrap();
        let mut tab = Tab::new(1);
        tab.doc.text = "unsaved".into();
        tab.doc.mark_changed();

        assert_eq!(keep_recovery_copy(&mut tab, &mut recovery, 10.0), Some(SNAPSHOT_DELAY));
        assert!(!recovery.has_copy(tab.uid));
        std::fs::remove_dir(blocked).unwrap();
        assert_eq!(keep_recovery_copy(&mut tab, &mut recovery, 10.0 + SNAPSHOT_DELAY), None);
        assert!(recovery.has_copy(tab.uid));
    }

    #[test]
    fn unreadable_change_does_not_authorize_autosave() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let history = History::new(dir.path().join("history"));
        std::fs::create_dir(&path).unwrap();
        let mut tab = Tab::new(1);
        tab.doc = Document::from_file("note.md".into(), Some(path.clone()), "old".into());
        tab.doc.text.push_str(" edited");
        tab.doc.mark_changed();
        let before = Some((SystemTime::UNIX_EPOCH, 0));
        tab.disk.stamp = before;

        assert!(matches!(watch(&mut tab, None), Watched::Nothing));
        assert_eq!(tab.disk.stamp, before);
        assert!(autosave(&mut tab, 10.0, false, Some(&history)).is_err());

        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "outside edit").unwrap();
        assert!(matches!(watch(&mut tab, None), Watched::Conflict));
        assert_eq!(tab.disk.conflict.as_ref().unwrap().text, "outside edit");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn write_file_over_readonly_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("readonly.md");
        let history = History::new(dir.path().join("history"));
        std::fs::write(&path, "original").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();

        let doc = Document::from_file("readonly.md".into(), Some(path.clone()), "updated".into());
        assert!(write_file(Some(&history), &path, &doc).is_err());

        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        {
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(&path, perms);
        }
        let temps: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(temps.is_empty(), "leftover temps: {temps:?}");
    }
}
