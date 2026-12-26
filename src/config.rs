//! Settings, stored under HKCU\Software\AudioTray.
//!
//! Values are read on demand, so there is no in-memory copy to keep in sync.

use crate::hotkey::Hotkey;
use windows_registry::{Key, CURRENT_USER};

const ROOT: &str = r"Software\AudioTray";
/// Value name = endpoint id, data = packed hotkey.
const HOTKEYS: &str = r"Software\AudioTray\Hotkeys";
/// Value name = endpoint id, present when the device is left out of cycling.
const SKIPPED: &str = r"Software\AudioTray\SkipInCycle";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP: &str = "AudioTray";

type Result<T> = windows_registry::Result<T>;

fn read(path: &str, name: &str) -> Option<u32> {
    CURRENT_USER.open(path).ok()?.get_u32(name).ok()
}

fn write(path: &str, name: &str, value: Option<u32>) -> Result<()> {
    let key: Key = CURRENT_USER.create(path)?;
    match value {
        Some(v) => key.set_u32(name, v),
        None if key.get_u32(name).is_ok() => key.remove_value(name),
        None => Ok(()),
    }
}

pub fn cycle_hotkey() -> Option<Hotkey> {
    read(ROOT, "CycleHotkey").and_then(Hotkey::unpack)
}

pub fn set_cycle_hotkey(hk: Option<Hotkey>) -> Result<()> {
    write(ROOT, "CycleHotkey", hk.map(Hotkey::pack))
}

pub fn device_hotkey(id: &str) -> Option<Hotkey> {
    read(HOTKEYS, id).and_then(Hotkey::unpack)
}

pub fn set_device_hotkey(id: &str, hk: Option<Hotkey>) -> Result<()> {
    write(HOTKEYS, id, hk.map(Hotkey::pack))
}

pub fn in_cycle(id: &str) -> bool {
    read(SKIPPED, id).is_none()
}

pub fn set_in_cycle(id: &str, on: bool) -> Result<()> {
    write(SKIPPED, id, (!on).then_some(1))
}

/// Whether to show the banner. (Value name predates the banner.)
pub fn banner() -> bool {
    read(ROOT, "Notifications") != Some(0)
}

pub fn set_banner(on: bool) -> Result<()> {
    write(ROOT, "Notifications", Some(on as u32))
}

/// Whether switching also moves the "default communications device".
pub fn communications() -> bool {
    read(ROOT, "Communications") != Some(0)
}

pub fn set_communications(on: bool) -> Result<()> {
    write(ROOT, "Communications", Some(on as u32))
}

fn run_command() -> Option<String> {
    Some(format!("\"{}\"", std::env::current_exe().ok()?.display()))
}

/// True only if the Run entry points at *this* exe, so that after moving the
/// file the menu shows it unchecked and one click repairs it.
pub fn autostart() -> bool {
    let entry = CURRENT_USER.open(RUN).and_then(|k| k.get_string(APP)).ok();
    entry.is_some() && entry == run_command()
}

pub fn set_autostart(on: bool) -> Result<()> {
    let key = CURRENT_USER.create(RUN)?;
    match run_command() {
        Some(cmd) if on => key.set_string(APP, cmd),
        _ => key.remove_value(APP),
    }
}
