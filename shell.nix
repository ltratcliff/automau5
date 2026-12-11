# Dev shell: `nix-shell`, then `cargo build` / `cd app && npm run tauri dev`.
# On macOS, Tauri uses the system WebKit and enigo uses the system frameworks,
# so only the Linux build needs the native libraries below.
{ pkgs ? import <nixpkgs> { } }:

pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    pkg-config
    nodejs
  ];

  buildInputs = pkgs.lib.optionals pkgs.stdenv.isLinux (with pkgs; [
    # enigo's Wayland backend (CLI and app)
    libxkbcommon
    # Tauri / WebKitGTK (app only)
    webkitgtk_4_1
    libsoup_3
    gtk3
    openssl
    librsvg
    # Tray icon (loaded at runtime, so it must be on the library path)
    libayatana-appindicator
  ]);

  LD_LIBRARY_PATH = pkgs.lib.optionalString pkgs.stdenv.isLinux
    (pkgs.lib.makeLibraryPath [ pkgs.libayatana-appindicator ]);
}
