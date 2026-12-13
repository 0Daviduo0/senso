//! Tray icons drawn from the system icon font.
//!
//! Windows 11 tray icons are flat monochrome glyphs that follow the taskbar
//! theme. The glyph is rendered with GDI in grayscale, turned into an alpha
//! mask, then tinted white (dark taskbar) or black (light taskbar).

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateBitmap,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FW_NORMAL,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO, SM_CXSMICON,
};

use crate::win::wide;

/// Segoe Fluent Icons "Game" glyph.
const GLYPH_GAME: char = '\u{E7FC}';

/// Fonts tried in order: Windows 11, then Windows 10.
const FONTS: [&str; 2] = ["Segoe Fluent Icons", "Segoe MDL2 Assets"];

/// Owned icon handle.
pub struct Icon(pub HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: handle created by CreateIconIndirect.
        unsafe { DestroyIcon(self.0) };
    }
}

/// True when the taskbar uses the light theme.
pub fn taskbar_is_light() -> bool {
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("SystemUsesLightTheme");
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: buffers sized for a DWORD.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut value as *mut u32 as *mut _,
            &mut size,
        )
    };
    r == 0 && value != 0
}

/// Renders the tray icon. `dimmed` draws it at reduced opacity, used when no
/// controller is connected.
pub fn tray_icon(light_taskbar: bool, dimmed: bool) -> Option<Icon> {
    // SAFETY: plain GDI calls on objects created and freed here.
    unsafe {
        let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()).max(16);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let dc = CreateCompatibleDC(null_mut());
        let mut bits: *mut core::ffi::c_void = null_mut();
        let color = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old_bitmap = SelectObject(dc, color);
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        px.fill(0);

        for name in FONTS {
            let face = wide(name);
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                0,
                face.as_ptr(),
            );
            if font.is_null() {
                continue;
            }
            let old_font = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            let mut glyph = [0u16; 2];
            let text = GLYPH_GAME.encode_utf16(&mut glyph);
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: size,
                bottom: size,
            };
            DrawTextW(
                dc,
                text.as_ptr(),
                text.len() as i32,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, old_font);
            DeleteObject(font);
            if px.iter().any(|&p| p != 0) {
                break;
            }
        }

        // Grayscale coverage becomes alpha; colour is premultiplied.
        let tint: u32 = if light_taskbar { 0x00 } else { 0xFF };
        for p in px.iter_mut() {
            let mut a = ((*p >> 16) & 0xFF).max((*p >> 8) & 0xFF).max(*p & 0xFF);
            if dimmed {
                a = a * 2 / 5;
            }
            let c = tint * a / 255;
            *p = (a << 24) | (c << 16) | (c << 8) | c;
        }

        SelectObject(dc, old_bitmap);
        DeleteDC(dc);
        let mask = CreateBitmap(size, size, 1, 1, std::ptr::null());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(mask);
        DeleteObject(color);
        (!icon.is_null()).then_some(Icon(icon))
    }
}
