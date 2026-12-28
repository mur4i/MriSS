use crate::gpu::{Gpu, Tex};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{Result, w};

/// Renders a small fps label for the overlay, premultiplied over a translucent plate.
pub fn label(gpu: &Gpu, text: &str, height: i32) -> Result<Tex> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(-height, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, font.into());
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT::default();
        DrawTextW(dc, &mut wide, &mut rect, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let pad = height / 2;
        let (w, h) = (rect.right + pad * 2, rect.bottom + pad);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let old = SelectObject(dc, dib.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xffffff));
        let mut rect = RECT { left: pad, top: pad / 2, right: w, bottom: h };
        DrawTextW(dc, &mut wide, &mut rect, DT_SINGLELINE | DT_NOPREFIX);
        let _ = GdiFlush();
        let mut pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec();
        for px in pixels.chunks_exact_mut(4) {
            px[3] = px[1].max(165);
        }
        SelectObject(dc, old);
        SelectObject(dc, old_font);
        let _ = DeleteObject(dib.into());
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        let tex = gpu.texture(w as u32, h as u32, DXGI_FORMAT_B8G8R8A8_UNORM, 1, false)?;
        gpu.upload(&tex, &pixels)?;
        Ok(tex)
    }
}
