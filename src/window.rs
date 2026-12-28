use crate::gpu::{Gpu, Handle, Screen, Tex};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, Result, w};

const BUFFERS: usize = 3;

pub struct Surface {
    pub hwnd: HWND,
    swapchain: IDXGISwapChain3,
    screen: Screen,
    /// Swap chains refuse shader writes, so frames are drawn here and copied.
    canvases: Vec<Tex>,
    pub size: [u32; 2],
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_DESTROY && unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 == 0 {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

impl Surface {
    fn create(gpu: &Gpu, title: &str, ex: WINDOW_EX_STYLE, style: WINDOW_STYLE, rect: RECT, size: [u32; 2]) -> Result<Self> {
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = w!("dlss6_window");
            // Fails harmlessly when already registered.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                ex,
                class,
                &HSTRING::from(title),
                style,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(instance),
                None,
            )?;
            if ex.contains(WS_EX_LAYERED) {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            }
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size[0],
                Height: size[1],
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: BUFFERS as u32,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let mut screen = Screen::new(gpu)?;
            let swapchain: IDXGISwapChain3 = gpu.factory.CreateSwapChainForHwnd(&screen.queue, hwnd, &desc, None, None)?.cast()?;
            gpu.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            let mut canvases = Vec::new();
            for i in 0..BUFFERS as u32 {
                let canvas = gpu.texture(size[0], size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?;
                screen.add(gpu, &canvas.raw, swapchain.GetBuffer(i)?)?;
                canvases.push(canvas);
            }
            Ok(Self { hwnd, swapchain, screen, canvases, size })
        }
    }

    /// Click-through topmost layer covering a monitor; input keeps going to the game below.
    pub fn overlay(gpu: &Gpu, monitor: RECT) -> Result<Self> {
        let ex = WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let size = [(monitor.right - monitor.left) as u32, (monitor.bottom - monitor.top) as u32];
        Self::create(gpu, "dlss6 overlay", ex, WS_POPUP, monitor, size)
    }

    pub fn window(gpu: &Gpu, title: &str, size: [u32; 2]) -> Result<Self> {
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rect = RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 };
        unsafe { AdjustWindowRectEx(&mut rect, style, false, WINDOW_EX_STYLE::default())? };
        let rect = RECT { left: 80, top: 60, right: 80 + rect.right - rect.left, bottom: 60 + rect.bottom - rect.top };
        let surface = Self::create(gpu, title, WINDOW_EX_STYLE::default(), style, rect, size)?;
        unsafe { let _ = ShowWindow(surface.hwnd, SW_SHOW); }
        Ok(surface)
    }

    pub fn show(&self, visible: bool) {
        unsafe {
            if visible {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    fn index(&self) -> usize {
        unsafe { self.swapchain.GetCurrentBackBufferIndex() as usize }
    }

    /// Where the next frame is drawn, once the screen is done with it.
    pub fn target(&self) -> &Handle {
        let index = self.index();
        self.screen.wait(index);
        &self.canvases[index].uav[0]
    }

    pub fn present(&mut self, gpu: &Gpu) -> Result<()> {
        let index = self.index();
        self.screen.copy(gpu, index, &self.canvases[index].raw)?;
        unsafe { self.swapchain.Present(0, DXGI_PRESENT(0)).ok()? };
        self.screen.mark(index)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.screen.wait_all();
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }
}

/// Runs pending window messages; returns false on WM_QUIT.
pub fn pump(mut on_hotkey: impl FnMut(i32)) -> bool {
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        match msg.message {
            WM_QUIT => return false,
            WM_HOTKEY => on_hotkey(msg.wParam.0 as i32),
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
    true
}

pub fn find_by_title(needle: &str) -> Option<HWND> {
    let needle = needle.to_lowercase();
    crate::apps::list().into_iter().find(|a| a.title.to_lowercase().contains(&needle)).map(|a| HWND(a.hwnd as _))
}
