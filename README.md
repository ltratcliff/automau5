# Automau5

Keeps your computer awake, or moves the mouse, clicks or presses keys for you on a timer. It runs on macOS, Windows and Linux, as a desktop app or as a command-line tool called `am`.

Website: [automau5.com](https://automau5.com) · [Privacy policy](https://automau5.com/privacy.html)

There are no packaged releases yet, so you install it by building it from source.

- [macOS](#macos)
- [Windows](#windows)
- [Linux](#linux)
- [Command-line tool only](#command-line-tool-only)
- [Updating](#updating)

## What you need

On every system:

- [Git](https://git-scm.com/downloads)
- [Rust](https://rustup.rs) (latest stable)
- [Node.js](https://nodejs.org) 22.12 or newer

The first build downloads and compiles everything, so expect it to take several minutes.

## macOS

1. Install Apple's command-line tools, if you don't have them:

   ```sh
   xcode-select --install
   ```

2. Build the app and copy it to Applications:

   ```sh
   git clone https://github.com/ltratcliff/automau5.git
   cd automau5/app
   npm ci
   npx tauri build --bundles app
   cp -R ../target/release/bundle/macos/Automau5.app /Applications/
   ```

3. Open **Automau5** from Applications.

**Permission:** Move, Click and Type need Accessibility access. macOS asks the first time you press Start; turn on Automau5 in **System Settings → Privacy & Security → Accessibility**. Keep awake needs no permission.

**To uninstall:** turn off **Launch at Login** in the menu bar menu, quit the app, then delete it from Applications.

## Windows

1. Install the [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) and select **Desktop development with C++**.

2. Windows 11 already includes WebView2. On Windows 10, install the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) if it's missing.

3. Build the installer in PowerShell:

   ```powershell
   git clone https://github.com/ltratcliff/automau5.git
   cd automau5\app
   npm ci
   npx tauri build --bundles nsis
   ```

4. Run the installer it created in `automau5\target\release\bundle\nsis` (its name ends in `-setup.exe`):

   ```powershell
   explorer ..\target\release\bundle\nsis
   ```

The installer isn't signed, so Windows SmartScreen may warn you if you copy it to another PC. Choose **More info → Run anyway**.

**To uninstall:** turn off **Launch at Login** in the tray menu, then remove Automau5 in **Settings → Apps → Installed apps**.

## Linux

### 1. Install the system libraries

**Debian and Ubuntu** (Debian 12, Ubuntu 22.04 or newer):

```sh
sudo apt update
sudo apt install build-essential curl file libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxkbcommon-dev libssl-dev
```

**Fedora:**

```sh
sudo dnf install webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel libxkbcommon-devel openssl-devel curl file
sudo dnf group install "c-development"
```

**Arch:**

```sh
sudo pacman -S --needed webkit2gtk-4.1 base-devel curl file libappindicator-gtk3 librsvg libxkbcommon openssl
```

**NixOS:** run `nix-shell` in the repo root, which provides the libraries and Node.js.

### 2. Get the code

```sh
git clone https://github.com/ltratcliff/automau5.git
cd automau5/app
npm ci
```

### 3. Build and install

**Debian and Ubuntu:**

```sh
npx tauri build --bundles deb
sudo apt install ../target/release/bundle/deb/*.deb
```

**Fedora:**

```sh
npx tauri build --bundles rpm
sudo dnf install ../target/release/bundle/rpm/*.rpm
```

**Arch and others:** build the program on its own and put it on your `PATH`:

```sh
npx tauri build --no-bundle
install -Dm755 ../target/release/automau5-app ~/.local/bin/automau5-app
```

Then open **Automau5** from your app menu, or run `automau5-app`.

### Good to know on Linux

- **Keep awake** uses `systemd-inhibit`, so it needs systemd.
- **Wayland:** Move, Click and Type need a compositor that allows virtual input, such as Hyprland, Sway or KDE. If they do nothing on yours, log in to an X11 session instead. The Shift+Esc stop shortcut may not work in every Wayland window; you can always stop from the app or its tray menu.
- **GNOME** only shows tray icons with the [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/).

**To uninstall:** turn off **Launch at Login** in the tray menu, then run `sudo apt remove automau5` or `sudo dnf remove automau5`, or delete `~/.local/bin/automau5-app`.

## Command-line tool only

`am` doesn't need Node.js. On Linux it needs only a C compiler and the `libxkbcommon` development package from the lists above.

```sh
cargo install --git https://github.com/ltratcliff/automau5 automau5
```

Examples:

```sh
am keep-awake --forever              # stay awake until Ctrl+C
am move --interval 30 --count 10     # nudge the mouse every 30 seconds, 10 times
am type -k tab -k enter -i 5         # press Tab, then Enter, and repeat, every 5 seconds
am --help                            # every option
```

On macOS, `move`, `click` and `type` need Accessibility access for the terminal you run `am` from.

To uninstall, run `cargo uninstall automau5`.

## Updating

Quit Automau5, then get the latest code and repeat the build and install commands for your system:

```sh
cd automau5
git pull
cd app
npm ci
```

On macOS, delete the old app from Applications before copying the new one. macOS treats each build as a new app, so if Move, Click or Type stop working, remove Automau5 from the Accessibility list and add it again.

## Development

See [`app/README.md`](app/README.md) for running the app in development, signed builds and store releases.

## License

[MIT](LICENSE.txt)
