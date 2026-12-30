use eframe::egui::{Color32, Context, Id};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        Controls::{
            SetWindowThemeAttribute, WTA_NONCLIENT, WTA_OPTIONS, WTNCA_NODRAWCAPTION,
            WTNCA_NODRAWICON,
        },
        WindowsAndMessaging::{
            FindWindowExW, GetWindowThreadProcessId, LoadIconW, SendMessageW, ICON_BIG, ICON_SMALL,
            WM_SETICON,
        },
    },
};

// Match exactly and restrict the result to our UI thread (including with multiple app instances).
fn viewport_window(ctx: &Context) -> Option<HWND> {
    let title = ctx.input(|i| i.viewport().title.clone())?;
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut hwnd = null_mut();
    unsafe {
        let thread = GetCurrentThreadId();
        loop {
            hwnd = FindWindowExW(null_mut(), hwnd, null(), title.as_ptr());
            if hwnd.is_null() {
                return None;
            }
            if GetWindowThreadProcessId(hwnd, null_mut()) == thread {
                return Some(hwnd);
            }
        }
    }
}

pub fn sync(ctx: &Context, background: Color32) {
    let key = Id::new(("native_caption", ctx.viewport_id()));
    if ctx.data(|d| d.get_temp::<Color32>(key)) == Some(background) {
        return;
    }
    let Some(hwnd) = viewport_window(ctx) else {
        return;
    };
    let color = u32::from_le_bytes([background.r(), background.g(), background.b(), 0]);
    let flags = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON;
    let options = WTA_OPTIONS {
        dwFlags: flags,
        dwMask: flags,
    };
    unsafe {
        SetWindowThemeAttribute(
            hwnd,
            WTA_NONCLIENT,
            (&raw const options).cast(),
            size_of::<WTA_OPTIONS>() as u32,
        );
        // Resource 1 in assets/icon.rc is shared for the lifetime of the app,
        // even if winit replaces or releases its own small window icon.
        let icon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
        if !icon.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, 0);
        }
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            (&raw const color).cast(),
            size_of::<u32>() as u32,
        );
    }
    ctx.data_mut(|d| d.insert_temp(key, background));
}
