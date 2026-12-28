use crate::icon;
use crate::live::{Command, Shared, State};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const EVENT: u32 = WM_APP + 1;
const NOTICE: u32 = WM_APP + 2;
const OPEN: usize = 1;
const STOP: usize = 2;
const EXIT: usize = 3;
const CLASS: PCWSTR = w!("dlss6_tray");

/// winit's class plus our title; the title alone would also match an Explorer folder named DLSS6.
pub fn panel_window() -> Option<HWND> {
    unsafe { FindWindowW(w!("Window Class"), w!("DLSS6")) }.ok()
}

pub fn show_panel() {
    if let Some(hwnd) = panel_window() {
        unsafe {
            let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

pub fn hide_panel() {
    if let Some(hwnd) = panel_window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Balloon telling, once, that closing the panel keeps the app running.
pub fn announce() {
    unsafe {
        if let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, CLASS, None) {
            let _ = PostMessageW(Some(hwnd), NOTICE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Waits for the engine to give the cursor back, then ends the process.
pub fn exit(shared: &Shared) -> ! {
    shared.quit.store(true, Ordering::Relaxed);
    for _ in 0..100 {
        if shared.done.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    unsafe {
        if let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, CLASS, None) {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
        }
    }
    std::process::exit(0)
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn write(target: &mut [u16], text: &str) {
    for (slot, c) in target.iter_mut().zip(text.encode_utf16().chain([0])) {
        *slot = c;
    }
}

fn add_icon(hwnd: HWND) {
    let mut entry = data(hwnd);
    entry.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    entry.uCallbackMessage = EVENT;
    write(&mut entry.szTip, "DLSS6");
    unsafe {
        entry.hIcon = CreateIconFromResourceEx(&icon::dib(32), true, 0x00030000, 32, 32, LR_DEFAULTCOLOR).unwrap_or_default();
        let _ = Shell_NotifyIconW(NIM_ADD, &entry);
    }
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let shared = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared;
        if shared.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let shared = &*shared;
        match (msg, lparam.0 as u32) {
            (EVENT, WM_LBUTTONUP) => show_panel(),
            (EVENT, WM_RBUTTONUP) => {
                let Ok(menu) = CreatePopupMenu() else { return LRESULT(0) };
                let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Abrir painel"));
                if shared.status().state != State::Idle {
                    let _ = AppendMenuW(menu, MF_STRING, STOP, w!("Parar de escalar"));
                }
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(menu, MF_STRING, EXIT, w!("Sair"));
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                // Without focus the menu would not close when clicking elsewhere.
                let _ = SetForegroundWindow(hwnd);
                let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None);
                let _ = DestroyMenu(menu);
                match choice.0 as usize {
                    OPEN => show_panel(),
                    STOP => shared.send(Command::Stop),
                    EXIT => exit(shared),
                    _ => {}
                }
            }
            (NOTICE, _) => {
                let mut entry = data(hwnd);
                entry.uFlags = NIF_INFO;
                write(&mut entry.szInfoTitle, "O DLSS6 continua aberto");
                write(&mut entry.szInfo, "Os atalhos seguem funcionando. Clique no ícone pra abrir o painel ou sair.");
                let _ = Shell_NotifyIconW(NIM_MODIFY, &entry);
            }
            // Explorer restarted and forgot every icon.
            _ if msg == RegisterWindowMessageW(w!("TaskbarCreated")) => add_icon(hwnd),
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        LRESULT(0)
    }
}

pub fn spawn(shared: Arc<Shared>) {
    std::thread::spawn(move || unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(tray_proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() });
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE::default(), CLASS, w!("DLSS6 tray"), WINDOW_STYLE::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(module.into()), None) else { return };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Arc::into_raw(shared) as isize);
        add_icon(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}
