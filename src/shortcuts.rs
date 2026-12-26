//! The "Shortcuts" window: one row per device with a key-capture box.

use crate::audio::Device;
use crate::config;
use crate::hotkey::{current_mods, is_modifier, Hotkey, ALT, SHIFT};
use crate::{message_box, wide, WM_SHORTCUTS_CLOSED};
use std::cell::RefCell;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::BST_CHECKED;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("AudioTrayShortcuts");

struct Row {
    /// None = the "next device" row.
    device: Option<Device>,
    edit: HWND,
    check: Option<HWND>,
    hotkey: Option<Hotkey>,
}

struct Dialog {
    hwnd: HWND,
    owner: HWND,
    font: HFONT,
    rows: Vec<Row>,
    /// Control to focus when the window is activated.
    focus: HWND,
}

thread_local!(static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) });

fn window() -> Option<HWND> {
    DIALOG.with_borrow(|d| d.as_ref().map(|d| d.hwnd))
}

/// Bring the window to the front if it is open.
pub fn focus() -> bool {
    match window() {
        Some(hwnd) => unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            true
        },
        None => false,
    }
}

pub fn open(owner: HWND, devices: Vec<Device>) -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // Fails harmlessly when the class already exists.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            hIcon: LoadIconW(Some(instance), crate::APP_ICON).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as _),
            ..Default::default()
        });

        let dpi = GetDpiForSystem() as i32;
        let px = |v: i32| v * dpi / 96;
        const ROW: i32 = 32;
        let height = 80 + ROW * (devices.len() as i32 + 1) + 52;
        let style = WS_CAPTION | WS_SYSMENU;
        let mut r = RECT { left: 0, top: 0, right: px(660), bottom: px(height) };
        AdjustWindowRect(&mut r, style, false)?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            w!("Audio Tray shortcuts"),
            style,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2,
            ((GetSystemMetrics(SM_CYSCREEN) - h) / 2).max(0),
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;

        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as _),
            Default::default(),
        )?;
        let font = CreateFontIndirectW(&metrics.lfMessageFont);

        let child = |class: PCWSTR, text: &str, style: u32, ex, x, y, w, h, id: i32| {
            let ctl = CreateWindowExW(
                ex,
                class,
                PCWSTR(wide(text).as_ptr()),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x),
                px(y),
                px(w),
                px(h),
                Some(hwnd),
                Some(HMENU(id as _)),
                Some(instance),
                None,
            )?;
            SendMessageW(ctl, WM_SETFONT, Some(WPARAM(font.0 as _)), Some(LPARAM(1)));
            Result::Ok(ctl)
        };
        let no_ex = WINDOW_EX_STYLE(0);
        const LABEL: u32 = 0x4000 | 0x80; // SS_ENDELLIPSIS | SS_NOPREFIX
        const TABSTOP: u32 = WS_TABSTOP.0;

        child(
            w!("STATIC"),
            "Click a box and press the keys you want. Backspace clears it.",
            LABEL, no_ex, 16, 16, 628, 20, 0,
        )?;

        let mut rows = Vec::new();
        for (i, device) in std::iter::once(None).chain(devices.into_iter().map(Some)).enumerate() {
            let y = 48 + ROW * i as i32 + if i > 0 { 12 } else { 0 };
            let (label, hotkey) = match &device {
                None => ("Cycle to next device".to_string(), config::cycle_hotkey()),
                Some(d) if d.active => (d.name.clone(), config::device_hotkey(&d.id)),
                Some(d) => (format!("{} (disconnected)", d.name), config::device_hotkey(&d.id)),
            };
            child(w!("STATIC"), &label, LABEL, no_ex, 16, y + 4, 310, 20, 0)?;
            let edit = child(
                w!("EDIT"),
                &display(hotkey),
                TABSTOP | (ES_READONLY | ES_CENTER) as u32,
                WS_EX_CLIENTEDGE, 336, y, 180, 25, 0,
            )?;
            let check = match &device {
                None => None,
                Some(d) => {
                    let style = TABSTOP | BS_AUTOCHECKBOX as u32;
                    let c = child(w!("BUTTON"), "Include in cycle", style, no_ex, 528, y + 2, 124, 22, 0)?;
                    let on = config::in_cycle(&d.id) as usize;
                    SendMessageW(c, BM_SETCHECK, Some(WPARAM(on)), None);
                    Some(c)
                }
            };
            rows.push(Row { device, edit, check, hotkey });
        }

        let y = height - 44;
        child(w!("BUTTON"), "Save", TABSTOP | BS_DEFPUSHBUTTON as u32, no_ex, 456, y, 90, 28, IDOK.0)?;
        child(w!("BUTTON"), "Cancel", TABSTOP, no_ex, 554, y, 90, 28, IDCANCEL.0)?;

        let first = rows[0].edit;
        DIALOG.set(Some(Dialog { hwnd, owner, font, rows, focus: first }));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(first));
    }
    Ok(())
}

fn display(hk: Option<Hotkey>) -> String {
    hk.map_or("None".into(), Hotkey::name)
}

/// Give the window first look at a message from the main loop. Returns true if
/// the message was consumed.
pub fn pre_translate(msg: &MSG) -> bool {
    let Some(hwnd) = window() else { return false };
    capture_key(msg) || unsafe { IsDialogMessageW(hwnd, msg).as_bool() }
}

fn capture_key(msg: &MSG) -> bool {
    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message) {
        return false;
    }
    let vk = msg.wParam.0 as u32 & 0xff;
    let mods = current_mods();
    let vkey = VIRTUAL_KEY(vk as u16);
    // Leave dialog navigation and Alt+F4 alone.
    let passthrough = match vkey {
        VK_TAB => mods & !SHIFT == 0,
        VK_ESCAPE | VK_RETURN => mods == 0,
        VK_F4 => mods == ALT,
        _ => false,
    };
    DIALOG.with_borrow_mut(|d| {
        let Some(row) = d.as_mut().and_then(|d| d.rows.iter_mut().find(|r| r.edit == msg.hwnd))
        else {
            return false;
        };
        if passthrough {
            return false;
        }
        if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
            let new = Hotkey { mods, vk };
            let text = if is_modifier(vk) {
                return true;
            } else if mods == 0 && (vkey == VK_BACK || vkey == VK_DELETE) {
                row.hotkey = None;
                display(None)
            } else if new.is_valid() {
                row.hotkey = Some(new);
                new.name()
            } else {
                // Keep the old shortcut; show why nothing was recorded.
                format!("{} - add Ctrl/Alt/Win", new.name())
            };
            unsafe {
                let _ = SetWindowTextW(row.edit, PCWSTR(wide(&text).as_ptr()));
            }
        }
        true
    })
}

/// First shortcut that is used twice, if any.
fn duplicate(keys: &[Hotkey]) -> Option<Hotkey> {
    keys.iter().enumerate().find(|(i, k)| keys[..*i].contains(k)).map(|(_, k)| *k)
}

/// Our own hotkeys are unregistered while this window is open, so a failure
/// here means another program (or Windows) owns the combination.
fn taken_elsewhere(hwnd: HWND, keys: &[Hotkey]) -> Option<Hotkey> {
    keys.iter().copied().find(|k| unsafe {
        let ok = RegisterHotKey(Some(hwnd), 1, HOT_KEY_MODIFIERS(k.mods), k.vk).is_ok();
        if ok {
            let _ = UnregisterHotKey(Some(hwnd), 1);
        }
        !ok
    })
}

fn save(hwnd: HWND) {
    let keys: Vec<Hotkey> = DIALOG
        .with_borrow(|d| d.iter().flat_map(|d| &d.rows).filter_map(|r| r.hotkey).collect());
    if let Some(k) = duplicate(&keys) {
        return message_box(hwnd, &format!("{} is assigned more than once.", k.name()));
    }
    if let Some(k) = taken_elsewhere(hwnd, &keys) {
        return message_box(
            hwnd,
            &format!("{} is already used by Windows or another app. Pick a different shortcut.", k.name()),
        );
    }
    let result = DIALOG.with_borrow(|d| {
        for row in d.iter().flat_map(|d| &d.rows) {
            match &row.device {
                None => config::set_cycle_hotkey(row.hotkey)?,
                Some(dev) => config::set_device_hotkey(&dev.id, row.hotkey)?,
            }
            if let (Some(dev), Some(check)) = (&row.device, row.check) {
                let state = unsafe { SendMessageW(check, BM_GETCHECK, None, None) };
                config::set_in_cycle(&dev.id, state.0 as u32 == BST_CHECKED.0)?;
            }
        }
        windows_registry::Result::Ok(())
    });
    match result {
        Ok(()) => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        Err(e) => message_box(hwnd, &format!("Couldn't save the settings.\n\n{}", e.message())),
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Put focus back where it was, e.g. after a message box.
            WM_ACTIVATE if (wp.0 & 0xffff) as u32 == WA_INACTIVE => {
                let focus = GetFocus();
                DIALOG.with_borrow_mut(|d| {
                    if let Some(d) = d.as_mut().filter(|_| IsChild(hwnd, focus).as_bool()) {
                        d.focus = focus;
                    }
                });
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if let Some(focus) = DIALOG.with_borrow(|d| d.as_ref().map(|d| d.focus)) {
                    let _ = SetFocus(Some(focus));
                }
                LRESULT(0)
            }
            // Leaving a box: replace any "add Ctrl/Alt/Win" hint with what is set.
            WM_COMMAND if (wp.0 >> 16) as u32 == EN_KILLFOCUS => {
                let edit = HWND(lp.0 as _);
                let hotkey = DIALOG.with_borrow(|d| {
                    d.iter().flat_map(|d| &d.rows).find(|r| r.edit == edit).map(|r| r.hotkey)
                });
                if let Some(hk) = hotkey {
                    let _ = SetWindowTextW(edit, PCWSTR(wide(&display(hk)).as_ptr()));
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                match MESSAGEBOX_RESULT((wp.0 & 0xffff) as i32) {
                    IDOK => save(hwnd),
                    IDCANCEL => {
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if let Some(d) = DIALOG.take() {
                    let _ = DeleteObject(d.font.into());
                    let _ = PostMessageW(Some(d.owner), WM_SHORTCUTS_CLOSED, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::{CTRL, WIN};

    #[test]
    fn finds_duplicates() {
        let a = Hotkey { mods: CTRL, vk: 0x41 };
        let b = Hotkey { mods: CTRL | WIN, vk: 0x41 };
        assert_eq!(duplicate(&[a, b]), None);
        assert_eq!(duplicate(&[a, b, a]), Some(a));
    }
}
