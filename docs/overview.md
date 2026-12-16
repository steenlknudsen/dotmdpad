# dotMDpad overview

dotMDpad is a Markdown editor and viewer for Windows, Linux, macOS, and the browser. It
keeps documents as ordinary Markdown files rather than importing them into a database.
You can edit the source, read the rendered document, or see both side by side. The
[README](README.md) has the full feature list, shortcuts, and platform setup instructions.

## What it does

- **Write and preview.** Open multiple tabs, follow the outline, find and replace text,
  and use the formatting toolbar or shortcuts. The live preview renders GitHub-flavored
  Markdown, including tables, task lists, code blocks, and images.
- **Work with a folder of notes.** On desktop, browse and search files, insert ordinary
  relative Markdown links with `[[`, and see which notes link to the current document.
  Renaming a note in the sidebar can update links to it throughout the folder.
- **Keep work safe.** The desktop app offers autosave, conflict handling for files changed
  by another program, crash recovery for unsaved drafts, and version history for saved files.
- **Share the result.** Export to HTML, PDF, or OpenDocument Text (`.odt`), or print.
  The desktop app also converts rich clipboard HTML into editable Markdown.

The desktop starts in **Compact mode** by default. It folds the menu bar into the toolbar
and replaces the native title bar with toolbar window controls. Turn off **Compact mode**
under **View** to restore the classic menu and title bar.

## How it works

**One Rust application, two environments.** [The entry point](src/main.rs) starts
[the same application](src/app.rs) in an `eframe` desktop window or as WebAssembly
in a browser canvas. `egui` draws the interface. [Platform adapters](src/platform/mod.rs)
handle file dialogs, downloads, and printing where the environments
differ. Desktop tabs open real files; the browser reads selected or dropped files, saves
by downloading, and keeps drafts in browser storage.

**Markdown is the source of truth.** The [document model](src/document.rs) holds the text,
its last saved version, and a revision counter used to invalidate caches. Files are decoded
and line endings are normalized for editing. [Tabs](src/app/tabs.rs) keep their own editor
state. The preview renders the same text with `egui_commonmark`; [the preview map](src/preview_map.rs)
tracks Markdown blocks and their source lines so the two panes can scroll together and a double-click
in the preview can jump back to the editor. Cached block heights let the preview skip drawing
blocks far outside the viewport.

**Desktop writes are checked.** [The disk layer](src/app/disk.rs) compares file identity,
text, and line endings before saving an open file. It reloads outside changes when there are
no local edits and asks which version to keep when there is a conflict. It prefers writing
a temporary sibling and replacing the original atomically. When an in-place write is needed,
for example to preserve hard links, it first saves a durable copy of the original bytes.
[Crash recovery](src/recovery.rs) separately snapshots unsaved drafts, while
[version history](src/history.rs) stores earlier versions for comparison and restoration.

**Folder jobs run off the UI thread.** [The folder controller](src/app/folder.rs) starts
background scans and debounced search jobs using [workspace helpers](src/workspace.rs).
Search can include unsaved text from open tabs and ignores results that no longer match
the current folder, query, or case setting.

**Export does not capture the preview.** [The HTML exporter](src/export.rs) uses
`pulldown-cmark` to produce styled HTML. [Desktop PDF export](src/pdf.rs) renders that
HTML in an installed Chromium-based browser; the web app uses the browser's print dialog.
[The ODT exporter](src/odt.rs) writes a ZIP package containing OpenDocument XML directly.

## Run from source

With Rust 1.95 or newer:

```sh
cargo run --release -- notes.md
cargo test
```

For the browser build, install the `wasm32-unknown-unknown` Rust target and Trunk, then run
`trunk serve --release`. See [Building and running](README.md#building-and-running)
for the full setup. [App-level tests](src/app/flows.rs) exercise the real application frame
by frame without opening a native window.
