# dotMDpad

A friendly, cross-platform **Markdown viewer and editor** written in Rust with
[egui](https://github.com/emilk/egui). One codebase runs natively on **Windows, Linux and macOS**
and in the **browser** via WebAssembly.

## Features

- **Tabs**: open several documents at once. Each tab keeps its own cursor, undo history and
  scroll position; `⏺` marks unsaved changes. Opening an already open file switches to its
  tab, and the files you had open come back the next time you start dotMDpad. Drag tabs to
  reorder them; middle-click closes one; right-click for *Close Others*, *Close Tabs to the
  Right*, *Close All*, *Copy Path*, *Show in Explorer* and *Reopen Closed Tab*
  (`Ctrl+Shift+T` reopens recently closed files, most recent first)
- **Edit, Split and Preview** views (`Ctrl+1` / `Ctrl+2` / `Ctrl+3`). Editor and preview scroll in
  step section by section (headings, paragraphs, lists and tables line up, even with images),
  and **double-clicking in the preview** puts the cursor on that line in the editor
- **Live preview**: GitHub-flavoured Markdown with tables, task lists, footnotes, strikethrough,
  syntax-highlighted code blocks and images (relative paths resolve next to the file)
- **Syntax highlighting in the editor**: headings, emphasis, links, lists, quotes and code
- **Formatting toolbar and shortcuts**: bold, italic, strikethrough, code, headings, lists,
  task lists, quotes, links, images, code blocks, tables, horizontal rules
- **Smart lists**: Enter continues a list or quote; Enter on an empty item ends it
- **✨ Auto-format** (`Ctrl+Shift+F`): turns raw text (notes, e-mails, text copied from
  documents or spreadsheets) into tidy Markdown, for the selection or the whole document.
  It recognises titles and numbered sections, bullet/numbered/lettered/checkbox lists with
  nesting, tab-separated or column-aligned tables, indented code, bare URLs and e-mail
  addresses, `Note:`-style labels and address-style line breaks. It never rewrites your words,
  and text that's already Markdown is left alone. **Pasted plain text is auto-formatted
  automatically** (turn off under *Edit → Auto-format pasted text*); the notification offers
  *Keep original* / *Undo auto-format*, and `Ctrl+Z` works too
- **Paste from web pages, Word and Google Docs** (desktop): copied content arrives as Markdown,
  keeping headings, bold/italic/strikethrough, links, images, lists (including Word's), task
  lists, quotes, code and tables; fonts and colours are dropped. Text copied from code editors
  stays plain. The notification offers *Paste as plain text*, and `Ctrl+Shift+V` always pastes
  plain text (turn it off under *Edit → Paste formatting from web pages and Word*)
- **Paste or drop images** (desktop): paste a screenshot with `Ctrl+V`, or drop image files on
  the window, and the image link is inserted at the cursor. Pasted images are saved as PNG in an
  `images/` folder next to the document; dropped images from elsewhere are copied there, and
  images already inside the document's folder are linked where they are
- **Auto-save and crash recovery** (desktop): changes are saved to the file shortly after you
  stop typing, for every tab. Auto-save is on by default; the *Auto-save* switch in the status
  bar (or *File → Auto-save*) turns it off. Unsaved work (including new documents that have no
  file yet) is kept safe either way and restored, in its tabs, after a crash or power cut
- **Notices outside changes** (desktop): if another program (an editor, `git pull`, a sync
  service) changes an open file, it's reloaded, or, if you have unsaved changes, you choose
  which version to keep. Auto-save never overwrites such changes, and never recreates a file
  that was moved or deleted elsewhere
- **Version history** (desktop, *File → Version History…*): earlier versions of each file are
  kept automatically (one per editing session, plus the file as it was before dotMDpad first
  saved it, and versions written by other programs). See what changed since any version, and
  restore it; the text before a restore is kept too. Up to 100 versions per file
- **One window** (desktop): opening another file while dotMDpad is running (double-click,
  *Open with*, command line) adds a tab to the open window. `--new-window` starts a separate one
- **Windows setup** (`dotmdpad-setup.exe` or *Help → Install on This PC…*):
  for the current user, without administrator rights: Start menu entry, `.md` files open with
  a double-click, and removal in *Settings → Apps*
- **Folder sidebar** (desktop, *File → Open Folder…*, `Alt+1`, or open/drop a folder): the
  Markdown and text files in a folder and its subfolders. Click to open; right-click for
  *New File*, *New Folder*, *Rename*, *Delete* (to the Recycle Bin), *Copy Path* and *Show in
  Explorer*. Renaming a file or folder keeps its open tabs pointing at it. The folder comes back
  the next time you start dotMDpad
- **Links between notes**: type `[[` in the editor and pick a note from the folder to insert a
  link to it (`[Its Title](relative/path.md)`, standard Markdown that works everywhere).
  Ctrl+click a link in the editor, or click it in the preview, to open the note in a tab. The
  sidebar's *Links* view lists the notes that link to the current one and the links in it
  (missing files in red). Renaming a note or folder in the sidebar updates the links to it in
  every note of the folder
- **Go to File** (`Ctrl+Shift+N`, as in JetBrains IDEs): type part of a name to open any file
  in the folder or a recent file
- **Find in Folder** (`Ctrl+Alt+F`): search every file in the folder; click a result to open the
  file with the match selected. Open files with unsaved changes are searched as they are
- **Spell check** (desktop): misspelled words get a red wavy underline; right-click one for
  suggestions, *Add to Dictionary* or *Ignore*. `F7` jumps to the next mistake, and the status
  bar counts them. English (US) and Danish are built in (English plus your system language by
  default; choose under *Edit → Spelling*). **More than 90 other languages** can be downloaded
  under *Edit → Spelling → More Languages…* (German, French, Swedish, Norwegian, Spanish,
  Polish, Greek, …), or installed from a LibreOffice dictionary extension (`.oxt`) or Hunspell
  `.dic`/`.aff` files. Code, links, URLs, file names and words like `HTML` or `camelCase` are
  skipped
- **Copy Formatted** (desktop, `Ctrl+Shift+C`): copies the selection, or the whole document,
  with its formatting, so headings, bold, lists, tables, links and code look right when pasted
  into Outlook, Teams or Word. Programs that only take plain text get the Markdown
- **Find & replace** with match highlighting and case sensitivity
- **Outline sidebar**: jump to any heading
- **Two documents at once**: right-click a tab and choose *Open to the Side* or *Open in New
  Window*, or drag a tab down into the left or right half of the window (or out of the window).
  Both get the full editor and preview; the one you are working in has a blue title, and a
  click switches. Picking another tab replaces the one you are working in. *View → Show One
  Document* goes back
- **Undock the editor or the preview**: drag its title bar (*EDITOR* / *PREVIEW*) away, or out
  of the window, and it opens in a window of its own where you let go, for example on a second
  screen, while the main window shows the other one. The 🗗 button and *View → Undock Preview* /
  *Undock Editor* do the same. Both stay in step as you type and scroll. To put it back, drag
  the undocked window's top bar onto the main window, click *Dock*, or close that window
- **Print** (`Ctrl+P`): on Windows, the standard Windows print dialog (printer, copies, pages)
  and the document goes straight to the printer, without opening a browser. Elsewhere, and
  with *File → Print via browser…*, a clean print-ready page opens with your browser's print
  dialog, which also offers **Save as PDF**
- **Print preview** (Windows, `Ctrl+Shift+P`): the pages exactly as they will print on your
  default printer's paper, with zoom, and a Print button
- **Export to PDF**: same look as the printed page, A4 or US Letter (*File → Export → Paper size*)
- **Export to OpenDocument Text (.odt)**: the open standard used by LibreOffice (and readable by
  Microsoft Word and Google Docs), with real headings, lists, checklists, tables, footnotes,
  code blocks and embedded images
- **Export to HTML** and **Copy as HTML**
- Tick task-list checkboxes directly in the preview
- Unsaved-changes questions, recent files, drag-and-drop to open, open files from the command line
- Light, dark and follow-system themes; adjustable editor font size and UI zoom. The editor and
  preview are rounded panes; symbols egui's fonts lack (arrows, maths) come from the system's
  symbol fonts
- **Compact mode** (on by default, like PyCharm's): tighter toolbars and spacing, with the menus
  folded into a ☰ button so the menu bar and toolbar share one row. Turn it off under
  *☰ → View → Compact mode* to get the classic menu bar back
- Preserves Windows (CRLF) line endings and reads UTF-8/UTF-16 files with a BOM

## Keyboard shortcuts

`Ctrl` is `⌘ Cmd` on macOS.

| Action                | Shortcut           |
| --------------------- | ------------------ |
| New / Open / Save     | `Ctrl+N` / `Ctrl+O` / `Ctrl+S` |
| Save As               | `Ctrl+Shift+S`     |
| New tab / Close tab   | `Ctrl+T` (or `Ctrl+N`) / `Ctrl+W` |
| Reopen closed tab     | `Ctrl+Shift+T`     |
| Next / previous tab   | `Ctrl+Tab` / `Ctrl+Shift+Tab` (or `Ctrl+PgDn` / `Ctrl+PgUp`) |
| Print                 | `Ctrl+P`           |
| Print preview (Windows) | `Ctrl+Shift+P`   |
| Paste image           | `Ctrl+V` (with an image on the clipboard) |
| Paste as plain text   | `Ctrl+Shift+V`     |
| Find / Replace        | `Ctrl+F` / `Ctrl+H` (`⌘⌥F` on macOS) |
| Find in Folder        | `Ctrl+Alt+F` (`⌘⌥⇧F` on macOS) |
| Go to File            | `Ctrl+Shift+N`     |
| Folder sidebar        | `Alt+1`            |
| Next spelling mistake | `F7`               |
| Copy Formatted        | `Ctrl+Shift+C`     |
| Bold / Italic / Code / Link | `Ctrl+B` / `Ctrl+I` / `Ctrl+E` / `Ctrl+K` |
| Auto-format text      | `Ctrl+Shift+F`     |
| Editor / Split / Preview | `Ctrl+1` / `Ctrl+2` / `Ctrl+3` |
| Toggle outline        | `Ctrl+Shift+O`     |
| Editor font larger / smaller | `Ctrl+Shift+Plus` / `Ctrl+Shift+Minus` |
| UI zoom               | `Ctrl+Plus` / `Ctrl+Minus` / `Ctrl+0` |
| Full screen           | `F11`              |

## Building and running

You need a recent stable Rust toolchain (1.95+): <https://rustup.rs>.

### Windows and macOS

```sh
cargo run --release                  # start with an empty document
cargo run --release -- notes.md      # open a file
cargo run --release -- ~/notes         # open a folder in the sidebar
```

The binary is `target/release/dotmdpad` (`dotmdpad.exe` on Windows). It is self-contained,
so you can copy it anywhere.

**Installing on Windows:** run `dotmdpad-setup.exe`, or install from the portable program
with *Help → Install on This PC…* or `dotmdpad.exe --install`. Setup copies the app to
`%LOCALAPPDATA%\Programs\dotMDpad`, adds a Start menu entry, registers for `.md` files (it
becomes the default where no other app has claimed them; otherwise choose it under
*Settings → Default apps*, which Windows requires you to confirm yourself) and appears in
*Settings → Apps* for uninstalling (or run `dotmdpad.exe --uninstall`). No administrator rights
are needed. Start dotMDpad normally rather than from an elevated program: Windows blocks
dragging files from Explorer into programs running as administrator.

To package the standalone setup EXE from source, run `.\packaging\windows\build.ps1`
in PowerShell. See the [installation guide](docs/install.md#build-the-setup-exe)
for prerequisites and the output path.

### Linux

Install the usual windowing/graphics development packages first, e.g. on Debian/Ubuntu:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
                 libxrandr-dev libxi-dev libgl1-mesa-dev
cargo run --release
```

File dialogs use the XDG desktop portal, which is available on all mainstream desktops
(GNOME, KDE, …). Printing opens the page in your default browser.

### How export works

| Format | Desktop | Web |
| ------ | ------- | --- |
| **PDF** | Rendered by an installed Chromium-based browser running invisibly in the background (Microsoft Edge ships with Windows; Chrome, Chromium, Edge or Brave on macOS/Linux). If none is found, the print dialog opens so you can choose *Save as PDF*. | Opens the print dialog; choose *Save as PDF*. |
| **ODT** | Built directly by dotMDpad. Images next to the document are embedded. | Built directly; downloaded. Images can't be read from disk in the browser, so their alt text is used. |
| **HTML** | Standalone page with styling; relative links and images keep working next to the `.md` file. | Downloaded. |

Remote images (`https://…`) are shown in PDF but not embedded in ODT; their alt text is used instead.

**Printing on Windows** works like PDF export: the page is laid out by the invisible browser for
exactly the paper chosen in the print dialog, then drawn by the PDF renderer built into Windows
and sent to the printer at up to 300 dpi. If no Chromium-based browser is installed, dotMDpad
falls back to printing via your default browser.

### Web

```sh
rustup update                # recent Trunk releases need the latest stable Rust
rustup target add wasm32-unknown-unknown
cargo install --locked trunk
trunk serve --release        # then open http://127.0.0.1:8080
trunk build --release        # static site in ./dist, host it anywhere
```

In the browser, **Open** uses the browser's file picker (or drag and drop), **Save** downloads
the `.md` file (use *File → Rename…* to choose its name), and your current document is kept in
the browser's local storage, so a page reload doesn't lose work. Printing uses the browser's own
print dialog.

## Development

```sh
cargo test                                         # unit tests
cargo test -- --ignored                            # also render a real PDF (needs Chrome/Edge) and,
                                                   # on Windows, print to "Microsoft Print to PDF"
cargo clippy --all-targets                         # lints
cargo check --target wasm32-unknown-unknown        # make sure the web build compiles
```

### Project layout

| Path                   | Purpose |
| ---------------------- | ------- |
| `src/main.rs`          | Native and web entry points |
| `src/app.rs`           | Application state, actions and the whole UI |
| `src/app/tabs.rs`      | Tabs: switching, opening and closing, the tab bar |
| `src/app/disk.rs`      | Images, crash recovery, auto-save and reloading outside changes (desktop) |
| `src/app/flows.rs`     | App-level tests: real app flows on real files, without a window |
| `src/app/print_preview.rs` | Print preview window (Windows) |
| `src/app/history_view.rs` | Version history window: compare and restore (desktop) |
| `src/app/install_ui.rs` | *Install on This PC* dialog (Windows) |
| `src/app/folder.rs`    | Folder sidebar, Go to File, Find in Folder (desktop) |
| `src/app/spelling.rs`  | Spell check in the editor: underlines, suggestions (desktop) |
| `src/app/undock.rs`    | The editor or preview in a window of its own |
| `src/app/pair.rs`      | Two documents at once: side by side or in a second window |
| `src/app/note_links.rs` | Links between notes: `[[` list, following links, Links view, renames |
| `src/links.rs`         | Finding, resolving, writing and fixing links between notes (desktop) |
| `src/preview_map.rs`   | The preview's blocks and where they are, for scrolling and jumping |
| `src/workspace.rs`     | Folder scanning, file-name matching and searching (desktop) |
| `src/spell.rs`         | Spell checking with Hunspell dictionaries (desktop) |
| `src/dictionaries.rs`  | Downloading and installing more spelling languages (desktop) |
| `src/html_to_md.rs`    | Pasted HTML (web pages, Word, Google Docs) → Markdown |
| `src/history.rs`       | Stored versions of each file (desktop) |
| `src/single_instance.rs` | One window: later launches hand their files to the running one |
| `src/install.rs`       | Per-user install/uninstall, file association, Start menu (Windows) |
| `src/images.rs`        | Storing pasted and dropped images next to the document |
| `src/recovery.rs`      | Crash-recovery copies of unsaved work |
| `src/editing.rs`       | Formatting commands and smart-list logic (pure, unit tested) |
| `src/find.rs`          | Find & replace |
| `src/autoformat.rs`    | Auto-format: raw text → Markdown (pure, unit tested) |
| `src/highlight.rs`     | Editor syntax highlighting |
| `src/outline.rs`       | Heading outline |
| `src/export.rs`        | Markdown → HTML for printing, export and *Copy Formatted* |
| `src/pdf.rs`           | PDF export via a headless Chromium-based browser (desktop) |
| `src/odt.rs`           | Markdown → OpenDocument Text (.odt) writer |
| `src/winprint.rs`      | Direct printing on Windows (print dialog, PDF rendering, GDI) |
| `src/document.rs`      | Document model, dirty tracking, text decoding |
| `src/settings.rs`      | Persisted preferences |
| `src/platform/`        | Native vs. web file dialogs, file IO and printing |
| `src/icon.rs`          | Procedurally drawn application icon |
| `index.html`           | Web page used by Trunk |
| `dictionaries/`        | Spelling dictionaries built into the program (see below) |

Settings are stored by eframe in the platform's app-data folder (for example
`%APPDATA%\dotmdpad` on Windows) and in local storage on the web. Crash-recovery copies of unsaved work
live in the `recovery` folder next to the settings and are removed once the work is saved or
deliberately discarded; earlier versions of files are in the `history` folder.

Words added to the spelling dictionary are stored with the settings; downloaded and installed
dictionaries are in the `dictionaries` folder next to them, converted to UTF-8.

### Spelling dictionaries

The Hunspell dictionaries in `dictionaries/` come from the
[LibreOffice dictionaries](https://github.com/LibreOffice/dictionaries) repository:

- `en_US`: from [SCOWL](http://wordlist.aspell.net), under its permissive licence
  (`README_en_US.txt`)
- `da_DK`: from [Stavekontrolden](https://www.stavekontrolden.dk), under GPL 2.0, LGPL 2.1 or
  MPL 1.1 (`README_da_DK.txt`). Three entries with a `/` inside a word (`"A/S"`, `"c/o"`,
  `"I/S"`) were removed because the dictionary reader can't parse them; dotMDpad doesn't
  check words containing `/` anyway

Other languages are downloaded on request from the same repository (see `CATALOG` in
`src/dictionaries.rs`); each dictionary has its own licence, linked from the *Spelling
Languages* window. Like Hunspell, dotMDpad skips the odd rule or word it can't read instead of
refusing the dictionary. Thai, Lao and Tibetan aren't offered (they don't separate words with
spaces), nor are Mongolian, Nepali and Spanish (Uruguay), whose files are inconsistent. To check
all offered dictionaries, put a copy of the repository's files in a folder and run
`DOTMDPAD_DICTIONARIES=folder cargo test --release every_catalog -- --ignored --nocapture`.

To build in another language, put its `.aff` and `.dic` files in `dictionaries/` and add it to
`LANGUAGES` in `src/spell.rs`.
