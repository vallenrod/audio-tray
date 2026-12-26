#![windows_subsystem = "windows"]

mod audio;
mod banner;
mod config;
mod hotkey;
mod shortcuts;

use audio::{next_in_cycle, Audio, Device};
use std::cell::{OnceCell, RefCell};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Icon resource id, see assets/app.rc.
pub const APP_ICON: PCWSTR = PCWSTR(1 as _);
pub const APP_NAME: PCWSTR = w!("Audio Tray");
const CLASS: PCWSTR = w!("AudioTrayMain");

const WM_TRAY: u32 = WM_APP + 1;
const WM_DEFAULT_CHANGED: u32 = WM_APP + 2;
pub const WM_SHORTCUTS_CLOSED: u32 = WM_APP + 3;
const WM_SHOW_SHORTCUTS: u32 = WM_APP + 4;

// Menu command ids. Devices are DEVICE_BASE + index.
const CMD_NEXT: usize = 1;
const CMD_SHORTCUTS: usize = 2;
const CMD_BANNER: usize = 3;
const CMD_AUTOSTART: usize = 4;
const CMD_EXIT: usize = 5;
const CMD_COMMUNICATIONS: usize = 6;
const DEVICE_BASE: usize = 100;

enum Action {
    Next,
    Switch(Device),
}

thread_local! {
    static AUDIO: OnceCell<Audio> = const { OnceCell::new() };
    /// Registered hotkeys; the hotkey id is the index.
    static HOTKEYS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    /// Id of the default output we last knew about.
    static LAST_DEFAULT: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Broadcast by Explorer when the taskbar is (re)created.
    static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
}

fn with_audio<T>(f: impl FnOnce(&Audio) -> T) -> T {
    AUDIO.with(|a| f(a.get().expect("initialised in run()")))
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn message_box(owner: HWND, text: &str) {
    unsafe {
        MessageBoxW(Some(owner), PCWSTR(wide(text).as_ptr()), APP_NAME, MB_ICONWARNING);
    }
}

fn main() {
    if let Err(e) = run() {
        message_box(HWND::default(), &format!("Audio Tray couldn't start.\n\n{}", e.message()));
    }
}

fn run() -> Result<()> {
    unsafe {
        // Launching a second copy opens the shortcuts window of the first.
        let _mutex = CreateMutexW(None, false, w!("AudioTraySingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(hwnd) = FindWindowW(CLASS, None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(Some(hwnd), WM_SHOW_SHORTCUTS, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }

        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let audio = Audio::new()?;
        AUDIO.with(|a| a.set(audio).ok());

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        });
        // A hidden top-level window, not a message-only one: those don't
        // receive the TaskbarCreated broadcast.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW, CLASS, APP_NAME, WS_POPUP, 0, 0, 0, 0,
            None, None, Some(instance), None,
        )?;

        add_icon(hwnd);
        LAST_DEFAULT.set(with_audio(|a| a.default_output()).map(|d| d.id));
        with_audio(|a| a.watch_default(hwnd, WM_DEFAULT_CHANGED))?;
        register_hotkeys(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !shortcuts::pre_translate(&msg) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            if matches!(lp.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                show_menu(hwnd);
            }
        }
        WM_HOTKEY => {
            let device = HOTKEYS.with_borrow(|h| match h.get(wp.0) {
                Some(Action::Next) => Some(None),
                Some(Action::Switch(d)) => Some(Some(d.clone())),
                None => None,
            });
            match device {
                Some(Some(d)) => switch_to(hwnd, &d),
                Some(None) => switch_to_next(hwnd),
                None => {}
            }
        }
        WM_DEFAULT_CHANGED => default_changed(hwnd),
        WM_SHORTCUTS_CLOSED => register_hotkeys(hwnd),
        WM_SHOW_SHORTCUTS => show_shortcuts(hwnd),
        WM_DESTROY => unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            PostQuitMessage(0);
        },
        _ if msg == TASKBAR_CREATED.with(|m| *m) => add_icon(hwnd),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

// ---- Tray icon -----------------------------------------------------------

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

/// Copy into a fixed, NUL-terminated buffer, cutting off what doesn't fit.
fn copy_text(dst: &mut [u16], text: &str) {
    let mut used = 0;
    for c in text.chars() {
        if used + c.len_utf16() >= dst.len() {
            break;
        }
        used += c.encode_utf16(&mut dst[used..]).len();
    }
    dst[used] = 0;
}

fn tooltip() -> String {
    match with_audio(|a| a.default_output()) {
        Some(d) => d.name,
        None => "No audio output".into(),
    }
}

fn add_icon(hwnd: HWND) {
    unsafe {
        let mut nid = icon_data(hwnd);
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = GetModuleHandleW(None)
            .and_then(|m| {
                let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
                LoadImageW(Some(m.into()), APP_ICON, IMAGE_ICON, cx, cy, LR_SHARED)
            })
            .map(|h| HICON(h.0))
            .unwrap_or_default();
        copy_text(&mut nid.szTip, &tooltip());
        // Fails if Explorer isn't up yet; TaskbarCreated brings us back here.
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn update_tooltip(hwnd: HWND) {
    let mut nid = icon_data(hwnd);
    nid.uFlags = NIF_TIP;
    copy_text(&mut nid.szTip, &tooltip());
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// A regular Windows notification, for things worth keeping in the action center.
fn warn(hwnd: HWND, title: &str, text: &str) {
    let mut nid = icon_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_WARNING | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
    copy_text(&mut nid.szInfoTitle, title);
    copy_text(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

// ---- Switching -----------------------------------------------------------

fn switch_to(hwnd: HWND, device: &Device) {
    let result = with_audio(|a| a.set_default(&device.id, config::communications()));
    // Don't rely on the change callback alone: it may never fire for virtual
    // and remote-desktop devices.
    update_tooltip(hwnd);
    match result {
        Ok(()) => {
            // Remembering the id keeps the callback from showing a second banner.
            LAST_DEFAULT.set(Some(device.id.clone()));
            announce(device);
        }
        // Errors are shown even with the banner turned off.
        Err(e) => banner::show("Couldn't switch audio output", &format!("{}: {e}", device.name)),
    }
}

fn announce(device: &Device) {
    if config::banner() {
        banner::show("Audio output", &device.name);
    }
}

/// Windows reported a change, made by us, by another program, or by plugging
/// a device in or out.
fn default_changed(hwnd: HWND) {
    update_tooltip(hwnd);
    let current = with_audio(|a| a.default_output());
    let id = current.as_ref().map(|d| d.id.clone());
    if LAST_DEFAULT.replace(id.clone()) != id {
        if let Some(d) = current {
            announce(&d);
        }
    }
}

fn switch_to_next(hwnd: HWND) {
    let (mut devices, current) =
        with_audio(|a| (a.active_outputs().unwrap_or_default(), a.default_output()));
    devices.retain(|d| config::in_cycle(&d.id));
    let ids: Vec<&str> = devices.iter().map(|d| d.id.as_str()).collect();
    let next = next_in_cycle(&ids, current.as_ref().map(|d| d.id.as_str()));
    match next.and_then(|id| devices.iter().find(|d| d.id == id)) {
        Some(d) => switch_to(hwnd, d),
        None => banner::show("Audio output", "No other device to switch to"),
    }
}

// ---- Hotkeys -------------------------------------------------------------

fn unregister_hotkeys(hwnd: HWND) {
    for id in 0..HOTKEYS.take().len() {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id as i32);
        }
    }
}

fn register_hotkeys(hwnd: HWND) {
    unregister_hotkeys(hwnd);
    // Include disconnected devices: they may be plugged in later.
    let devices = with_audio(|a| a.all_outputs()).unwrap_or_default();
    let wanted = std::iter::once((config::cycle_hotkey(), Action::Next)).chain(
        devices.into_iter().map(|d| (config::device_hotkey(&d.id), Action::Switch(d))),
    );
    let mut actions = Vec::new();
    let mut failed = Vec::new();
    for (hk, action) in wanted {
        let Some(hk) = hk else { continue };
        let mods = HOT_KEY_MODIFIERS(hk.mods) | MOD_NOREPEAT;
        match unsafe { RegisterHotKey(Some(hwnd), actions.len() as i32, mods, hk.vk) } {
            Ok(()) => actions.push(action),
            Err(_) => failed.push(hk.name()),
        }
    }
    HOTKEYS.set(actions);
    if !failed.is_empty() {
        let text = format!("In use by another app: {}", failed.join(", "));
        warn(hwnd, "Shortcut unavailable", &text);
    }
}

fn show_shortcuts(hwnd: HWND) {
    if shortcuts::focus() {
        return;
    }
    let mut devices = with_audio(|a| a.all_outputs()).unwrap_or_default();
    // Hide stale devices unless they hold a shortcut the user may want to free.
    devices.retain(|d| d.active || config::device_hotkey(&d.id).is_some());
    // Release our hotkeys so that pressing one is captured, not acted on.
    unregister_hotkeys(hwnd);
    if let Err(e) = shortcuts::open(hwnd, devices) {
        register_hotkeys(hwnd);
        message_box(hwnd, &format!("Couldn't open the shortcuts window.\n\n{}", e.message()));
    }
}

// ---- Menu ----------------------------------------------------------------

fn show_menu(hwnd: HWND) {
    let (devices, current) =
        with_audio(|a| (a.active_outputs().unwrap_or_default(), a.default_output()));
    let current = current.map(|d| d.id);

    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let item = |id: usize, text: &str, hk: Option<hotkey::Hotkey>, flags: MENU_ITEM_FLAGS| {
            // A lone '&' would underline the next letter; a tab right-aligns.
            let mut text = text.replace('&', "&&");
            if let Some(hk) = hk {
                text += "\t";
                text += &hk.name();
            }
            let _ = AppendMenuW(menu, MF_STRING | flags, id, PCWSTR(wide(&text).as_ptr()));
        };
        let separator = || {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        };
        let checked = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };

        if devices.is_empty() {
            item(0, "No output devices", None, MF_GRAYED);
        }
        for (i, d) in devices.iter().enumerate() {
            let flags = checked(current.as_deref() == Some(&d.id));
            item(DEVICE_BASE + i, &d.name, config::device_hotkey(&d.id), flags);
        }
        separator();
        item(CMD_NEXT, "Cycle to next device", config::cycle_hotkey(), MF_UNCHECKED);
        item(CMD_SHORTCUTS, "Shortcuts...", None, MF_UNCHECKED);
        separator();
        item(CMD_COMMUNICATIONS, "Also switch device for calls", None, checked(config::communications()));
        item(CMD_BANNER, "Show banner on switch", None, checked(config::banner()));
        item(CMD_AUTOSTART, "Start with Windows", None, checked(config::autostart()));
        separator();
        item(CMD_EXIT, "Exit", None, MF_UNCHECKED);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Without this the menu won't close when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
        let command = TrackPopupMenu(menu, flags, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        command.0 as usize
    };

    let saved = match command {
        CMD_NEXT => return switch_to_next(hwnd),
        CMD_SHORTCUTS => return show_shortcuts(hwnd),
        CMD_COMMUNICATIONS => config::set_communications(!config::communications()),
        CMD_BANNER => config::set_banner(!config::banner()),
        CMD_AUTOSTART => config::set_autostart(!config::autostart()),
        CMD_EXIT => unsafe {
            let _ = DestroyWindow(hwnd);
            return;
        },
        id => {
            if let Some(d) = id.checked_sub(DEVICE_BASE).and_then(|i| devices.get(i)) {
                switch_to(hwnd, d);
            }
            return;
        }
    };
    if let Err(e) = saved {
        message_box(hwnd, &format!("Couldn't save the setting.\n\n{}", e.message()));
    }
}

#[cfg(test)]
mod tests {
    use super::copy_text;

    #[test]
    fn copy_text_truncates_without_splitting_surrogates() {
        let mut buf = [0xFFFFu16; 4];
        copy_text(&mut buf, "ab🎧");
        assert_eq!(buf[..3], [97, 98, 0]);
        copy_text(&mut buf, "abcdef");
        assert_eq!(buf, [97, 98, 99, 0]);
    }
}
