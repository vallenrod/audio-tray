# Audio Tray

A small Windows tray app for switching the default audio output. One
self-contained exe (about 300 KB), no installer, no background polling.

- Click the tray icon and pick a device.
- **Shortcuts...** sets a global shortcut per device, plus one that cycles
  through devices. Untick *Include in cycle* to leave a device out.
  Function and media keys work alone; other keys need Ctrl, Alt or Win.
- **Also switch device for calls** controls whether the default
  *communications* device moves too.
- **Show banner on switch** pops up the device name whenever the output changes,
  including when Windows or another program changes it.
- **Start with Windows** adds the exe's current location to your startup
  programs, so put the file where you want to keep it first.

Windows 11 hides new tray icons behind the `^` arrow; drag it out to pin it.
Running the exe a second time opens the shortcuts window.

## Download

Get `audio-tray-windows.zip` from the
[latest release](https://github.com/vallenrod/audio-tray/releases/latest) and
extract it. The exe is unsigned, so SmartScreen may warn on first run: choose
*More info*, then *Run anyway*.

## Build

On Windows, with [Rust](https://rustup.rs) and the Visual Studio C++ build tools:

    cargo build --release

From Linux, with `gcc-mingw-w64-x86-64` installed:

    rustup target add x86_64-pc-windows-gnu
    cargo build --release --target x86_64-pc-windows-gnu

To publish a release, set `version` in `Cargo.toml`, commit, then push a matching
tag such as `v0.2.0`, or create it on GitHub under *Releases > Draft a new
release*. GitHub Actions builds the exe and attaches it a few minutes later.

## Notes

Settings live in the registry under `HKCU\Software\AudioTray`. To uninstall,
untick *Start with Windows*, exit, then delete the exe and that key.

Windows has no public API for changing the default device. Like
[BetterTrumpet](https://github.com/xammen/BetterTrumpet) and EarTrumpet, this
uses the undocumented `IPolicyConfig` COM interface. Following BetterTrumpet, it
also reads the default back after switching, to catch requests Windows ignores,
and treats the console role as "the" default. No code was copied.
