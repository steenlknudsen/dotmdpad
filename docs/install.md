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

1. If building from source, install the Visual Studio Build Tools with the
   **Desktop development with C++** workload and a Windows SDK. Then build
   dotMDpad in PowerShell:

   ```powershell
   cargo +stable build --release --locked
   ```

   The build produces `target\release\dotmdpad.exe`. If you already have a
   downloaded `dotmdpad.exe`, skip the build.

2. Open `dotmdpad.exe` as your normal user. Choose **Help → Install on This PC…**
   (open the **☰** menu first in Compact mode). You can also install from
   PowerShell, using the path to your copy:

   ```powershell
   .\target\release\dotmdpad.exe --install
   ```

3. Start **dotMDpad** from the Start menu. No administrator rights are needed.
   The installer copies the app to `%LOCALAPPDATA%\Programs\dotMDpad` and adds
   dotMDpad to **Open with** for Markdown files. If another app already opens
   `.md` files, use **Settings → Apps → Default apps** to switch.

You can run `dotmdpad.exe` without installing it. To update an installation,
close the installed app and run `--install` from the newer executable. To
remove it, choose **dotMDpad → Uninstall** in **Settings → Apps → Installed apps**.
Uninstalling leaves your documents, settings, and version history intact.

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
