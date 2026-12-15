# Code Review: Markcraft (`dotMDpad`)

## Executive Summary

Reviewed all **41 Rust source files (~17.5k LOC)** plus `Cargo.toml`, `index.html`, `.github/workflows/ci.yml`, and `.gitignore`.

### Automated Check Results
- **`cargo clippy --all-targets`**: Passed (0 code warnings).
- **`cargo clippy --target wasm32-unknown-unknown -- -D warnings`**: Passed (0 code warnings).
- **`cargo test --all-targets`**: **233 passed, 6 ignored, 1 failed** — [`install::tests::install_and_uninstall_leave_nothing_behind`](file:///C:/Projects/rust/markcraft/src/install.rs#L320) failed under the sandbox (`Access is denied`) because the unit test writes directly to real `HKCU` Windows Registry keys.

### Findings Overview

| Severity | Count | Primary Themes |
| --- | ---: | --- |
| **Critical** | 7 | Raw-HTML XSS & headless Chromium JS execution, arbitrary local executable launch via Markdown links, dictionary zip-slip path traversal, Frame-1 crash-recovery overwrite, checkbox-tick OOB panic, modal shortcut bypass (data loss), Unicode case-folding panic in `links::inside` |
| **High** | 22 | Win32 `unsafe` OOB reads & COM/WinRT leaks, Windows UNC/NTLM credential leaks, `cmd.exe` injection & uninstall race, temp-dir symlink/TOCTOU races, weak CSP nonces, zip-bomb OOM, file-watch/history/recovery data-loss races, `load()` cache staleness, `pair`/undock state corruption, broken `Ctrl+Shift+V`, Markdown/HTML/autoformat/highlight bugs, severe UI-thread & OOM performance issues |
| **Medium** | 28 | Literal `"{25CF} "` title bug, programmatic edits bypassing undo, PDF/dictionary/ODT/spell/image edge cases, IPC thread leak & races, non-absolutized CLI paths, stale async channels, UI-thread I/O & per-frame SDF icon rasterization |
| **Low & Hygiene** | 12 | Minor edge cases, `DotMdPadApp` `park()`/`unpark()` architecture, `.idea/` & generated root artifacts not gitignored, Windows temp-dir leaks in `flows.rs`, key test coverage gaps |

> [!CAUTION]
> **Top 3 immediate priorities before distributing to users opening untrusted Markdown files:**
> 1. **Sanitize HTML & enforce strict CSP** in [`export.rs`](file:///C:/Projects/rust/markcraft/src/export.rs#L158-L183) / [`pdf.rs`](file:///C:/Projects/rust/markcraft/src/pdf.rs#L127-L146) (currently executes arbitrary JS in headless Chrome/Edge on Print / Print Preview / Export PDF).
> 2. **Restrict Markdown link execution & local image reads** in [`note_links.rs`](file:///C:/Projects/rust/markcraft/src/app/note_links.rs#L174-L213) and [`platform/native.rs`](file:///C:/Projects/rust/markcraft/src/platform/native.rs#L61-L81) (currently allows executing `.bat`/`.exe`/`.ps1` and leaking Windows NTLMv2 hashes via UNC paths).
> 3. **Fix data-loss & crash bugs** in crash recovery ([`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L361-L414)), modal shortcut isolation ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L770-L821)), preview checkbox toggling ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2361-L2374)), and dictionary zip-slip ([`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L267)).

---

## Critical Findings

### C1. Unsanitized Raw HTML → XSS, Arbitrary JS Execution in Headless Chromium, Local File Inclusion & SSRF
- **Locations:** [`export.rs`](file:///C:/Projects/rust/markcraft/src/export.rs#L17-L22), [`export.rs`](file:///C:/Projects/rust/markcraft/src/export.rs#L41-L56), [`export.rs`](file:///C:/Projects/rust/markcraft/src/export.rs#L158-L183), [`pdf.rs`](file:///C:/Projects/rust/markcraft/src/pdf.rs#L127-L146), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L964-L980), [`print_preview.rs`](file:///C:/Projects/rust/markcraft/src/app/print_preview.rs#L76-L81)
- **Symbols:** `markdown_to_html`, `clipboard_html`, `standalone_html`, `pdf::html_to_pdf`, `DotMdPadApp::page_html`
- **Issue:** `pulldown-cmark` is built with `features = ["html"]` and passes raw HTML (`<script>`, `<iframe>`, `<object>`, inline `onerror=...`, `javascript:` URLs) straight into HTML output with no sanitization. In `standalone_html`, **no `Content-Security-Policy` is emitted at all when `opts.auto_print_nonce` is `None`** — which is the exact configuration used for **PDF export**, **Windows direct print**, **Print Preview**, and **HTML export**. `pdf::html_to_pdf` loads that HTML from `file:///` with `<base href="file:///.../">` in headless Chrome/Edge with JS and network access enabled. Opening an untrusted `.md` file and pressing `Ctrl+P` / `Ctrl+Shift+P` / Export PDF executes arbitrary JS, permits outbound requests/SSRF, leaks `document.baseURI` (username/paths), and embeds arbitrary local files via `file://` frames/images into the rendered PDF. Even when `auto_print_nonce` is `Some`, the CSP only sets `script-src` (missing `default-src`, `object-src 'none'`, `frame-src 'none'`, `connect-src 'none'`), and `nonce` / `page_size` are interpolated unescaped. `clipboard_html` also puts unsanitized HTML on the system clipboard.
- **Fix:** Sanitize rendered HTML with an allowlist (e.g., `ammonia`, or strip/escape `Event::Html`/`Event::InlineHtml` and disallow unsafe URL schemes). Always emit a strict CSP in `standalone_html` (defaulting to `default-src 'none'; style-src 'unsafe-inline'; img-src file: data:; script-src 'none'; object-src 'none'; frame-src 'none'; connect-src 'none'`, substituting `'nonce-...'` only for browser auto-print), validate `nonce`/`page_size`, and disable JS in headless PDF rendering.

### C2. Arbitrary Local Executable/Script Execution, Unrestricted URI Schemes & Windows NTLM Leak via Markdown Links
- **Locations:** [`note_links.rs`](file:///C:/Projects/rust/markcraft/src/app/note_links.rs#L174-L213)
- **Symbols:** `DotMdPadApp::follow_link`, `DotMdPadApp::open_link_target`, `DotMdPadApp::open_preview_links`
- **Issue:**
  1. **Editor Ctrl+click:** `links::resolve(&dir, dest)` performs no directory containment check. Drive paths (`C:/Windows/System32/cmd.exe`), `../` traversals, local scripts (`./setup.bat`, `./evil.ps1`, `./evil.lnk`), and Windows UNC paths (`//attacker.com/share/x.exe`) all resolve to `target`. `target.exists()` immediately triggers an outbound SMB connection (leaking NTLMv2 hashes on Windows), and non-document targets execute via `open::that_detached(&target)` (`ShellExecuteW`) with zero confirmation.
  2. **Preview click:** `open_preview_links` only intercepts `file://` URLs where `workspace::is_document(&path)` is true; any other `file://` URL (e.g. `[Details](./run.bat)` or `[Click](file:///C:/Windows/System32/calc.exe)`) stays in `o.commands` and is launched directly by `eframe`.
  3. **Arbitrary external schemes:** `links::is_external` accepts any scheme longer than 1 character (e.g. `file:///`, `ms-msdt:`, `search-ms:`, `smb://`) and passes it straight to `ctx.open_url`.
- **Fix:** Allowlist external schemes (`http`, `https`, `mailto`); reject UNC/network paths (`Prefix::UNC`/`VerbatimUNC`) before `exists()` or `open::that_detached`; intercept **all** `file://` and non-allowlisted `OpenUrl` commands in `open_preview_links`; block executable/script extensions or require explicit user confirmation showing the full resolved path before opening non-Markdown local files.

### C3. Zip-Slip / Path Traversal & Arbitrary File Write/Read/Delete in Dictionary Store
- **Locations:** [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L174-L176), [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L194-L213), [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L244-L289)
- **Symbols:** `Store::files`, `Store::read`, `Store::remove`, `Store::install`, `Store::install_file`
- **Issue:** In `install_file` (line 267), `.oxt`/`.zip` entry stems only strip up to the last forward slash (`stem.rsplit('/').next()`). On Windows, entries named `..\..\..\..\target.aff` / `..\..\..\..\target.dic` or `C:\Users\...\target.aff` contain no `/`, so `self.dir.join(format!("{code}.aff"))` traverses outside `self.dir` (or completely replaces `self.dir` on an absolute path) and writes arbitrary `.aff`/`.dic`/`.tmp` files. `Store::files(code)` performs no validation at all, so `read`/`remove`/`install` are similarly exposed if `code` comes from modified settings.
- **Fix:** Validate `code` centrally in a helper invoked by `files`/`install`/`read`/`remove`: split archive paths on `['/', '\\']`, require a single non-empty component matching `[A-Za-z0-9_-]+`, and reject `..`, `:`, leading `.`, and Windows reserved device names.

### C4. Crash Recovery Immediately Overwrites On-Disk Files on Frame 1 Under Default `auto_save = true` (Breaking "Discard") & Resurrects Deleted Files
- **Locations:** [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L195-L223), [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L361-L414)
- **Symbols:** `DotMdPadApp::restore`, `DotMdPadApp::discard_recovered`, `autosave`
- **Issue:** `Settings::default().auto_save` is `true`. In `restore()`, line 386 sets `self.disk.doc.changed = (self.doc.revision, f64::NEG_INFINITY)` to trigger an immediate recovery snapshot. However, `autosave()` reads the same `changed.1` timestamp. On Frame 1 — before the user can click **Discard** on the recovery toast — `idle = now - (-∞) = +∞ >= AUTOSAVE_DELAY`, so `autosave()` **immediately overwrites the file on disk with the recovered text**. Clicking **Discard** then reads back the already-overwritten file. Additionally, if the file was deleted before restart (`on_disk` is `None`), `stamp` stays `None` and `missing` stays `false`; `autosave()` evaluates `stamp_of(&path).ok() != tab.disk.stamp` as `None != None` (`false`) and **silently recreates the deleted file**. (Existing test `unsaved_tabs_come_back_after_a_crash` only tested `auto_save = false`.)
- **Fix:** Decouple recovery snapshot scheduling from `autosave` (never auto-save a tab while its `uid` is in `self.disk.recovered` until the user edits or saves it); set `self.disk.doc.missing = true` in `restore()` when `snapshot.path.is_some() && on_disk.is_none()`; require `let Some(expected) = tab.disk.stamp else { return Ok(None); }` in `autosave()`.

### C5. Guaranteed Out-of-Bounds Panic (and Document Corruption) When Ticking a Task-List Checkbox in Preview
- **Locations:** [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2361-L2374)
- **Symbol:** `DotMdPadApp::preview`
- **Issue:** Line 2373 assumes ticking a checkbox preserves byte length (`text[..source.len()]`). In `pulldown-cmark 0.13.6`, `scan_task_list_marker` consumes up to 3 leading spaces/tabs before `[` into the `TaskListMarker` byte span (e.g., for `-\t\t[ ] task`, the span is 4 bytes `"\t[ ]"`). `egui_commonmark` replaces that 4-byte span with 3-byte `"[x]"`, shrinking `text` by 1 byte. When `defs` is empty, `text[..source.len()]` **panics out-of-bounds**; when `defs` is non-empty, it silently splices `\n\n{defs}` into the document (or panics on a UTF-8 char boundary).
- **Fix:** Track `let suffix = if !defs.is_empty() && source.contains('[') { format!("\n\n{defs}") } else { String::new() };` and extract the updated block with `text.strip_suffix(&suffix).unwrap_or(&text)`.

### C6. Global Shortcuts & External Events Bypass Modal Dialogs → Silent Data Loss on Quit and Closing the Wrong Tab
- **Locations:** [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L770-L821), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1376-L1477), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2736-L2818), [`tabs.rs`](file:///C:/Projects/rust/markcraft/src/app/tabs.rs#L170-L196)
- **Symbols:** `DotMdPadApp::ui`, `DotMdPadApp::handle_shortcuts`, `DotMdPadApp::perform`, `DotMdPadApp::close_tabs`
- **Issue:** `handle_shortcuts(&ctx)` executes unconditionally before any modal check, and `self.pending: Option<Action>` does not record the target tab's `uid`:
  1. **Silent quit data loss (`quit_discarded` leak):** Quit with dirty tabs A & B → click "Don't save" on A (`quit_discarded.push(A)`) → modal advances to B (`pending = Some(Quit)`). Pressing `Ctrl+W` overwrites `pending = Some(CloseTab)` without clearing `quit_discarded`. Later edits to A are **silently discarded on future quit** because `A` remains in `quit_discarded`, and `on_exit()` deletes recovery copies.
  2. **Wrong tab closed without prompting:** Pressing `Ctrl+Tab` (or receiving `Msg::OpenFiles` / file drop) while `pending == Some(CloseTab)` switches `self.active` to Tab B; clicking "Don't save" removes Tab B instead of Tab A.
  3. **Conflict overwrite & background edits:** `Ctrl+S` while the external-conflict modal is open saves over external changes; `Ctrl+B/I/K/E` edit the document even when focus is in Find/Rename/Go-to-File; `Esc` dismisses the Find bar behind modals/popups.
- **Fix:** Add `has_modal_open(&self) -> bool` and skip `handle_shortcuts` (and defer `Msg::OpenFiles`/drops) while a modal is active; bind `pending` to `(uid, Action)` and always clear `quit_discarded` whenever `Quit` is cancelled or superseded; require `has_focus(self.editor_id)` for formatting shortcuts.

### C7. UTF-8 Slicing / Integer-Underflow Panic & Path Corruption in `links::inside` on Unicode Case-Folding
- **Locations:** [`links.rs`](file:///C:/Projects/rust/markcraft/src/links.rs#L117-L131)
- **Symbol:** `links::inside`
- **Issue:** On Windows and macOS, `inside` strips `ds` from `ps` (both lowercased) and slices the original `p.to_string_lossy()` using `[p_orig.len() - rest.len()..]`. Because `str::to_lowercase()` changes UTF-8 byte lengths (`'İ'` 2→3 bytes, `'ẞ'` 3→2 bytes):
  - `inside(Path::new("/a/İİİ.md"), Path::new("/a"))` → `12 - 13` **panics with integer underflow** (or OOB in release).
  - `inside(Path::new("/noté/İstanbul.md"), Path::new("/noté"))` → slices inside `'é'` (**non-char-boundary panic**).
  - `inside(Path::new("/notes/İstanbul/a.md"), Path::new("/notes"))` → silently returns `"s/İstanbul/a.md"`, corrupting rewritten links on folder rename.
- **Fix:** Compare `p.components()` and `d.components()` component-by-component (case-insensitively on Windows/macOS) and collect remaining original components into a `PathBuf`.

---

## High Severity Findings

### Security & `unsafe` Soundness

#### H1. `winprint.rs` `unsafe` Soundness: OOB Reads, Unvalidated `DEVMODEW`, Missing `GlobalUnlock` Guards & Unbalanced `RoInitialize`
- **Locations:** [`winprint.rs`](file:///C:/Projects/rust/markcraft/src/winprint.rs#L68-L101), [`winprint.rs`](file:///C:/Projects/rust/markcraft/src/winprint.rs#L189-L191), [`winprint.rs`](file:///C:/Projects/rust/markcraft/src/winprint.rs#L220-L226), [`winprint.rs`](file:///C:/Projects/rust/markcraft/src/winprint.rs#L378-L380)
- **Symbols:** `global_copy`, `device_name`, `PrintJob::open`, `render_pdf_pages`, `print_pdf`
- **Issue:**
  - `device_name` never calls `GlobalSize(h)`, dereferences `DEVNAMES` unchecked, offsets by `wDeviceOffset` unchecked, and runs an unbounded NUL scan `(0..).take_while(|&i| *start.add(i) != 0)` (OOB read / UB on truncated or non-terminated buffer).
  - `global_copy` checks `size == 0` *after* `GlobalLock(h)` and returns `Err` without `GlobalUnlock(h)`; neither helper uses an RAII unlock guard.
  - `PrintJob::open` passes `self.devmode.as_ptr().cast::<DEVMODEW>()` to `CreateDCW` without verifying `byte_size >= size_of::<DEVMODEW>()` and `dmSize + dmDriverExtra <= byte_size`.
  - Both `render_pdf_pages` and `print_pdf` call `let _ = RoInitialize(RO_INIT_MULTITHREADED)` without pairing `RoUninitialize()` (refcount leak) and silently ignore `RPC_E_CHANGED_MODE` (risking STA `.join()` deadlocks).
- **Fix:** Add RAII `GlobalLockGuard` and `WinRtGuard` (declared before WinRT objects so `RoUninitialize` runs after they drop); bound `device_name` and `DEVMODEW` against `GlobalSize(h)`; propagate `RoInitialize` errors.

#### H2. Windows UNC/SMB NTLM Credential Leak, Arbitrary Local Image Exfiltration & Unbounded Read/Hang in `read_image` + Duplicate ODT Copies
- **Locations:** [`platform/native.rs`](file:///C:/Projects/rust/markcraft/src/platform/native.rs#L61-L81), [`odt.rs`](file:///C:/Projects/rust/markcraft/src/odt.rs#L194-L235)
- **Symbols:** `platform::native::read_image`, `Writer::image`
- **Issue:** `read_image` allows `file://`, absolute paths, `../` escapes, and Windows UNC paths (`\\attacker.com\share\a.png`, `//attacker.com/share/a.png`, `file:////attacker.com/...`) with a case-sensitive scheme check (`DATA:` passes through) and no `is_file()` or byte cap. Exporting an untrusted `.md` file to `.odt` can leak NTLMv2 hashes via SMB on Windows, embed arbitrary local images from anywhere on disk, or OOM/hang the UI thread on Unix (`/dev/zero`, FIFOs). `odt.rs` also embeds duplicate full copies for repeated references to the same image.
- **Fix:** Reject UNC prefixes (`Prefix::UNC`/`VerbatimUNC`, leading `//`/`\\`), restrict `read_image` to relative paths whose canonical path stays inside the document's canonical directory, check `metadata.is_file()` and cap reads via `Read::take(MAX_IMAGE_BYTES + 1)`, and deduplicate images inside `odt.rs`.

#### H3. `cmd.exe` `%VAR%` Expansion / Command Injection & Deterministic 2-Second Self-Uninstall Race
- **Locations:** [`install.rs`](file:///C:/Projects/rust/markcraft/src/install.rs#L251-L259), [`main.rs`](file:///C:/Projects/rust/markcraft/src/main.rs#L130-L135)
- **Symbols:** `install::uninstall`, `windows_setup`
- **Issue:**
  1. `uninstall()` interpolates `program_dir` into `.raw_arg(format!("/c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{dir}\""))` using unqualified `"cmd"`. `cmd.exe` expands `%VAR%` *even inside double quotes*, and any `"` in `layout.program_dir` injects shell commands.
  2. `uninstall()` spawns that 2-second timer and immediately returns `Ok(())`, after which `main.rs:132` blocks on a modal `rfd::MessageDialog` (`"dotMDpad was removed."`). Unless the user dismisses the dialog within 2 seconds, `dotmdpad.exe` is still locked when `rmdir /s /q` runs, silently leaving `dotmdpad.exe` and `program_dir` behind.
- **Fix:** Spawn cleanup *after* the confirmation dialog closes (or wait on the current PID via `Wait-Process -Id <pid>` / `WaitForSingleObject`), pass the directory path via an environment variable with `-LiteralPath` (no shell interpolation) using a full `%SystemRoot%` executable path, or fall back to `MoveFileExW(..., MOVEFILE_DELAY_UNTIL_REBOOT)`.

#### H4. Predictable Shared Temp Paths in Browser Print & PDF Export (Symlink Overwrite, TOCTOU, Self-Collision & World-Readable Leak)
- **Locations:** [`platform/native.rs`](file:///C:/Projects/rust/markcraft/src/platform/native.rs#L85-L92), [`pdf.rs`](file:///C:/Projects/rust/markcraft/src/pdf.rs#L86-L100)
- **Symbols:** `platform::native::print`, `pdf::TempDir::new`
- **Issue:**
  - `native::print` writes to predictable `/tmp/dotmdpad/<stem>-print.html` with default umask (`0644`), never cleans up, overwrites concurrent prints with the same stem, and is vulnerable to multi-user `/tmp` symlink overwrite, HTML swap TOCTOU, and `0700` DoS.
  - `pdf::TempDir::new` uses `create_dir_all` on `dotmdpad-pdf-{pid}-{nanos}` (succeeding if pre-created by an attacker or on same-tick concurrent Windows Print Preview + PDF Export calls), colliding on `--user-data-dir` and exposing private HTML/PDFs under default umask.
- **Fix:** Put browser print files in a user-private `0o700` directory under `data_dir` with CSPRNG filenames (`create_new(true)`, mode `0o600`) and prune old files; use `tempfile::Builder` (or atomic `create_dir` with mode `0o700` + random token/counter) in `pdf.rs`.

#### H5. Non-Cryptographic, Low-Entropy CSP Nonces on Web and Native
- **Locations:** [`platform/web.rs`](file:///C:/Projects/rust/markcraft/src/platform/web.rs#L112-L114), [`platform/native.rs`](file:///C:/Projects/rust/markcraft/src/platform/native.rs#L119-L130)
- **Symbols:** `platform::web::nonce`, `platform::native::nonce`
- **Issue:** Web uses `(js_sys::Math::random() * 1e16) as u64` (non-CSPRNG, ~53 bits); native uses `RandomState` (SipHash, non-CSPRNG, 64 bits). W3C CSP Level 3 requires ≥128 bits from a CSPRNG.
- **Fix:** Use `window.crypto().get_random_values_with_u8_array(&mut [0u8; 16])` on Web and `getrandom` / OS CSPRNG (16 bytes -> 32 hex chars) on native.

#### H6. Unbounded ZIP Decompression (Zip-Bomb OOM) in `dictionaries::Store::install_file`
- **Locations:** [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L249-L252), [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L268-L273)
- **Symbol:** `Store::install_file`
- **Issue:** Unlike `download()` (capped at `MAX_DOWNLOAD = 64 MiB`), `install_file()` calls `read_to_end` on `.oxt`/`.zip` entries and `fs::read` on `.aff`/`.dic` files with no size cap — synchronously on the UI thread ([`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L136)). A small zip bomb OOM-crashes the app.
- **Fix:** Cap archive reads with `Read::take(MAX_DOWNLOAD + 1)` (plus total archive budget), check `metadata()?.len()` for loose files, and run `install_file` on a background thread.

---

### Data Integrity & Application State Correctness

#### H7. External-Edit Clobbering in `watch()` and `resolve_conflict(true)`
- **Locations:** [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L153-L170), [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L528-L540)
- **Symbols:** `watch`, `DotMdPadApp::resolve_conflict`
- **Issue:**
  1. `watch()` sets `tab.disk.stamp = Some(stamp)` *before* `std::fs::read(&path)`. On a transient sharing violation (common on Windows when another program is writing), `read` fails, `stamp` is already updated, subsequent ticks skip the file, and `autosave()` sees matching stamps and **silently overwrites the external program's edits**.
  2. While `conflict == Some(v2)`, `watch()` pauses. If `v3` is written externally before the user clicks **Reload from disk**, `resolve_conflict(true)` loads stale `v2` and calls `disk.remember(path)`, stamping `v2` with `v3`'s metadata so `v3` is lost and overwritten on the next save.
- **Fix:** Only update `tab.disk.stamp` after `std::fs::read` succeeds; in `resolve_conflict(true)`, re-read the current file from disk (capturing its stamp before/around the read).

#### H8. Non-Atomic Document Writes, Non-Atomic History Merge & Unsynced Recovery Writes
- **Locations:** [`platform/native.rs`](file:///C:/Projects/rust/markcraft/src/platform/native.rs#L55-L57), [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L20-L22), [`history.rs`](file:///C:/Projects/rust/markcraft/src/history.rs#L136-L156), [`recovery.rs`](file:///C:/Projects/rust/markcraft/src/recovery.rs#L116-L122)
- **Symbols:** `platform::native::write`, `History::record_save`, `Recovery::write`
- **Issue:**
  - `platform::write` truncates files in-place via `fs::write`. Because `AUTOSAVE_DELAY` (1.5s) is shorter than `SNAPSHOT_DELAY` (2.0s), default auto-save can truncate a file on crash/disk-full before any recovery copy exists.
  - `History::record_save` removes `newest.file` (line 153) *before* writing the replacement version (line 156) via non-atomic `fs::write` — losing the version on error/crash.
  - `Recovery::write` renames `.tmp` without calling `File::sync_all()`, risking 0-byte recovery files after power loss.
- **Fix:** Write temp file + `sync_all()` + atomic `rename()` in `Recovery::write`, `History::record_save` (removing the old version only *after* rename succeeds), and `platform::native::write` (preserving permissions, with safe fallback for symlinks/restricted dirs).

#### H9. Crash Recovery TOCTOU Double-Recovery & Unlocked-File Window
- **Locations:** [`recovery.rs`](file:///C:/Projects/rust/markcraft/src/recovery.rs#L66-L68), [`recovery.rs`](file:///C:/Projects/rust/markcraft/src/recovery.rs#L79-L113), [`recovery.rs`](file:///C:/Projects/rust/markcraft/src/recovery.rs#L160-L163)
- **Symbols:** `Recovery::start`, `Recovery::take_orphans`, `is_orphan`
- **Issue:** `is_orphan` opens/locks the `.lock` file and immediately drops it, releasing the lock before `take_orphans` reads/deletes copies (concurrent launches both recover the same documents). Worse, `Recovery::start` creates `{id}.lock` unlocked before calling `try_lock()`; a racing `take_orphans` can lock and unlink that fresh `.lock` file, leaving Unix instances holding a lock on an unlinked inode (all future recovery copies become permanently invisible) or failing Windows `try_lock` with `WouldBlock`.
- **Fix:** Return `Option<File>` from `is_orphan` and hold the lock until `take_orphans` finishes processing that owner; in `start()`, create `{id}.lock.tmp` with `create_new(true)`, lock it first, and atomically rename to `{id}.lock`.

#### H10. Version History Disappears When a File Is Deleted on Windows (`\\?\` Prefix Mismatch) or Symlinked Unix/macOS Dirs
- **Locations:** [`history.rs`](file:///C:/Projects/rust/markcraft/src/history.rs#L87-L94)
- **Symbol:** `History::folder`
- **Issue:** While a file exists on Windows, `fs::canonicalize` returns `\\?\C:\Docs\notes.md`. After external deletion (when users actually need *Version History* to recover it), `canonicalize` fails and falls back to `std::path::absolute` (`C:\Docs\notes.md` without `\\?\`), hashing to a completely different folder and reporting no versions. The same happens on macOS/Linux under symlinked dirs (`/var` → `/private/var`).
- **Fix:** Canonicalize `doc.parent()` and rejoin `doc.file_name()` when `canonicalize(doc)` fails, and strip `\\?\` consistently on Windows (with fallback lookup for legacy hashes).

#### H11. Case-Only Rename Silently Destroys Existing Files on Linux / Case-Sensitive Filesystems
- **Locations:** [`folder.rs`](file:///C:/Projects/rust/markcraft/src/app/folder.rs#L520-L525)
- **Symbol:** `DotMdPadApp::apply_naming`
- **Issue:** `same_file` compares lowercased paths unconditionally on all OSes. On Linux (or case-sensitive APFS/NTFS directories), if both `readme.md` and `README.md` exist, renaming `readme.md` → `README.md` bypasses `new.exists()` and `rename(2)` silently overwrites and destroys `README.md`.
- **Fix:** Verify true filesystem identity when `new.exists()` (`(dev, ino)` on Unix; `GetFileInformationByHandle` on Windows) before allowing case-only rename over an existing path.

#### H12. `load()` Fails to Invalidate `stats`, `outline`, `spelling`, `last_autoformat` & `link_picker` Caches
- **Locations:** [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L725-L743), [`tabs.rs`](file:///C:/Projects/rust/markcraft/src/app/tabs.rs#L128-L139), [`tabs.rs`](file:///C:/Projects/rust/markcraft/src/app/tabs.rs#L218-L238), [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L207-L210)
- **Symbols:** `DotMdPadApp::load`, `open_in_tab`, `remove_active_tab`, `refresh_spelling`
- **Issue:** Both `Document::default()` and `Document::from_bytes()` start at `revision == 0`. Reusing the initial blank tab (`open_in_tab`) or closing the last clean tab (`remove_active_tab`) calls `load()` directly without changing `uid` or resetting caches. Consequently:
  - Opening any file on startup shows **0 words, empty outline, and 0 spelling mistakes / no underlines** until the first edit.
  - Closing the last clean tab leaves the closed document's word count, outline headings, spelling mistakes, and open `history_view` on the new blank `Untitled.md`.
- **Fix:** Reset `outline.0 = u64::MAX`, `stats.0 = u64::MAX`, `last_autoformat = None`, `spelling.key = None`, `spelling.menu = None`, `link_picker = None`, and `history_view = None` in `load()` (and allocate a fresh `uid` when replacing a tab, or use a monotonic global document revision).

#### H13. Stale Char Range in `spelling_menu` Corrupts Text; `history_view` Missing `doc.path` Check & Swallowed Restore Errors
- **Locations:** [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L34), [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L299-L376), [`history_view.rs`](file:///C:/Projects/rust/markcraft/src/app/history_view.rs#L106-L112), [`history_view.rs`](file:///C:/Projects/rust/markcraft/src/app/history_view.rs#L259-L272)
- **Symbols:** `DotMdPadApp::spelling_menu`, `DotMdPadApp::history_ui`, `DotMdPadApp::restore_version`
- **Issue:**
  - `spelling.menu` stores `(uid, range, word)` without `doc.revision`. Any edit or external reload while the context menu is open shifts indices, and clicking a suggestion calls `find::replace_range` on the stale range, corrupting unrelated text.
  - `history_ui` checks `view.uid != active` but not `self.doc.path`, so `Save As` or closing the last tab leaves the window open and lets Restore overwrite the wrong file.
  - `restore_version` logs and ignores `record_before_restore` errors, overwrites unsaved text (bypassing Undo, and auto-saved 1.5s later), and still shows `"The text before it is in the history too."`
- **Fix:** Store `revision` in `spelling.menu`, dismiss on revision change, and verify the slice matches `word` before replacing; verify `self.doc.path.as_deref() == Some(view.path.as_path())` in `history_ui`; abort or warn explicitly when `record_before_restore` fails.

#### H14. Side-by-Side (`pair`) & Undocked Windows: Wrong-Tab Shortcuts, `with_tab` Index Corruption, Leaked `scroll_to_cursor` & Bypassed Preview Links
- **Locations:** [`pair.rs`](file:///C:/Projects/rust/markcraft/src/app/pair.rs#L118-L202), [`undock.rs`](file:///C:/Projects/rust/markcraft/src/app/undock.rs#L162-L207), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L256), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2286-L2308)
- **Symbols:** `DotMdPadApp::with_tab`, `doc_view`, `second_window`, `undocked_window`, `editor`
- **Issue:**
  1. Switching to `second_window` via Alt+Tab/taskbar/title bar leaves `self.active` on the main window's tab; `second_window` runs `handle_shortcuts` before `doc_view`, executing `Ctrl+W`/`Ctrl+S`/`Ctrl+B` on the **wrong document**.
  2. Ctrl+clicking a link to an unopened file inside the inactive pane (`with_tab`) inserts a new tab into `self.tabs`, shifting `previous: usize`; `with_tab` then restores the wrong index.
  3. `scroll_to_cursor` is a single app-level `bool`, so Find/Outline/F7 in the right pane gets consumed by the left pane (drawn first).
  4. `open_preview_links(&ctx)` is only called on the root viewport, so clicking note links in undocked Preview or `second_window` bypasses tab opening and security checks and hands `file://` URLs directly to the OS.
- **Fix:** Activate `uid` in `second_window` when focused; store `previous_uid` (not index) in `with_tab` and defer link navigation; move `scroll_to_cursor` into per-tab state; call `open_preview_links(&ctx)` inside both child viewports.

#### H15. Advertised `Ctrl+Shift+V` Plain-Text Paste Shortcut Does Nothing on Desktop
- **Locations:** [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L667-L684), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1665-L1666)
- **Symbol:** `DotMdPadApp::smart_paste`
- **Issue:** `egui-winit 0.37` only translates `modifiers.command_only() && Key::V` (and Windows `Shift+Insert`) into `egui::Event::Paste`. Pressing `Ctrl+Shift+V` / `Cmd+Shift+V` never emits `Event::Paste`, so nothing is pasted at all (while `Shift+Insert` unexpectedly bypasses smart paste because `modifiers.shift` is true).
- **Fix:** Explicitly bind `cmd_shift(Key::V)` when the editor has focus, read plain text from `arboard::Clipboard` (normalizing `\r\n`), and insert it directly.

---

### Parsing, Formatting & Crash Bugs

#### H16. `links.rs` Path & Link Rewriting Corruption (`normalize`, `inside`, `address_range`)
- **Locations:** [`links.rs`](file:///C:/Projects/rust/markcraft/src/links.rs#L34-L65), [`links.rs`](file:///C:/Projects/rust/markcraft/src/links.rs#L90-L104), [`links.rs`](file:///C:/Projects/rust/markcraft/src/links.rs#L117-L131)
- **Symbols:** `address_range`, `normalize`, `inside`
- **Issue:**
  - `normalize(Path::new("../../a.md"))`: the 2nd `..` calls `out.pop()` which pops the 1st `".."`, returning `"a.md"`! Meanwhile `normalize(Path::new("/../a.md"))` pushes `".."` after root.
  - `inside(path, Path::new("C:\\"))` / `Path::new("/")` always returns `None` on Windows/macOS because `ds` already ends with the separator.
  - `address_range` uses `source.rfind("](")` and ignores backslash escapes (`\)`, `\>`), so `[Plan](plan.md "see [other](x)")` rewrites the title's `x` instead of `plan.md` on rename.
- **Fix:** Fix `normalize` by inspecting `out.components().next_back()`; make `inside` component-based (fixing C7 too); scan forward from `[` balancing brackets and skipping escapes/code spans in `address_range`.

#### H17. `html_to_md.rs` Integer-Overflow Panic, Stack Overflow & Broken Relative Links
- **Locations:** [`html_to_md.rs`](file:///C:/Projects/rust/markcraft/src/html_to_md.rs#L162-L200), [`html_to_md.rs`](file:///C:/Projects/rust/markcraft/src/html_to_md.rs#L550-L561)
- **Symbols:** `inline_runs`, `list`, `collect_blocks` / `block` / `raw_text`
- **Issue:**
  - `<ol start="18446744073709551615"><li>a</li></ol>` overflows `number += 1` (panic in debug, wrap in release).
  - Unbounded mutual recursion over nested `<div>`/`<span>` overflows the stack on deeply nested clipboard HTML.
  - `<a href="plan.md">plan.md</a>` emits `<plan.md>` (parsed by CommonMark as an invisible inline HTML tag, not a link), and spaced URLs emit invalid `<https://example.com/a b>`.
- **Fix:** Use `saturating_add(1)` (or clamp `start` to 999,999,999); add a `MAX_DEPTH` recursion limit; only emit `<href>` autolinks when `href` has an explicit URI scheme and no whitespace/`<`/`>`.

#### H18. `preview_map::blocks` Strips Leading Indentation from Indented Code Blocks
- **Locations:** [`preview_map.rs`](file:///C:/Projects/rust/markcraft/src/preview_map.rs#L21-L57)
- **Symbol:** `preview_map::blocks`
- **Issue:** In `pulldown-cmark 0.13.6`, `Event::Start(Tag::CodeBlock(Indented))` starts `range.start` *after* the first 4 spaces/tab. Because preview renders each block slice independently, every indented code block loses line 1's indentation and renders as a plain paragraph (or `#` heading).
- **Fix:** Extend top-level block `range.start` backward to line start whenever all intervening bytes are `' '` or `'\t'`.

#### H19. `autoformat.rs` Data Corruption, O(N²) Copying & Stack Overflow
- **Locations:** [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L84-L102), [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L221-L279), [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L415-L421), [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L613-L634), [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L724-L777), [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L846-L850)
- **Symbols:** `clean_line`, `PROTECTED`, `link_gap`, `table_rows`, `Formatter::block`, `autoformat_part`
- **Issue:**
  1. `clean_line` strips ZWJ (`\u{200D}`) and ZWNJ (`\u{200C}`), breaking ZWJ emoji (`👩‍💻`) and Persian/Indic scripts, and runs on **all** lines before `split_blocks` — mutating fenced code blocks and letting `# comment` inside fenced code suppress the real `# Title`.
  2. `Formatter::block` checks `#`/`>`/`<` before checking `indent_width < 4` (splitting indented code starting with `#`), and recurses while cloning `lines.to_vec()` + `lines.join("\n")` on consecutive `#` lines (O(N²) + stack overflow).
  3. Valid GFM tables without leading `|` (`a | b\n---|---\n1 | 2`) fall through to `paragraph()` and get `"  "` hard breaks appended; 1–2 hyphen separators (`| - | - |`) get a duplicate separator inserted; `:::` falsely passes as a separator.
  4. `PROTECTED` stops links at the first `)` (corrupting parenthesized URLs containing another URL) and splits 3+-backtick code spans; `https://.` emits `<https://>.`; `mailto:ann@example.org` becomes `mailto:<ann@example.org>`; unbalanced `(` in `www.` URLs produces broken links.
  5. Last item of a loose numbered list followed by prose (`1. A\n\n2. B\n\nClosing.`) becomes `## 2. B`.
- **Fix:** Keep `\u{200C}`/`\u{200D}`; split fenced blocks before `clean_line`; check `indent_width < 4` and replace tail recursion with a slice loop; share a GFM-compliant table separator helper; scan code spans & balanced-paren links instead of `PROTECTED` regex; check `self.last_kind() == Some(Kind::List)` for loose numbered lists.

#### H20. `editing::toggle_wrap` Multi-Span/Backtick Corruption & `highlight::apply_matches` Infinite Loop
- **Locations:** [`editing.rs`](file:///C:/Projects/rust/markcraft/src/editing.rs#L53-L86), [`highlight.rs`](file:///C:/Projects/rust/markcraft/src/highlight.rs#L315-L352)
- **Symbols:** `editing::toggle_wrap`, `highlight::apply_matches`
- **Issue:**
  - `toggle_wrap` strips only outer markers when selecting across two spans (`"**foo** and **bar**"` → `"foo** and **bar"`) and corrupts double-backtick spans (`` ``a ` b`` `` → `` `a ` b` ``).
  - `apply_matches` enters an infinite loop (until OOM) if given an inverted range `m.start > m.end`.
- **Fix:** Verify inner text has no matching delimiter before unwrapping in `toggle_wrap` and match exact backtick run lengths; guard `if m.start >= m.end { mi += 1; continue; }` in `apply_matches`.

---

### Performance & DoS Bottlenecks

#### H21. OOM DoS in `workspace::search` (Up to 2,000 × 8 MB = 16 GB Cloned)
- **Locations:** [`workspace.rs`](file:///C:/Projects/rust/markcraft/src/workspace.rs#L250-L258)
- **Symbol:** `workspace::search`
- **Issue:** Every `Hit` stores `text: line.to_owned()`. Searching a common character in a file containing a long line (e.g., an inline base64 image or minified `.txt` file up to 8 MB) clones that full line up to `MAX_HITS` (2,000) times, allocating gigabytes and OOM-crashing the app.
- **Fix:** Store only the bounded excerpt window in `Hit`, or share one `Arc<str>` (capped to a reasonable display length) across hits on the same line.

#### H22. Severe Per-Frame / UI-Thread Performance Hotspots
- **Locations:**
  - [`highlight.rs`](file:///C:/Projects/rust/markcraft/src/highlight.rs#L354-L383) (`Cache::get`) + [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L250)
  - [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1293-L1299) (`can_undo_redo`)
  - [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2321-L2389) (`preview`)
  - [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L29-L32), [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L201-L235) (`refresh_spelling`)
  - [`note_links.rs`](file:///C:/Projects/rust/markcraft/src/app/note_links.rs#L390-L408) (`links_view`)
  - [`folder.rs`](file:///C:/Projects/rust/markcraft/src/app/folder.rs#L686-L709) (`go_to_candidates`)
  - [`find.rs`](file:///C:/Projects/rust/markcraft/src/find.rs#L46-L53) (`replace_all`)
- **Issues:**
  1. `highlight::Cache::get` stores **two** full `String` copies of the document, compares full document text on every frame, and **deep-clones the entire `LayoutJob`** on every frame — and in `pair` mode, the single-entry cache misses 100% of frames.
  2. `can_undo_redo()` calls `TextEditState::undoer()`, which **clones up to 100 full document copies** on every hover frame while the Edit menu is open.
  3. `preview()` recomputes `base_url_for`, allocates every block string, and re-parses/renders **all** blocks on every frame with zero virtualization.
  4. `refresh_spelling` uses a single-entry cache, re-parsing and spellchecking both full documents at 60 FPS in `pair` mode.
  5. `links_view` runs a full `pulldown_cmark` parse and synchronous filesystem `stat()` per link on every frame.
  6. `go_to_candidates` runs O(N²) linear dedupe across up to 50,000 files plus synchronous `is_file()` calls on every keystroke.
  7. `find::replace_all` is O(K × N) (two full-prefix UTF-8 scans + tail `memmove` per match).
- **Fix:** Move highlight and spelling caches into per-tab state (and cache laid-out `Arc<Galley>` or compare revision instead of cloning `LayoutJob` per frame); cache `(revision, can_undo, can_redo)`; virtualize off-screen preview blocks using measured `placed` heights and cache `base_url`; cache outgoing links & use `HashSet` in `go_to_candidates`; rewrite `find::replace_all` in a single O(N) forward pass.

---

## Medium Severity Findings

### UI, Editor & App State
- **M1. Literal `"{25CF} "` in dirty window titles** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1480)): Missing `\u` prefix renders `{25CF} Untitled.md — dotMDpad` instead of `● Untitled.md — dotMDpad`.
- **M2. Programmatic edits bypass `TextEdit` undo; `undo_redo` & `replace_all` leave selection/find stale** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1250-L1291), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1352-L1370)): `apply_format`, `autoformat`, `replace_current`, `replace_all`, `continue_list`, and checkbox ticks do not snapshot `Undoer`; `undo_redo` skips updating `self.selection`/`scroll_to_cursor`; `replace_all` leaves `selection` unclamped and `find.current` stale.
- **M3. Preview double-click fires through floating windows & modals** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2397-L2407)): Uses raw `ctx.input` + `inner_rect.contains(pos)` without checking layer occlusion (`ui.rect_contains_pointer`).
- **M4. Hot-path O(N) scans in `status_bar` & `editor`** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2058-L2066), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2229), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2240-L2249)): Re-counts `char_count()` (already in `stats.chars`), runs `line_col` every frame, rebuilds `match_bytes` every frame, and clones the entire document on every Enter keystroke.
- **M5. Session restore shifts active tab index when earlier files are missing; WASM reloads drop dirty state** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L529-L556)): Filtering missing files/empty drafts without adjusting `active_file`/`active_draft` activates the wrong tab; restored WASM drafts start clean (`dirty = false`).
- **M6. Stuck worker flags & ignored `TryRecvError::Disconnected`** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1019-L1090), [`folder.rs`](file:///C:/Projects/rust/markcraft/src/app/folder.rs#L167-L186), [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L103-L197), [`note_links.rs`](file:///C:/Projects/rust/markcraft/src/app/note_links.rs#L333-L338)): Worker panics permanently wedge `print_busy`, `pdf_busy`, `folders.scanning`, `spelling.downloads`/`loading`, and `backlinks.running`.
- **M7. Duplicate tabs via `save_as` & unbounded file reads on `open_path`/`open_dropped`** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L848-L895), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L934-L959)): `save_as` allows two tabs to race on the same path; opening/dropping huge binary files has no size check.
- **M8. Narrow-window toast clipping, `Rename` modal focus-steal/backdrop ignore, and sync ODT export** ([`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L1100-L1117), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2033-L2089), [`app.rs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2620-L2646)).
- **M9. `BarDrag` & `tab_drag_update` never reset `left = false` on window re-entry** ([`undock.rs`](file:///C:/Projects/rust/markcraft/src/app/undock.rs#L56-L65), [`pair.rs`](file:///C:/Projects/rust/markcraft/src/app/pair.rs#L205-L214)): Brushing the top window edge makes undocking un-cancellable.
- **M10. Per-frame 128×128 SDF icon rasterization & Web (`wasm32`) embedded-viewport breakage** ([`undock.rs`](file:///C:/Projects/rust/markcraft/src/app/undock.rs#L172-L183), [`pair.rs`](file:///C:/Projects/rust/markcraft/src/app/pair.rs#L185-L198)): Calls `icon::icon_data()` every frame (~115k SDF evals at 60 FPS); Web opens unclosable embedded windows and runs `handle_shortcuts` twice.
- **M11. `print_preview.rs` state & resource bugs** ([`print_preview.rs`](file:///C:/Projects/rust/markcraft/src/app/print_preview.rs#L14-L133)): Not bound to tab `uid` (can print wrong tab), offline default printer aborts instead of using fallback paper, 0-page PDF spins forever, repeated `Ctrl+Shift+P` spawns concurrent browsers, temp PDF lacks RAII drop cleanup, and all HiDPI page textures stay resident simultaneously.
- **M12. `folder.rs`, `note_links.rs`, `spelling.rs`, `disk.rs` & `install_ui.rs` concurrency/I/O bugs**:
  - [`folder.rs`](file:///C:/Projects/rust/markcraft/src/app/folder.rs#L116-L241), [`folder.rs`](file:///C:/Projects/rust/markcraft/src/app/folder.rs#L490-L563): Stale cross-folder search results, mislabeled query after debounce, uncancelled search thread on `close_folder`, missing debounce `request_repaint_after`, TOCTOU + dangling-symlink write in `NewFile`, case-sensitive/non-normalized path matching on rename/delete/search.
  - [`note_links.rs`](file:///C:/Projects/rust/markcraft/src/app/note_links.rs#L218-L258), [`note_links.rs`](file:///C:/Projects/rust/markcraft/src/app/note_links.rs#L313-L414): `update_links_after_move` runs synchronously on UI thread without size cap and overwrites write errors with a success toast; clicking a stale backlink clears error toast and jumps cursor in current doc; `find_backlinks` reads full file before 8 MiB check; cache key ignores external edits/renames.
  - [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L126-L197), [`spelling.rs`](file:///C:/Projects/rust/markcraft/src/app/spelling.rs#L531-L541): Sync UI-thread `.oxt` install, stale in-flight suggestions after language reload, per-frame OS locale lookup & ~90-entry catalog sort.
  - [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L47), [`disk.rs`](file:///C:/Projects/rust/markcraft/src/app/disk.rs#L209-L210): `write_file` reads entire prior file on every save even when history already exists; stamp mismatch causes 20 Hz repaint spin; sync UI-thread PNG encoding / `trash::delete`.
  - [`install_ui.rs`](file:///C:/Projects/rust/markcraft/src/app/install_ui.rs#L50-L82): `open_default_apps_settings()` error falsely displays `"Installation failed"` after install succeeded; install runs synchronously on UI thread.

### Export, Printing, Dictionaries, Spelling & Images
- **M13. `pdf::html_to_pdf` truncated-PDF race & orphaned/zombie browser processes** ([`pdf.rs`](file:///C:/Projects/rust/markcraft/src/pdf.rs#L159-L201)): Accepts any non-empty PDF unchanged for 500 ms without checking `%PDF-`/`%%EOF` or process exit, and drops `child` without killing/reaping after 5s timeout (leaking zombies on Unix and profile dirs on Windows).
- **M14. `dictionaries.rs` supply-chain, parsing & atomicity bugs** ([`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L9), [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L152-L239), [`dictionaries.rs`](file:///C:/Projects/rust/markcraft/src/dictionaries.rs#L296-L388)): Downloads from mutable `master` without SHA-256 checksums or `.https_only(true)`; `skip_aff_line` searches forward from index 0 (OOB panic if header is after removed line; decrements wrong group header); `encoding_of` fails on `SET` lines with `#` comments; `write_atomic` collides `.aff`/`.dic` on shared `code.tmp`; partial install/remove leaves orphaned `.aff`/`.dic`; `for_locale` breaks on hyphenated codes (`sr-Latn`).
- **M15. `spell.rs` breaks on combining marks & split entities/escapes** ([`spell.rs`](file:///C:/Projects/rust/markcraft/src/spell.rs#L184-L246)): `char::is_alphanumeric()` excludes Unicode combining marks (`Mn`/`Mc`/`Me`), breaking spellcheck for Indic/Arabic/Hebrew/Vietnamese catalog languages and NFD Latin text; HTML entities (`caf&eacute;`) and escapes (`don\'t`) fragment words across `Event::Text` events.
- **M16. `odt.rs` content & ODF 1.3 schema bugs** ([`odt.rs`](file:///C:/Projects/rust/markcraft/src/odt.rs#L83-L95), [`odt.rs`](file:///C:/Projects/rust/markcraft/src/odt.rs#L206-L541)): Multi-line HTML comments (`<!--\nsecret\n-->`) and `<script>`/`<style>` bodies leak into visible body paragraphs; `style: u8` bitmask clobbers nested inline styles; nested footnote definitions drop the outer footnote; nested images / `SoftBreak` in alt text break; 0-dimension images emit `0.000cm`, tall images aren't height-clamped, repeated footnote refs duplicate `draw:name`/`table:name`, and CRLF code blocks retain `\r`.
- **M17. `images.rs` 0-byte orphan file, wrong fallback link & sanitization edge cases** ([`images.rs`](file:///C:/Projects/rust/markcraft/src/images.rs#L21-L100)): `RgbaImage::from_raw(0, 0, vec![])` returns `Some` and leaves a 0-byte `.png` before failing; `add_file` fallback ignores deduplicated `dest` filename; `tidy_file_name` can produce `".png"` and leaves `ext` unsanitized; `unique_path` has a TOCTOU race; `markdown_image` mishandles trailing `\` and `\n`/`\r`.

### Platform, Persistence, IPC & Core Utilities
- **M18. Non-absolutized CLI paths break `base_url_for` (`"file:////"`), `reveal()`, and session reopen** ([`main.rs`](file:///C:/Projects/rust/markcraft/src/main.rs#L59-L68), [`platform/native.rs`](file:///C:/Projects/rust/markcraft/src/platform/native.rs#L95-L138), [`platform/mod.rs`](file:///C:/Projects/rust/markcraft/src/platform/mod.rs#L68-L83)): `dotmdpad notes.md` stores relative paths, producing `"file:////"` (also broken for `"/"`, UNC, and `\\?\`); Windows `reveal()` breaks on relative/slash/`\\?\` paths and allows `explorer.exe` quote-breakout injection; Linux `reveal()` fails on single-component relative paths and opens parent when given a directory.
- **M19. Unpaired `CoInitializeEx` COM refcount leak in `install::create_shortcut`** ([`install.rs`](file:///C:/Projects/rust/markcraft/src/install.rs#L268-L287)): Ignores `HRESULT` and never calls `CoUninitialize()`.
- **M20. Single-instance IPC thread leak, focus-transfer race, shutdown race & `\n` path splitting** ([`single_instance.rs`](file:///C:/Projects/rust/markcraft/src/single_instance.rs#L31-L108), [`main.rs`](file:///C:/Projects/rust/markcraft/src/main.rs#L73-L77)): `Primary::listen` leaks an infinite 150ms polling thread that steals messages after `Drop`; `allow_focus_transfer()` uses `ASFW_ANY` and runs *after* publishing the inbox file; Unix filenames containing `\n` split into multiple opened paths.
- **M21. Recovery header injection, leaked corrupt files & Unix world-readable private data** ([`recovery.rs`](file:///C:/Projects/rust/markcraft/src/recovery.rs#L28-L46), [`recovery.rs`](file:///C:/Projects/rust/markcraft/src/recovery.rs#L98-L110), [`history.rs`](file:///C:/Projects/rust/markcraft/src/history.rs#L125-L136)): `\n` in Unix filenames breaks `Snapshot` framing; corrupt `.txt`/`.tmp` files are never cleaned up; `history/`, `recovery/`, and `inbox/` use default umask (`0755`/`0644`) on multi-user Unix.
- **M22. `history.rs` unchecked 64-bit FNV-1a collisions, large-timestamp panic & same-ms ordering/overwrite** ([`history.rs`](file:///C:/Projects/rust/markcraft/src/history.rs#L73-L170)).
- **M23. `percent_decode` accepts `%+a`; filename sanitizers allow Windows reserved names & control chars** ([`platform/mod.rs`](file:///C:/Projects/rust/markcraft/src/platform/mod.rs#L45-L93), [`workspace.rs`](file:///C:/Projects/rust/markcraft/src/workspace.rs#L306-L315)): `u8::from_str_radix("+a", 16)` parses `Ok(0x0A)` (corrupting `"100%+a.png"`); `sanitize_file_stem` and `valid_name` allow `CON`/`NUL`/`COM1`, trailing dots/spaces, and ASCII control chars.
- **M24. Fuzzy scoring breaks on Windows `\` paths & penalizes non-ASCII UTF-8 bytes** ([`workspace.rs`](file:///C:/Projects/rust/markcraft/src/workspace.rs#L144-L170)).
- **M25. Web Blob URL / Closure leaks & persistent hidden print `<iframe>`; unvalidated `Settings.editor_font_size` (`NaN`) & silent `localStorage` quota loss** ([`platform/web.rs`](file:///C:/Projects/rust/markcraft/src/platform/web.rs#L56-L104), [`settings.rs`](file:///C:/Projects/rust/markcraft/src/settings.rs#L92-L171)).
- **M26. Remaining Markdown/HTML/editing/highlight/document/preview_map bugs**:
  - [`autoformat.rs`](file:///C:/Projects/rust/markcraft/src/autoformat.rs#L169-L214): `fence_of` ignores `indent < 4` & backticks in info strings (inline ```` ```code``` ```` opens an unclosed fence); `is_rule_line("~~~")` is shadowed by fence detection; em-dash attributions (`— Einstein`) and negative numbers (`–5`) become bullets.
  - [`html_to_md.rs`](file:///C:/Projects/rust/markcraft/src/html_to_md.rs#L79-L136), [`html_to_md.rs`](file:///C:/Projects/rust/markcraft/src/html_to_md.rs#L519-L697): `list_item` steals checkboxes from nested lists; `heading` strips all leading `\`; `<br>` inside `<b>` emits broken `**line\\\n**`; `css()` ignores `!important`, picks first instead of last declaration, never resets `text-decoration: none`, and only checks first `font-family`; `tidy()` mutates blank lines/trailing spaces inside fenced code; O(N²) `has_block_descendant` & `is_code_editor`.
  - [`editing.rs`](file:///C:/Projects/rust/markcraft/src/editing.rs#L53-L86), [`editing.rs`](file:///C:/Projects/rust/markcraft/src/editing.rs#L454-L461): `toggle_wrap` mixes byte length with char counts for non-ASCII `pub fn` callers; `insert_code_block` breaks when selection contains ```` ``` ````.
  - [`links.rs`](file:///C:/Projects/rust/markcraft/src/links.rs#L80-L216): `#`/`?` in filenames break `link_to`↔`resolve`; `retarget` leaves spaces unencoded in fragments; `resolve("<a#b>")` leaves `<`; `title_of` misreads `#hashtag`, truncates `# C#`, and picks code-block comments.
  - [`highlight.rs`](file:///C:/Projects/rust/markcraft/src/highlight.rs#L118-L307): O(L²) worst-case line scanning on unclosed `[`/`(`/ `<`; tab indentation counted as 1 byte instead of 4 columns; backtick run-length mismatch; ASCII-only `_` checks (`æ_ø_å`).
  - [`find.rs`](file:///C:/Projects/rust/markcraft/src/find.rs#L19-L43): `replace_range` panics on inverted ranges; `find_all` allocates full `Vec<char>` per call (including per-line in workspace search).
  - [`document.rs`](file:///C:/Projects/rust/markcraft/src/document.rs#L68-L139): Lone `\r` unnormalized; `contents_for_saving` can produce `\r\r\n` if `\r\n` exists; `stem()` returns `""` for dotfiles.
  - [`preview_map.rs`](file:///C:/Projects/rust/markcraft/src/preview_map.rs#L21-L43): Cross-block footnote definitions are not collected alongside link definitions.

---

## Low Severity, Architecture, Hygiene & Testing

### Architectural Observation: `DotMdPadApp` God Struct & `park()`/`unpark()` Invariant
[`DotMdPadApp`](file:///C:/Projects/rust/markcraft/src/app.rs#L230-L310) holds 47 fields across 12 subsystems and maintains a manual `park()`/`unpark()` invariant where `self.tabs[self.active]` stores a dummy placeholder while the live document lives on `DotMdPadApp`. This indirection is the structural root cause of multiple bugs found above (`load()` missing cache resets, `with_tab` re-entrancy corruption, single-entry `highlight_cache`/`spelling` thrashing, and leaked `scroll_to_cursor`). Moving per-tab state directly into `tabs::Tab` and borrowing `&self.tabs[self.active]` / `&mut self.tabs[self.active]` would eliminate the entire class of bugs.

### Minor Bugs & Polish
- [`export.rs`](file:///C:/Projects/rust/markcraft/src/export.rs#L60-L127): `is_relative_url` misclassifies Windows drive paths (`C:/img.png`) and non-alphabetic schemes (`10:30.png`); `inline_styles` styles `<pre><code>` like inline code and can duplicate `style=` attributes.
- [`winprint.rs`](file:///C:/Projects/rust/markcraft/src/winprint.rs#L292-L426): `place()` lacks `> 0.0` guard and `.min(1.0)`; `render_png()` ignores `LoadAsync` return length and can over-allocate on huge streams; `print_pdf()` uses `to_string_lossy` on output path; calls `GetPage` twice per page.
- [`pdf.rs`](file:///C:/Projects/rust/markcraft/src/pdf.rs#L79-L142): `file_url` mishandles UNC/`\\?\` paths and non-UTF-8 Unix paths; `find_browser` doesn't check execute permission on Unix.
- [`spell.rs`](file:///C:/Projects/rust/markcraft/src/spell.rs#L40-L152): Built-in `en_US` shadows downloaded `en_GB`; `allowed` doesn't normalize `'’'` → `"'"`; `memo` grows unbounded; per-chunk `Vec` allocations.
- [`odt.rs`](file:///C:/Projects/rust/markcraft/src/odt.rs#L73): `escape_preserving_spaces` allocates two `String`s per character.
- [`workspace.rs`](file:///C:/Projects/rust/markcraft/src/workspace.rs#L44-L287): Double `read_dir` in `scan_dir`, off-by-one `truncated`, inverted-`Hit` panic in `excerpt`, non-deterministic `natural_cmp` tie-breaking, `search` symlink/FIFO TOCTOU.
- [`install.rs`](file:///C:/Projects/rust/markcraft/src/install.rs#L170-L216): Missing `,0` icon index breaks paths with commas; non-atomic `fs::copy`; `main.rs` lacks `--` end-of-options and drops WASM startup errors if `#loading` is absent.
- [`tabs.rs`](file:///C:/Projects/rust/markcraft/src/app/tabs.rs#L275-L338): `TabCommand` stores positional `usize` before `move_tab` mutates `self.tabs`; `note_links::insert_link` lacks `cursor < picker.start` guard; `disk::pending_image` retained after toast expiry; `app.rs` duplicate `#[cfg]` on `SC_GO_TO_FILE` (lines 84–85), dead tooltip on line 1903, `sync_scroll` `skip_detect` dropping alternate scroll frames.
- **Repository Hygiene:** [`.gitignore`](file:///C:/Projects/rust/markcraft/.gitignore) only ignores `/target` and `/dist` — `.idea/` (including `workspace.xml`) and generated root artifacts (`README.pdf`, `README.odt`) are untracked/unignored.

### Test Suite Issues & High-Value Gaps
1. **Temp-dir leak on Windows in [`flows.rs`](file:///C:/Projects/rust/markcraft/src/app/flows.rs#L21-L28):** `Harness::drop` runs `remove_dir_all(&self.dir)` *before* `self.app` drops its locked recovery file handle, silently failing and leaking temp dirs on every run. Call `self.app.disk.finish();` first.
2. **Real HKCU writes in [`install.rs`](file:///C:/Projects/rust/markcraft/src/install.rs#L320):** Unit test mutates the live Windows Registry (fails in restricted/sandboxed environments).
3. **Minor test bugs:** [`flows.rs:762`](file:///C:/Projects/rust/markcraft/src/app/flows.rs#L762) slices `&str` with a char range; [`flows.rs:1111`](file:///C:/Projects/rust/markcraft/src/app/flows.rs#L1111) uses hardcoded pixel coordinates; [`ui_symbols_have_glyphs`](file:///C:/Projects/rust/markcraft/src/app.rs#L2924-L2952) omits `app/pair.rs` and `app/note_links.rs` and mishandles escaped quotes / `\u{...}`.
4. **Priority coverage gaps:** Crash recovery with `auto_save = true`; `load()` cache invalidation; modal shortcut isolation + `quit_discarded`; preview task-list checkboxes with tabs & link defs; `Ctrl+Shift+V` & programmatic undo/redo; `links::normalize`/`inside`/`address_range` edge cases; HTML sanitization/CSP tests; dictionary zip-slip & zip-bomb tests.

---

## Strong Engineering Practices Observed

- **Minimal, disciplined `unsafe` surface:** Outside of necessary Win32/WinRT FFI (`winprint.rs`, `install.rs`, `single_instance.rs`), the entire ~17.5k LOC codebase is 100% safe Rust, with explicit `// SAFETY:` comments, `!Send + !Sync` GDI `Printer` RAII wrapper, and `Vec<u64>` alignment for `DEVMODEW`.
- **Clean native/WASM portability:** Single codebase passes `cargo clippy -D warnings` cleanly on both native desktop and `wasm32-unknown-unknown`, with pure-Rust ODT generation, `sandbox="allow-scripts allow-modals"` (without `allow-same-origin`) on Web print iframes, and well-isolated platform layers.
- **High-quality test infrastructure:** 240 tests including property-style idempotency/word-preservation tests in `autoformat/tests.rs`, `quick_xml` ODT schema checks, and a deterministic headless frame-by-frame `eframe` integration harness in `app/flows.rs`.
- **Thoughtful core invariants:** `find::fold` avoids Unicode length-change slicing bugs; `preview_map::LineCounter` avoids O(N²) line counting; `autoformat` compiles all regexes once via `LazyLock`; `Document` tracks dirty state cleanly via `saved_text`; `single_instance.rs` avoids Unix lock-unlink races; `Settings` maintains backward compatibility via `#[serde(default)]`.
