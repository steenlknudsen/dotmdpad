//! Installing on Windows, for the current user and without administrator rights.
//!
//! dotMDpad copies itself to `%LOCALAPPDATA%\Programs\dotMDpad`, adds a Start menu shortcut,
//! registers for Markdown files (*Open with*, *Default apps*, and the default for `.md` when no
//! other app has claimed it) and adds itself to *Settings → Apps* for uninstalling.
//! `dotmdpad-setup.exe` runs the bundled program's `--install` command. The portable
//! program also offers *Help → Install on This PC…* and `--uninstall`.

use std::fs;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, RPC_E_CHANGED_MODE, WIN32_ERROR};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{IShellLinkW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellLink};
use windows::core::{HSTRING, Interface, PCWSTR};

const APP: &str = "dotMDpad";
const PROG_ID: &str = "dotMDpad.Markdown";
const EXE: &str = "dotmdpad.exe";
pub const EXTENSIONS: &[&str] = &[".md", ".markdown", ".mdown", ".mkd", ".mkdn"];

/// Where things go. [`Layout::standard`] is the real one; tests use their own.
#[derive(Debug, Clone)]
pub struct Layout {
    pub program_dir: PathBuf,
    pub shortcut: PathBuf,
    /// Registry location under HKEY_CURRENT_USER: `Software` normally.
    pub registry_root: String,
}

impl Layout {
    pub fn standard() -> Option<Self> {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from)?;
        Some(Self {
            program_dir: local.join("Programs").join(APP),
            shortcut: roaming.join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{APP}.lnk")),
            registry_root: "Software".to_owned(),
        })
    }

    pub fn exe(&self) -> PathBuf {
        self.program_dir.join(EXE)
    }

    fn icon(&self) -> PathBuf {
        self.program_dir.join("dotmdpad.ico")
    }

    fn key(&self, rest: &str) -> String {
        format!("{}\\{rest}", self.registry_root)
    }

    fn uninstall_key(&self) -> String {
        self.key(&format!(r"Microsoft\Windows\CurrentVersion\Uninstall\{APP}"))
    }
}

// ---------------------------------------------------------------------------
// Registry helpers (HKEY_CURRENT_USER)
// ---------------------------------------------------------------------------

fn check(result: WIN32_ERROR, what: &str) -> Result<(), String> {
    if result.is_ok() { Ok(()) } else { Err(format!("Could not {what}: {}", windows::core::Error::from(result.to_hresult()).message())) }
}

fn set(key: &str, name: Option<&str>, value: RegValue) -> Result<(), String> {
    let mut hkey = HKEY::default();
    // SAFETY: valid strings and out-pointer; the key is closed below.
    let created = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut hkey, None)
    };
    check(created, &format!("create registry key {key}"))?;
    let name = name.map(HSTRING::from);
    let name_ptr = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let (kind, bytes): (REG_VALUE_TYPE, Vec<u8>) = match value {
        RegValue::Text(text) => {
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            (REG_SZ, wide.iter().flat_map(|c| c.to_le_bytes()).collect())
        }
        RegValue::Number(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
    };
    // SAFETY: `hkey` is open; `bytes` holds data of the declared type.
    let result = unsafe { RegSetValueExW(hkey, name_ptr, None, kind, Some(&bytes)) };
    // SAFETY: closing the key opened above.
    let _ = unsafe { RegCloseKey(hkey) };
    check(result, &format!("write registry value in {key}"))
}

enum RegValue<'a> {
    Text(&'a str),
    Number(u32),
}

fn set_text(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    set(key, name, RegValue::Text(value))
}

fn get_text(key: &str, name: Option<&str>) -> Option<String> {
    let name = name.map(HSTRING::from);
    let name_ptr = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let mut size = 0u32;
    let key = HSTRING::from(key);
    // SAFETY: first call asks for the size only.
    let first = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, name_ptr, RRF_RT_REG_SZ, None, None, Some(&mut size)) };
    if first.is_err() || size == 0 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buf` has room for `size` bytes.
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &key, name_ptr, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if read.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn delete_tree(key: &str) -> Result<(), String> {
    // SAFETY: plain call with a valid string.
    let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(result, &format!("remove registry key {key}")) }
}

fn delete_value(key: &str, name: Option<&str>) -> Result<(), String> {
    let name = name.map(HSTRING::from);
    let name_ptr = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    // SAFETY: plain call with valid strings.
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name_ptr) };
    if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(result, &format!("remove registry value in {key}")) }
}

/// The program registered as the default for `ext` system-wide (HKEY_CLASSES_ROOT merges
/// HKEY_LOCAL_MACHINE with the user's own settings), if any.
fn default_handler(ext: &str) -> Option<String> {
    use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
    let mut size = 0u32;
    // SAFETY: size query only.
    let result =
        unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &HSTRING::from(ext), PCWSTR::null(), RRF_RT_REG_SZ, None, None, Some(&mut size)) };
    (result.is_ok() && size > 2).then(String::new)
}

// ---------------------------------------------------------------------------
// Install / uninstall
// ---------------------------------------------------------------------------

/// Is dotMDpad installed (according to `layout`)?
pub fn is_installed(layout: &Layout) -> bool {
    layout.exe().is_file() && get_text(&layout.uninstall_key(), Some("DisplayName")).is_some()
}

/// Is this program the installed copy?
pub fn running_installed(layout: &Layout) -> bool {
    let canonical = |p: &Path| fs::canonicalize(p).ok();
    std::env::current_exe().ok().and_then(|p| canonical(&p)).is_some_and(|me| Some(me) == canonical(&layout.exe()))
}

/// Install (or update) from the program file `source`.
pub fn install(layout: &Layout, source: &Path) -> Result<(), String> {
    fs::create_dir_all(&layout.program_dir).map_err(|e| format!("Could not create {}: {e}", layout.program_dir.display()))?;
    let exe = layout.exe();
    let same = fs::canonicalize(source).ok().is_some_and(|s| fs::canonicalize(&exe).ok() == Some(s));
    if !same {
        fs::copy(source, &exe).map_err(|e| {
            format!("Could not copy dotMDpad to {}: {e}. If the installed dotMDpad is running, close it and try again.", exe.display())
        })?;
    }
    fs::write(layout.icon(), crate::icon::ico_file()).map_err(|e| format!("Could not write the icon: {e}"))?;

    let exe_str = exe.display().to_string();
    let icon = layout.icon().display().to_string();
    let open = format!("\"{exe_str}\" \"%1\"");

    // The document type.
    let prog_id = layout.key(&format!(r"Classes\{PROG_ID}"));
    set_text(&prog_id, None, "Markdown document")?;
    set_text(&format!(r"{prog_id}\DefaultIcon"), None, &icon)?;
    set_text(&format!(r"{prog_id}\shell\open\command"), None, &open)?;

    // The application, for "Open with".
    let app = layout.key(&format!(r"Classes\Applications\{EXE}"));
    set_text(&app, Some("FriendlyAppName"), APP)?;
    set_text(&format!(r"{app}\DefaultIcon"), None, &icon)?;
    set_text(&format!(r"{app}\shell\open\command"), None, &open)?;

    // Capabilities, for Settings → Default apps.
    let capabilities = layout.key(&format!(r"{APP}\Capabilities"));
    set_text(&capabilities, Some("ApplicationName"), APP)?;
    set_text(&capabilities, Some("ApplicationDescription"), "A friendly Markdown viewer and editor")?;
    set_text(&layout.key("RegisteredApplications"), Some(APP), &capabilities)?;

    let claimed_key = layout.key(&format!(r"{APP}\Claimed"));
    for ext in EXTENSIONS {
        set_text(&format!(r"{app}\SupportedTypes"), Some(ext), "")?;
        set_text(&layout.key(&format!(r"Classes\{ext}\OpenWithProgids")), Some(PROG_ID), "")?;
        set_text(&format!(r"{capabilities}\FileAssociations"), Some(ext), PROG_ID)?;
        // Become the default only where nothing else is: never take over another app's files.
        let user_default = get_text(&layout.key(&format!(r"Classes\{ext}")), None).filter(|v| !v.is_empty());
        let unclaimed = user_default.is_none() && (layout.registry_root != "Software" || default_handler(ext).is_none());
        if unclaimed || user_default.as_deref() == Some(PROG_ID) {
            set_text(&layout.key(&format!(r"Classes\{ext}")), None, PROG_ID)?;
            set_text(&claimed_key, Some(ext), "1")?;
        }
    }

    // Settings → Apps.
    let uninstall = layout.uninstall_key();
    set_text(&uninstall, Some("DisplayName"), APP)?;
    set_text(&uninstall, Some("DisplayIcon"), &icon)?;
    set_text(&uninstall, Some("DisplayVersion"), env!("CARGO_PKG_VERSION"))?;
    set_text(&uninstall, Some("Publisher"), APP)?;
    set_text(&uninstall, Some("InstallLocation"), &layout.program_dir.display().to_string())?;
    set_text(&uninstall, Some("UninstallString"), &format!("\"{exe_str}\" --uninstall"))?;
    set(&uninstall, Some("NoModify"), RegValue::Number(1))?;
    set(&uninstall, Some("NoRepair"), RegValue::Number(1))?;
    let size_kb = fs::metadata(&exe).map_or(0, |m| m.len() / 1024) as u32;
    set(&uninstall, Some("EstimatedSize"), RegValue::Number(size_kb))?;

    create_shortcut(&layout.shortcut, &exe, &layout.icon())?;
    notify_shell();
    Ok(())
}

/// Remove everything [`install`] added. Documents, settings and history stay.
pub fn uninstall(layout: &Layout) -> Result<(), String> {
    let claimed_key = layout.key(&format!(r"{APP}\Claimed"));
    for ext in EXTENSIONS {
        delete_value(&layout.key(&format!(r"Classes\{ext}\OpenWithProgids")), Some(PROG_ID))?;
        let ext_key = layout.key(&format!(r"Classes\{ext}"));
        if get_text(&claimed_key, Some(ext)).is_some() && get_text(&ext_key, None).as_deref() == Some(PROG_ID) {
            delete_value(&ext_key, None)?;
        }
    }
    delete_tree(&layout.key(&format!(r"Classes\{PROG_ID}")))?;
    delete_tree(&layout.key(&format!(r"Classes\Applications\{EXE}")))?;
    delete_value(&layout.key("RegisteredApplications"), Some(APP))?;
    delete_tree(&layout.key(APP))?;
    delete_tree(&layout.uninstall_key())?;
    let _ = fs::remove_file(&layout.shortcut);
    notify_shell();

    // A running program can't delete itself: when this is the installed copy, a helper waits
    // for this process to exit (even while a confirmation dialog is open) and removes the folder.
    if running_installed(layout) {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system_root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let powershell = system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        std::process::Command::new(powershell)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Wait-Process -Id $env:DOTMDPAD_PID -ErrorAction SilentlyContinue; \
                 for ($i = 0; $i -lt 20 -and (Test-Path -LiteralPath $env:DOTMDPAD_DIR); $i++) { \
                     Remove-Item -LiteralPath $env:DOTMDPAD_DIR -Recurse -Force -ErrorAction SilentlyContinue; \
                     if (Test-Path -LiteralPath $env:DOTMDPAD_DIR) { Start-Sleep -Milliseconds 150 } \
                 }",
            ])
            .env("DOTMDPAD_PID", std::process::id().to_string())
            .env("DOTMDPAD_DIR", layout.program_dir.as_os_str())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Could not remove {}: {e}", layout.program_dir.display()))?;
    } else if layout.program_dir.exists() {
        fs::remove_dir_all(&layout.program_dir).map_err(|e| {
            format!("Could not remove {}: {e}. If dotMDpad is running from there, close it and try again.", layout.program_dir.display())
        })?;
    }
    Ok(())
}

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn create_shortcut(shortcut: &Path, target: &Path, icon: &Path) -> Result<(), String> {
    if let Some(dir) = shortcut.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let failed = |e: windows::core::Error| format!("Could not create the Start menu shortcut: {}", e.message());
    // SAFETY: COM calls on interfaces created here; `_com` drops after all COM interfaces below.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Err(failed(windows::core::Error::from(hr)));
        }
        let _com = ComGuard(hr.is_ok());
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(failed)?;
        link.SetPath(&HSTRING::from(target.as_os_str())).map_err(failed)?;
        link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0).map_err(failed)?;
        link.SetDescription(&HSTRING::from("A friendly Markdown viewer and editor")).map_err(failed)?;
        if let Some(dir) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str())).map_err(failed)?;
        }
        let file: IPersistFile = link.cast().map_err(failed)?;
        file.Save(&HSTRING::from(shortcut.as_os_str()), true).map_err(failed)?;
    }
    Ok(())
}

/// Tell Explorer that file associations changed (new icons, "Open with" entries).
fn notify_shell() {
    // SAFETY: plain notification without item pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Open *Settings → Default apps* at dotMDpad, where the user can make it the default for `.md`.
pub fn open_default_apps_settings() -> Result<(), String> {
    open::that_detached(format!("ms-settings:defaultapps?registeredAppUser={APP}"))
        .map_err(|e| format!("Could not open Settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Installs into a private registry branch and temporary folders, then uninstalls.
    #[test]
    fn install_and_uninstall_leave_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("dotmdpad-install-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let layout = Layout {
            program_dir: dir.join("Programs").join(APP),
            shortcut: dir.join("Start Menu").join("dotMDpad.lnk"),
            registry_root: format!(r"Software\dotMDpadTest-{}", std::process::id()),
        };
        // A stand-in for the program file.
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.exe");
        fs::write(&source, b"MZ test program").unwrap();
        // Another app already owns .markdown: it must stay the default.
        set_text(&layout.key(r"Classes\.markdown"), None, "Other.App").unwrap();

        assert!(!is_installed(&layout));
        install(&layout, &source).unwrap();
        assert!(is_installed(&layout));
        assert_eq!(fs::read(layout.exe()).unwrap(), b"MZ test program");
        assert!(layout.icon().is_file() && layout.shortcut.is_file());
        let exe = layout.exe().display().to_string();
        assert_eq!(
            get_text(&layout.key(r"Classes\dotMDpad.Markdown\shell\open\command"), None),
            Some(format!("\"{exe}\" \"%1\""))
        );
        assert_eq!(get_text(&layout.key(r"Classes\.md"), None).as_deref(), Some(PROG_ID), "unclaimed: dotMDpad is the default");
        assert_eq!(get_text(&layout.key(r"Classes\.markdown"), None).as_deref(), Some("Other.App"), "claimed: left alone");
        assert!(get_text(&layout.key(r"Classes\.markdown\OpenWithProgids"), Some(PROG_ID)).is_some(), "but listed in Open with");
        assert_eq!(
            get_text(&layout.uninstall_key(), Some("UninstallString")),
            Some(format!("\"{exe}\" --uninstall"))
        );
        // Installing again (an update) works.
        install(&layout, &source).unwrap();

        uninstall(&layout).unwrap();
        assert!(!is_installed(&layout));
        assert!(!layout.program_dir.exists() && !layout.shortcut.exists());
        assert_eq!(get_text(&layout.key(r"Classes\.md"), None), None);
        assert_eq!(get_text(&layout.key(r"Classes\.markdown"), None).as_deref(), Some("Other.App"));
        assert_eq!(get_text(&layout.key(r"Classes\dotMDpad.Markdown"), None), None);

        delete_tree(&layout.registry_root).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
