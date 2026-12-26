//! Hotkey representation: validation, storage format and display names.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    /// MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN
    pub mods: u32,
    pub vk: u32,
}

pub const ALT: u32 = 1;
pub const CTRL: u32 = 2;
pub const SHIFT: u32 = 4;
pub const WIN: u32 = 8;

impl Hotkey {
    pub fn pack(self) -> u32 {
        self.mods << 8 | self.vk
    }

    pub fn unpack(v: u32) -> Option<Self> {
        let hk = Hotkey { mods: v >> 8, vk: v & 0xff };
        (hk.mods <= 0xf && hk.is_valid()).then_some(hk)
    }

    /// Reject combinations that would hijack ordinary typing: anything that
    /// isn't a function/media key needs Ctrl, Alt or Win.
    pub fn is_valid(self) -> bool {
        let standalone = matches!(self.vk, 0x70..=0x87 | 0xA6..=0xB7 | 0x13 | 0x91);
        self.vk != 0 && !is_modifier(self.vk) && (standalone || self.mods & !SHIFT != 0)
    }

    pub fn name(self) -> String {
        let mut s = String::new();
        for (bit, label) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+"), (WIN, "Win+")] {
            if self.mods & bit != 0 {
                s += label;
            }
        }
        s + &key_name(self.vk)
    }
}

pub fn is_modifier(vk: u32) -> bool {
    // Shift/Ctrl/Alt, Win, and the left/right variants.
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Modifiers held down right now.
pub fn current_mods() -> u32 {
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) < 0 };
    let mut m = 0;
    if down(VK_MENU) {
        m |= ALT;
    }
    if down(VK_CONTROL) {
        m |= CTRL;
    }
    if down(VK_SHIFT) {
        m |= SHIFT;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        m |= WIN;
    }
    m
}

fn key_name(vk: u32) -> String {
    let fixed = match vk {
        0x70..=0x87 => return format!("F{}", vk - 0x6F),
        0x13 => "Pause",
        0x91 => "Scroll Lock",
        0xAD => "Volume Mute",
        0xAE => "Volume Down",
        0xAF => "Volume Up",
        0xB0 => "Next Track",
        0xB1 => "Previous Track",
        0xB2 => "Media Stop",
        0xB3 => "Play/Pause",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.into();
    }
    // Everything else gets its name from the active keyboard layout.
    let scan = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) };
    // Navigation keys, numpad divide and Num Lock share scan codes with other
    // keys and are told apart by the "extended" bit.
    let extended = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x6F | 0x90);
    let mut buf = [0u16; 64];
    let n = unsafe { GetKeyNameTextW((scan << 16 | (extended as u32) << 24) as i32, &mut buf) };
    if scan != 0 && n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        format!("Key 0x{vk:02X}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let hk = Hotkey { mods: CTRL | WIN, vk: 0x41 };
        assert_eq!(Hotkey::unpack(hk.pack()), Some(hk));
    }

    #[test]
    fn rejects_garbage_from_storage() {
        assert_eq!(Hotkey::unpack(0), None);
        assert_eq!(Hotkey::unpack(0xFFFF_FFFF), None);
    }

    #[test]
    fn typing_keys_need_a_real_modifier() {
        assert!(!Hotkey { mods: 0, vk: 0x41 }.is_valid());
        assert!(!Hotkey { mods: SHIFT, vk: 0x41 }.is_valid());
        assert!(Hotkey { mods: ALT, vk: 0x41 }.is_valid());
        assert!(Hotkey { mods: 0, vk: 0x7C }.is_valid()); // F13
        assert!(!Hotkey { mods: CTRL, vk: 0x11 }.is_valid()); // Ctrl by itself
    }

    #[test]
    fn names() {
        assert_eq!(Hotkey { mods: CTRL | ALT, vk: 0x7B }.name(), "Ctrl+Alt+F12");
        assert_eq!(Hotkey { mods: 0, vk: 0xAD }.name(), "Volume Mute");
    }
}
