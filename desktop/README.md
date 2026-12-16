# Kikura desktop & mobile (Tauri v2)

The same React UI (`../app`) is wrapped by a Tauri v2 shell that links the
`kikura-core` Rust crate, so the app can later run ingest + Savant analysis
locally. Config lives in `src-tauri/`.

## Desktop (Linux / Windows / macOS)

Prerequisites: Rust (stable), Node 20+, pnpm.

```bash
pnpm --dir ../app install
pnpm --dir ../app build
cargo install tauri-cli --version "^2"   # or: pnpm add -D @tauri-apps/cli
cd src-tauri
cargo tauri dev      # dev window
cargo tauri build    # installer (.deb/.AppImage, .msi, .dmg)
```

On Windows the usual Tauri deps apply (Visual Studio C++ build tools + WebView2,
both preinstalled on Windows 11).

## Android

Prerequisites: Android Studio (SDK + NDK), Rust targets, JDK 17+.

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
pnpm --dir ../app build
cd src-tauri
cargo tauri android init
cargo tauri android dev
cargo tauri android build --apk
```

The APK bundles `app/dist` (relative asset paths, `base: "./"` in Vite) and
reads the precomputed `showcase.json` from the bundle, so it works offline.

## Why the UI is local-first

Media platforms bot-block datacenter IPs. Running the app on the user's own
device means YouTube / podcast ingest uses a residential IP, while the hosted
web showcase is a real SubQ Savant run baked into `showcase.json`.
