use crate::cursor::draw_on;
use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PWSTR};

#[derive(Clone, PartialEq)]
pub struct App {
    pub hwnd: isize,
    pub title: String,
    pub path: String,
    /// Lowercase executable name, the key of a game profile.
    pub exe: String,
}

pub fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn process_path(hwnd: HWND) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id(hwnd)).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        result.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// FiveM puts the game build in its executable name; dropping it keeps one profile across servers.
fn profile_key(file: &str) -> String {
    let name = file.to_lowercase();
    if let Some(rest) = name.strip_prefix("fivem_b") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        return format!("fivem{rest}");
    }
    name
}

/// None for the desktop, the taskbar and our own windows, which make no sense to scale.
pub fn describe(hwnd: HWND) -> Option<App> {
    let mut class = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    let class = String::from_utf16_lossy(&class[..len]);
    if ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&class.as_str()) || process_id(hwnd) == std::process::id() {
        return None;
    }
    let path = process_path(hwnd)?;
    let exe = profile_key(path.rsplit('\\').next().unwrap_or_default());
    Some(App { hwnd: hwnd.0 as isize, title: title(hwnd), path, exe })
}

pub fn list() -> Vec<App> {
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let found = unsafe { &mut *(lparam.0 as *mut Vec<App>) };
        unsafe {
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast::<c_void>(), 4);
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
            if !IsWindowVisible(hwnd).as_bool() || cloaked != 0 || style & WS_EX_TOOLWINDOW.0 != 0 || owned {
                return true.into();
            }
        }
        if let Some(app) = describe(hwnd)
            && !app.title.is_empty()
        {
            found.push(app);
        }
        true.into()
    }
    let mut found: Vec<App> = Vec::new();
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    // Z-order changes on every click, so sort to keep rows from jumping under the pointer.
    found.sort_by(|a, b| (&a.exe, a.hwnd).cmp(&(&b.exe, b.hwnd)));
    found
}

/// Straight-alpha RGBA icon of an executable, 32x32.
pub fn icon(path: &str) -> Option<Vec<u8>> {
    const SIZE: i32 = 32;
    unsafe {
        let mut info = SHFILEINFOW::default();
        let found = SHGetFileInfoW(&HSTRING::from(path), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
        if found == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let layers = draw_on(info.hIcon, SIZE, SIZE, 0x00).and_then(|b| Ok((b, draw_on(info.hIcon, SIZE, SIZE, 0xff)?)));
        let _ = DestroyIcon(info.hIcon);
        let (black, white) = layers.ok()?;
        let mut out = Vec::with_capacity(black.len());
        for (b, w) in black.chunks_exact(4).zip(white.chunks_exact(4)) {
            let alpha = (255 - (0..3).map(|c| w[c] as i32 - b[c] as i32).max().unwrap()).clamp(0, 255);
            let straight = |c: usize| if alpha == 0 { 0 } else { (b[c] as i32 * 255 / alpha).min(255) as u8 };
            out.extend_from_slice(&[straight(2), straight(1), straight(0), alpha as u8]);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::profile_key;

    #[test]
    fn fivem_builds_share_a_profile() {
        assert_eq!(profile_key("FiveM_b3889_GTAProcess.exe"), "fivem_gtaprocess.exe");
        assert_eq!(profile_key("FiveM_GTAProcess.exe"), "fivem_gtaprocess.exe");
        assert_eq!(profile_key("Game.exe"), "game.exe");
    }
}
