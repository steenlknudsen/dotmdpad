# Install dotMDpad

These instructions are for the desktop app on Windows, Linux, and macOS. If a
binary for your system and processor is available on the
[GitHub Releases page](https://github.com/steenlknudsen/dotmdpad/releases), you
can use it without installing Rust. Otherwise, build from source as described below.

## Get the source

Install [Git](https://git-scm.com/downloads) and [Rust](https://rustup.rs/).
dotMDpad requires **Rust 1.95 or newer**. For the v1.0 source:

```sh
git clone --branch v1.0 https://github.com/steenlknudsen/dotmdpad.git
cd dotmdpad
rustup update stable
```

If you already have the source, run the build or install commands from the
directory containing `Cargo.toml`.

## Windows

If [GitHub Releases](https://github.com/steenlknudsen/dotmdpad/releases) offers
`dotmdpad-setup.exe` for your processor, download it, double-click it, and
confirm the installation. Then start **dotMDpad** from the Start menu.

Setup installs for your account without administrator rights. It copies the
app to `%LOCALAPPDATA%\Programs\dotMDpad` and adds it to **Open with** for
Markdown files. If another app already opens `.md` files, use
**Settings → Apps → Default apps** to switch.

To update, close the installed app and run the newer setup. To remove it,
choose **dotMDpad → Uninstall** in **Settings → Apps → Installed apps**.
Uninstalling leaves your documents, settings, and version history intact.

### Build the setup EXE

Install the Visual Studio Build Tools with the **Desktop development with C++**
workload and a Windows SDK. With a native Rust MSVC toolchain, run this from
the repository in PowerShell:

```powershell
.\packaging\windows\build.ps1
```

The script prints the path to `dotmdpad-setup.exe`, for example
`target\x86_64-pc-windows-msvc\release\installer\dotmdpad-setup.exe`. The
setup EXE bundles the app, so you only need to distribute that one file.

### Use the portable EXE

You can run `dotmdpad.exe` without installing it. To build just the portable
EXE, run `cargo +stable build --release --locked`; the default output is
`target\release\dotmdpad.exe`.

The portable EXE can also install or update itself. Choose
**Help → Install on This PC…** (open the **☰** menu first in Compact mode) or run
`dotmdpad.exe --install` using the path to your copy.

## Linux

Use a graphical desktop session. If building from source, install your
distribution's development tools and windowing libraries. For Debian or Ubuntu:

```sh
sudo apt update
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev \
  libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

The file picker uses the XDG desktop portal. If it does not open, check that
`xdg-desktop-portal` and the portal backend for your desktop are installed and running.

From the source directory, install the executable for your user:

```sh
cargo +stable install --path . --locked
dotmdpad
```

If you downloaded a Linux binary instead, make it executable (`chmod +x dotmdpad`)
and run it with `./dotmdpad` from its directory. No system-wide installation is required.

## macOS

If building from source, install Apple's Command Line Tools from Terminal
(skip this if they are already installed):

```sh
xcode-select --install
```

From the source directory, install and launch dotMDpad:

```sh
cargo +stable install --path . --locked
dotmdpad
```

The source install builds a native executable, not a Finder `.app` bundle.
Launch it from Terminal, or open a file directly with `dotmdpad ~/Documents/notes.md`.
If you downloaded a standalone macOS binary, use the build for your processor
(Apple silicon or Intel) and run it from Terminal.

## Updating or removing a Cargo install on Linux or macOS

On Linux and macOS, Cargo installs the executable in `~/.cargo/bin` by default.
If `dotmdpad` is not found, try `~/.cargo/bin/dotmdpad` or add `~/.cargo/bin` to
your shell's `PATH`.

To update, run `cargo +stable install --path . --locked --force` from the newer
source checkout. To remove an app installed this way, run `cargo uninstall dotmdpad`.
For a standalone executable, remove the executable you downloaded.
