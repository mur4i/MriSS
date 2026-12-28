use crate::gpu::{Gpu, Image};
use std::rc::Rc;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, Result, factory};

/// Client area in screen pixels, which is the game image without title bar and borders.
pub fn client_rect(hwnd: HWND) -> Result<RECT> {
    let mut rect = RECT::default();
    let mut origin = POINT::default();
    unsafe {
        GetClientRect(hwnd, &mut rect)?;
        ClientToScreen(hwnd, &mut origin).ok()?;
    }
    Ok(RECT { left: origin.x, top: origin.y, right: origin.x + rect.right, bottom: origin.y + rect.bottom })
}

/// Game image already on the D3D12 side.
pub struct Frame {
    pub image: Rc<Image>,
    /// QPC time in 100 ns units.
    pub time: i64,
}

struct Pending {
    slot: usize,
    time: i64,
    _owner: Direct3D11CaptureFrame,
}

/// One being copied, one ready, one in use by the compute queue and one spare.
const SLOTS: usize = 4;

pub struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    pool_size: SizeInt32,
    pub event: HANDLE,
    ctx: ID3D11DeviceContext4,
    /// Marks finished copies, so nobody waits in line behind the game.
    copied: ID3D11Fence,
    copies: u64,
    slots: Vec<(ID3D11Texture2D, Rc<Image>)>,
    size: [u32; 2],
    pending: Option<Pending>,
    ready: Option<Frame>,
}

impl Capture {
    pub fn new(gpu: &Gpu, hwnd: HWND, size: [u32; 2]) -> Result<Self> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd)? };
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&gpu.device.cast::<IDXGIDevice>()?)? }.cast()?;
        let pool_size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, pool_size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let event = unsafe { CreateEventW(None, false, false, None)? };
        let raw = event.0 as isize;
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| unsafe { SetEvent(HANDLE(raw as _)) }))?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        // Older Windows builds lack these two; capture still works, with a border and a 60 fps cap.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000 });
        session.StartCapture()?;
        let mut copied: Option<ID3D11Fence> = None;
        unsafe { gpu.device.cast::<ID3D11Device5>()?.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut copied)? };
        let slots = (0..SLOTS).map(|_| gpu.shared_texture(size, DXGI_FORMAT_B8G8R8A8_UNORM)).collect::<Result<_>>()?;
        Ok(Self { pool, session, device, pool_size, event, ctx: gpu.ctx.cast()?, copied: copied.unwrap(), copies: 0, slots, size, pending: None, ready: None })
    }

    /// Moves captures along: collects a finished copy and starts the next. `offset` is where the game image begins.
    pub fn advance(&mut self, offset: [i32; 2]) -> Result<()> {
        if self.pending.is_some() && unsafe { self.copied.GetCompletedValue() } >= self.copies {
            let done = self.pending.take().unwrap();
            self.ready = Some(Frame { image: self.slots[done.slot].1.clone(), time: done.time });
        }
        if self.pending.is_some() {
            return Ok(());
        }
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else { return Ok(()) };
        let size = frame.ContentSize()?;
        if size != self.pool_size && size.Width > 0 && size.Height > 0 {
            self.pool_size = size;
            drop(frame);
            return self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, size);
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let [left, top] = offset;
        let region = D3D11_BOX {
            left: left as u32,
            top: top as u32,
            front: 0,
            right: (left + self.size[0] as i32).min(size.Width) as u32,
            bottom: (top + self.size[1] as i32).min(size.Height) as u32,
            back: 1,
        };
        self.copies += 1;
        let slot = self.copies as usize % SLOTS;
        unsafe {
            let texture: ID3D11Texture2D = access.GetInterface()?;
            self.ctx.CopySubresourceRegion(&self.slots[slot].0, 0, 0, 0, 0, &texture, 0, Some(&region));
            self.ctx.Signal(&self.copied, self.copies)?;
            self.ctx.Flush();
            self.copied.SetEventOnCompletion(self.copies, self.event)?;
        }
        self.pending = Some(Pending { slot, time: frame.SystemRelativeTime()?.Duration, _owner: frame });
        Ok(())
    }

    /// Newest finished frame, once.
    pub fn take(&mut self) -> Option<Frame> {
        self.ready.take()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The event handle is leaked on purpose: a late callback may still signal it.
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Offset of the client area inside the captured window image.
pub fn client_offset(hwnd: HWND, client: &RECT) -> [i32; 2] {
    let mut bounds = RECT::default();
    let ok = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut bounds).cast(), size_of::<RECT>() as u32) };
    if ok.is_err() {
        return [0, 0];
    }
    [(client.left - bounds.left).max(0), (client.top - bounds.top).max(0)]
}
