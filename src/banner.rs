//! The on-screen banner: a rounded, click-through popup that never takes focus.
//!
//! It is drawn with GDI into a 32-bit bitmap whose alpha channel we fill in
//! ourselves, which gives smooth corners on every Windows version.

use crate::{wide, APP_ICON};
use std::cell::RefCell;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("AudioTrayBanner");
const HOLD_MS: u32 = 1800;
const FADE_STEP_MS: u32 = 16;
const FADE_STEP: u8 = 20;
const OPACITY: u8 = 245;
const TIMER: usize = 1;

const BACKGROUND: COLORREF = COLORREF(0x002B2B2B);
const CAPTION: COLORREF = COLORREF(0x00B8B8B8);
const TEXT: COLORREF = COLORREF(0x00FFFFFF);

struct Banner {
    hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    size: SIZE,
    opacity: u8,
}

impl Banner {
    /// Push the bitmap to the screen at the current opacity.
    fn present(&self, at: Option<POINT>) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: self.opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                at.as_ref().map(|p| p as *const _),
                Some(&self.size),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

impl Drop for Banner {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static WINDOW: RefCell<Option<HWND>> = const { RefCell::new(None) };
    /// The banner on screen, if any.
    static CURRENT: RefCell<Option<Banner>> = const { RefCell::new(None) };
}

/// Show a banner, replacing the one on screen.
pub fn show(caption: &str, text: &str) {
    // Purely informational, so there is nothing useful to do on failure.
    let _ = try_show(caption, text);
}

fn try_show(caption: &str, text: &str) -> Result<()> {
    unsafe {
        let hwnd = window()?;
        let banner = render(hwnd, caption, text)?;

        // Top centre of the monitor the user is on; the bottom is where
        // Windows puts its volume popup.
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY), &mut monitor);
        let area = monitor.rcWork;
        let at = POINT {
            x: area.left + (area.right - area.left - banner.size.cx) / 2,
            y: area.top + 32 * GetDpiForSystem() as i32 / 96,
        };

        banner.present(Some(at))?;
        CURRENT.set(Some(banner));
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
        SetTimer(Some(hwnd), TIMER, HOLD_MS, None);
    }
    Ok(())
}

/// The banner window, created on first use and then reused.
unsafe fn window() -> Result<HWND> {
    if let Some(hwnd) = WINDOW.with_borrow(|w| *w) {
        return Ok(hwnd);
    }
    let instance: HINSTANCE = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance,
        lpszClassName: CLASS,
        ..Default::default()
    });
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        CLASS, None, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None,
    )?;
    WINDOW.set(Some(hwnd));
    Ok(hwnd)
}

unsafe fn render(hwnd: HWND, caption: &str, text: &str) -> Result<Banner> {
    let dpi = GetDpiForSystem() as i32;
    let px = |v: i32| v * dpi / 96;
    let font = |size: i32, weight: FONT_WEIGHT| {
        let mut f = LOGFONTW {
            lfHeight: -px(size),
            lfWeight: weight.0 as i32,
            lfCharSet: DEFAULT_CHARSET,
            // Not ClearType, whose coloured fringes suit only a known backdrop.
            lfQuality: ANTIALIASED_QUALITY,
            ..Default::default()
        };
        for (d, s) in f.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
            *d = s;
        }
        CreateFontIndirectW(&f)
    };
    let caption_font = font(12, FW_NORMAL);
    let text_font = font(17, FW_SEMIBOLD);
    let mut caption = wide(caption);
    let mut text = wide(text);
    caption.pop();
    text.pop();

    let dc = CreateCompatibleDC(None);
    let old_font = SelectObject(dc, caption_font.into());
    let mut measured = SIZE::default();
    let _ = GetTextExtentPoint32W(dc, &caption, &mut measured);
    let mut text_width = measured.cx;
    SelectObject(dc, text_font.into());
    let _ = GetTextExtentPoint32W(dc, &text, &mut measured);
    text_width = text_width.max(measured.cx).clamp(px(140), px(440));

    let (pad, icon) = (px(18), px(32));
    let left = pad + icon + px(14);
    let size = SIZE { cx: left + text_width + px(22), cy: px(68) };
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size.cx,
            biHeight: -size.cy, // top-down
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
    if let Ok(bitmap) = bitmap {
        let old_bitmap = SelectObject(dc, bitmap.into());
        let brush = CreateSolidBrush(BACKGROUND);
        FillRect(dc, &RECT { left: 0, top: 0, right: size.cx, bottom: size.cy }, brush);
        let _ = DeleteObject(brush.into());

        if let Ok(image) = GetModuleHandleW(None)
            .and_then(|m| LoadImageW(Some(m.into()), APP_ICON, IMAGE_ICON, icon, icon, LR_SHARED))
        {
            let top = (size.cy - icon) / 2;
            let _ = DrawIconEx(dc, pad, top, HICON(image.0), icon, icon, 0, None, DI_NORMAL);
        }

        SetBkMode(dc, TRANSPARENT);
        let line = |font: HFONT, color, text: &mut [u16], top, bottom| {
            SelectObject(dc, font.into());
            SetTextColor(dc, color);
            let mut r = RECT { left, top: px(top), right: left + text_width, bottom: px(bottom) };
            DrawTextW(dc, text, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
        };
        line(caption_font, CAPTION, &mut caption, 11, 29);
        line(text_font, TEXT, &mut text, 29, 57);
        let _ = GdiFlush();

        // GDI leaves the alpha channel undefined. Set it to the shape of a
        // rounded rectangle, with colours premultiplied as layered windows need.
        let pixels =
            std::slice::from_raw_parts_mut(bits as *mut [u8; 4], (size.cx * size.cy) as usize);
        for (i, p) in pixels.iter_mut().enumerate() {
            let (x, y) = (i as i32 % size.cx, i as i32 / size.cx);
            let a = coverage(x, y, size.cx, size.cy, px(12));
            for c in &mut p[..3] {
                *c = (*c as f32 * a).round() as u8;
            }
            p[3] = (255.0 * a).round() as u8;
        }

        SelectObject(dc, old_font);
        let _ = DeleteObject(caption_font.into());
        let _ = DeleteObject(text_font.into());
        return Ok(Banner { hwnd, dc, bitmap, old_bitmap, size, opacity: OPACITY });
    }
    SelectObject(dc, old_font);
    let _ = DeleteObject(caption_font.into());
    let _ = DeleteObject(text_font.into());
    let _ = DeleteDC(dc);
    Err(bitmap.unwrap_err())
}

/// How much of pixel (x, y) lies inside a w*h rectangle with corner radius r.
fn coverage(x: i32, y: i32, w: i32, h: i32, r: i32) -> f32 {
    let (px, py, r) = (x as f32 + 0.5, y as f32 + 0.5, r as f32);
    // Distance to the nearest point of the rectangle shrunk by r.
    let dx = px - px.clamp(r, w as f32 - r);
    let dy = py - py.clamp(r, h as f32 - r);
    (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
}

/// One timer tick: fade a little, or finish.
fn fade(hwnd: HWND) {
    let done = CURRENT.with_borrow_mut(|c| match c {
        Some(b) if b.opacity > FADE_STEP => {
            b.opacity -= FADE_STEP;
            b.present(None).is_err()
        }
        _ => true,
    });
    unsafe {
        if done {
            let _ = KillTimer(Some(hwnd), TIMER);
            let _ = ShowWindow(hwnd, SW_HIDE);
            CURRENT.set(None);
        } else {
            SetTimer(Some(hwnd), TIMER, FADE_STEP_MS, None);
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TIMER && wp.0 == TIMER {
        fade(hwnd);
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::coverage;

    #[test]
    fn corners_are_rounded_and_the_rest_is_solid() {
        assert_eq!(coverage(0, 0, 100, 60, 12), 0.0);
        assert_eq!(coverage(99, 59, 100, 60, 12), 0.0);
        assert_eq!(coverage(50, 30, 100, 60, 12), 1.0);
        assert_eq!(coverage(50, 0, 100, 60, 12), 1.0);
        assert_eq!(coverage(0, 30, 100, 60, 12), 1.0);
    }
}
