use windows::{
    core::{w, Error, Owned, Result},
    Win32::{
        Foundation::{COLORREF, POINT, RECT, SIZE},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DrawTextW, GdiFlush,
            GetTextExtentPoint32W, SelectObject, SetBkColor, SetTextColor, ANTIALIASED_QUALITY,
            BITMAPINFO, BITMAPINFOHEADER, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_END_ELLIPSIS,
            DT_NOPREFIX, DT_SINGLELINE, FW_NORMAL, HDC,
        },
        System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER},
        UI::Shell::{CLSID_DragDropHelper, IDragSourceHelper, SHDRAGIMAGE},
    },
};

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

pub(super) fn attach(data: &IDataObject, text: &str, scale: f32, color: [u8; 4]) -> Result<()> {
    // Only the preview is shortened. CF_UNICODETEXT retains all selected text.
    let mut preview: Vec<u16> = text
        .trim_start()
        .chars()
        .take(96)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .encode_utf16()
        .collect();
    if preview.is_empty() {
        return Ok(());
    }
    let px = |pt: f32| (pt * scale).round().max(1.0) as i32;
    unsafe {
        let helper: IDragSourceHelper =
            CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
        let font = Owned::new(CreateFontW(
            -px(13.0),
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0.into(),
            0,
            0,
            ANTIALIASED_QUALITY.0.into(),
            0,
            w!("Microsoft YaHei UI"),
        ));
        let dc = MemoryDc(CreateCompatibleDC(None));
        if dc.0.is_invalid() || font.is_invalid() || SelectObject(dc.0, *font).is_invalid() {
            return Err(Error::from_win32());
        }
        let mut size = SIZE::default();
        GetTextExtentPoint32W(dc.0, &preview, &mut size).ok()?;
        size.cx = size.cx.min(px(260.0)) + 2;
        size.cy += 2;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = Owned::new(CreateDIBSection(
            dc.0,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?);
        let count = (size.cx * size.cy) as usize;
        bits.cast::<u32>().write_bytes(0, count);
        if SelectObject(dc.0, *bitmap).is_invalid() {
            return Err(Error::from_win32());
        }
        let mut bounds = RECT {
            left: 1,
            top: 1,
            right: size.cx - 1,
            bottom: size.cy - 1,
        };
        SetBkColor(dc.0, COLORREF(0));
        SetTextColor(dc.0, COLORREF(0xffffff));
        let height = DrawTextW(
            dc.0,
            &mut preview,
            &mut bounds,
            DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = GdiFlush();
        drop(dc);
        if height == 0 {
            return Err(Error::from_win32());
        }
        // GDI produces grayscale coverage. The Shell expects straight (unpremultiplied) BGRA.
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), count);
        let [r, g, b, _] = color;
        for pixel in pixels {
            // The Shell treats non-key RGB with zero alpha as opaque.
            let alpha = (u16::from(pixel[0]) * 3 / 4) as u8;
            *pixel = if alpha == 0 { [0; 4] } else { [b, g, r, alpha] };
        }
        let image = SHDRAGIMAGE {
            sizeDragImage: size,
            ptOffset: POINT {
                x: (size.cx - px(4.0)).max(0),
                y: size.cy * 3 / 4,
            },
            hbmpDragImage: *bitmap,
            crColorKey: COLORREF(0),
        };
        helper.InitializeFromBitmap(&image, data)?;
        // On success the image manager takes ownership of the bitmap.
        std::mem::forget(bitmap);
    }
    Ok(())
}
