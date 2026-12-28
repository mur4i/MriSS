use crate::gpu::{Gpu, Tex};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Magnification::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

pub struct Shape {
    pub tex: Tex,
    pub hotspot: [f32; 2],
}

/// Hides the real cursor and keeps it inside the game while a scaled copy is drawn on the overlay.
pub struct Cursor {
    engaged: bool,
    handle: isize,
    pub shape: Option<Shape>,
}

impl Cursor {
    pub fn new() -> Self {
        unsafe { let _ = MagInitialize(); }
        Self { engaged: false, handle: 0, shape: None }
    }

    /// Fresh cursor for a new device: the cached shape belongs to the old one.
    pub fn new_after(old: Self) -> Self {
        drop(old);
        Self::new()
    }

    pub fn engage(&mut self, area: &RECT) {
        unsafe {
            if !self.engaged {
                let _ = MagShowSystemCursor(false);
                self.engaged = true;
            }
            // Never loosen a tighter clip that the game itself has set.
            let mut current = RECT::default();
            let inside = GetClipCursor(&mut current).is_ok()
                && current.left >= area.left
                && current.top >= area.top
                && current.right <= area.right
                && current.bottom <= area.bottom;
            if !inside {
                let _ = ClipCursor(Some(area));
            }
        }
    }

    pub fn release(&mut self) {
        if self.engaged {
            unsafe {
                let _ = MagShowSystemCursor(true);
                let _ = ClipCursor(None);
            }
            self.engaged = false;
        }
    }

    /// Screen position when the game is showing a cursor, refreshing the cached shape if it changed.
    pub fn update(&mut self, gpu: &Gpu) -> Option<POINT> {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        unsafe { GetCursorInfo(&mut info).ok()? };
        if info.flags != CURSOR_SHOWING || info.hCursor.is_invalid() {
            return None;
        }
        if info.hCursor.0 as isize != self.handle {
            self.handle = info.hCursor.0 as isize;
            self.shape = load_shape(gpu, info.hCursor).ok();
        }
        self.shape.is_some().then_some(info.ptScreenPos)
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        self.release();
        unsafe { let _ = MagUninitialize(); }
    }
}

fn load_shape(gpu: &Gpu, handle: HCURSOR) -> Result<Shape> {
    unsafe {
        let mut icon = ICONINFO::default();
        GetIconInfo(handle.into(), &mut icon)?;
        let mut bitmap = BITMAP::default();
        let color = !icon.hbmColor.is_invalid();
        let source = if color { icon.hbmColor } else { icon.hbmMask };
        GetObjectW(source.into(), size_of::<BITMAP>() as i32, Some((&raw mut bitmap).cast()));
        let _ = DeleteObject(icon.hbmMask.into());
        if color {
            let _ = DeleteObject(icon.hbmColor.into());
        }
        // Monochrome cursors stack the AND and XOR masks in one bitmap.
        let (w, h) = (bitmap.bmWidth.max(1), if color { bitmap.bmHeight } else { bitmap.bmHeight / 2 }.max(1));

        let on_black = draw_on(handle.into(), w, h, 0x00)?;
        let on_white = draw_on(handle.into(), w, h, 0xff)?;
        let mut pixels = Vec::with_capacity(on_black.len());
        for (b, w) in on_black.chunks_exact(4).zip(on_white.chunks_exact(4)) {
            let alpha = 255 - (0..3).map(|c| w[c] as i32 - b[c] as i32).max().unwrap();
            // Inverting pixels come out above 255; draw them as opaque white.
            let px = if alpha > 255 { [255; 4] } else { [b[0], b[1], b[2], alpha as u8] };
            pixels.extend_from_slice(&px);
        }
        let tex = gpu.texture(w as u32, h as u32, DXGI_FORMAT_B8G8R8A8_UNORM, 1, false)?;
        gpu.upload(&tex, &pixels)?;
        Ok(Shape { tex, hotspot: [icon.xHotspot as f32, icon.yHotspot as f32] })
    }
}

pub fn draw_on(handle: HICON, w: i32, h: i32, fill: u8) -> Result<Vec<u8>> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let old = SelectObject(dc, dib.into());
        let len = (w * h * 4) as usize;
        std::ptr::write_bytes(bits.cast::<u8>(), fill, len);
        let drawn = DrawIconEx(dc, 0, 0, handle, w, h, 0, None, DI_NORMAL);
        let _ = GdiFlush();
        let out = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(dc);
        drawn.map(|_| out)
    }
}
