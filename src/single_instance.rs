//! One window for all documents (desktop): opening a file while dotMDpad is already running
//! adds a tab to the running window instead of starting a second copy.
//!
//! The first instance holds an exclusive lock on `instance.lock` in the app's data folder for
//! as long as it runs; the operating system releases it however the process ends, so a crashed
//! instance never blocks the next start. A later start that can't get the lock drops the file
//! names into the `inbox` folder and quits; the running instance picks them up within a
//! fraction of a second. (Plain files: no sockets or pipes to set up or secure.)

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often the running instance looks for files to open.
const POLL: Duration = Duration::from_millis(150);

pub enum Start {
    /// This is the running instance: keep this value alive while running.
    Primary(Primary),
    /// Another instance is running and was asked to open the files.
    Forwarded,
}

pub struct Primary {
    _lock: File,
    inbox: PathBuf,
}

/// Become the running instance, or hand `files` to the one that is running.
pub fn start(data_dir: &Path, files: &[PathBuf]) -> io::Result<Start> {
    fs::create_dir_all(data_dir)?;
    let lock = OpenOptions::new().create(true).write(true).truncate(false).open(data_dir.join("instance.lock"))?;
    let inbox = data_dir.join("inbox");
    match lock.try_lock() {
        Ok(()) => Ok(Start::Primary(Primary { _lock: lock, inbox })),
        Err(fs::TryLockError::WouldBlock) => {
            send(&inbox, files)?;
            Ok(Start::Forwarded)
        }
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Leave a message for the running instance: the files to open (none = just show the window).
fn send(inbox: &Path, files: &[PathBuf]) -> io::Result<()> {
    fs::create_dir_all(inbox)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let name = format!("{nanos:020}-{}", std::process::id());
    let lines: Vec<String> = files
        .iter()
        .map(|f| std::path::absolute(f).unwrap_or_else(|_| f.clone()).to_string_lossy().into_owned())
        .collect();
    // Write, then rename: the running instance never sees half a message.
    let tmp = inbox.join(format!("{name}.tmp"));
    fs::write(&tmp, lines.join("\n"))?;
    fs::rename(&tmp, inbox.join(format!("{name}.txt")))
}

/// Take the waiting messages, oldest first.
fn receive(inbox: &Path) -> Vec<Vec<PathBuf>> {
    let Ok(entries) = fs::read_dir(inbox) else { return Vec::new() };
    let mut names: Vec<PathBuf> =
        entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")).collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|path| {
            let text = fs::read_to_string(&path).ok()?;
            fs::remove_file(&path).ok()?; // another reader got it first
            Some(text.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect())
        })
        .collect()
}

impl Primary {
    /// Messages that arrived before this instance was ready (e.g. while starting up).
    pub fn waiting(&self) -> Vec<Vec<PathBuf>> {
        receive(&self.inbox)
    }

    /// Call `on_message` (on a background thread) for every message from now on.
    pub fn listen(&self, on_message: impl Fn(Vec<PathBuf>) + Send + 'static) {
        let inbox = self.inbox.clone();
        std::thread::Builder::new()
            .name("dotmdpad-inbox".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(POLL);
                    for message in receive(&inbox) {
                        on_message(message);
                    }
                }
            })
            .ok();
    }
}

/// Let the running instance bring its window to the front (Windows only lets the program
/// the user just started do that, unless it hands the right on).
pub fn allow_focus_transfer() {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        // SAFETY: plain Win32 call without pointers.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dotmdpad-instance-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_second_start_hands_its_files_to_the_first() {
        let dir = temp_dir("forward");
        let Ok(Start::Primary(first)) = start(&dir, &[]) else { panic!("the first start runs") };
        let files = [PathBuf::from("C:/docs/a.md"), PathBuf::from("C:/docs/b c.md")];
        assert!(matches!(start(&dir, &files), Ok(Start::Forwarded)));
        assert!(matches!(start(&dir, &[]), Ok(Start::Forwarded)), "no files: just show the window");
        let messages = first.waiting();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0], files.map(|f| std::path::absolute(f).unwrap()));
        assert!(messages[1].is_empty());
        assert!(first.waiting().is_empty(), "each message is delivered once");
        drop(first);
        assert!(matches!(start(&dir, &[]), Ok(Start::Primary(_))), "after the first quits, the next start runs");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn messages_arrive_while_listening() {
        let dir = temp_dir("listen");
        let Ok(Start::Primary(first)) = start(&dir, &[]) else { panic!() };
        let (tx, rx) = std::sync::mpsc::channel();
        first.listen(move |files| {
            let _ = tx.send(files);
        });
        assert!(matches!(start(&dir, &[PathBuf::from("x.md")]), Ok(Start::Forwarded)));
        let files = rx.recv_timeout(Duration::from_secs(5)).expect("delivered");
        assert!(files[0].ends_with("x.md"));
        drop(first);
        let _ = fs::remove_dir_all(&dir);
    }
}
