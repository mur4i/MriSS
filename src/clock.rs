use std::sync::OnceLock;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::*;
use windows::core::Result;

/// Ticks per second of the 100 ns clock used everywhere, the same one capture timestamps use.
pub const SECOND: i64 = 10_000_000;

pub fn now() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut f = 0;
        unsafe { QueryPerformanceFrequency(&mut f).unwrap() };
        f
    });
    let mut count = 0;
    unsafe { QueryPerformanceCounter(&mut count).unwrap() };
    (count as i128 * SECOND as i128 / frequency as i128) as i64
}

pub struct Timer(pub HANDLE);

impl Timer {
    pub fn new() -> Result<Self> {
        Ok(Self(unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)? }))
    }

    pub fn arm(&self, due: i64) -> Result<()> {
        let relative = -(due - now()).max(1);
        unsafe { SetWaitableTimer(self.0, &relative, 0, None, None, false) }
    }

    pub fn sleep_until(&self, due: i64) -> Result<()> {
        if due > now() {
            self.arm(due)?;
            unsafe { WaitForSingleObject(self.0, INFINITE) };
        }
        Ok(())
    }
}
