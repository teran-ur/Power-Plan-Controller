use windows::core::GUID;
use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HANDLE, HLOCAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
    HPOWERNOTIFY, POWERBROADCAST_SETTING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, SetTimer, DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE,
};

use crate::power::model::PowerPlanGuid;

/// Windows `GUID_POWERSCHEME_PERSONALITY` notification GUID.
pub const GUID_POWERSCHEME_PERSONALITY: GUID =
    GUID::from_u128(0x245d8541_3943_4422_b025_13a784f679b7);

/// Conservative fallback interval (15 seconds) for detecting external changes.
///
/// Uses in-process `PowerGetActiveScheme` rather than spawning `powercfg.exe`, so idle
/// overhead is negligible. Catches custom plans sharing the same power personality and
/// provides resilience if `RegisterPowerSettingNotification` fails.
pub const FALLBACK_CHECK_INTERVAL_MS: u32 = 15_000;

/// RAII guard for a Win32 power-setting notification registration.
pub struct PowerNotificationGuard {
    handle: HPOWERNOTIFY,
}

impl PowerNotificationGuard {
    /// Registers `hwnd` to receive `WM_POWERBROADCAST` notifications when the active
    /// Windows power-scheme personality changes.
    pub fn register(hwnd: HWND) -> Result<Self, String> {
        // SAFETY: `hwnd` is a valid window owned by this thread and
        // `GUID_POWERSCHEME_PERSONALITY` is a static constant.
        let handle = unsafe {
            RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &GUID_POWERSCHEME_PERSONALITY,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        }
        .map_err(|err| format!("failed to register power setting notification: {err}"))?;

        Ok(Self { handle })
    }
}

impl Drop for PowerNotificationGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is exclusively owned by this guard and unregistered once.
            unsafe {
                let _ = UnregisterPowerSettingNotification(self.handle);
            }
        }
    }
}

/// RAII guard for a Win32 window timer used as the conservative fallback check.
pub struct WindowTimerGuard {
    hwnd: HWND,
    id: usize,
}

impl WindowTimerGuard {
    /// Starts a periodic timer on `hwnd` with identifier `id` and period `interval_ms`.
    pub fn start(hwnd: HWND, id: usize, interval_ms: u32) -> Result<Self, String> {
        // SAFETY: `hwnd` is a valid window owned by this thread and `None` uses `WM_TIMER`.
        let timer = unsafe { SetTimer(Some(hwnd), id, interval_ms, None) };
        if timer == 0 {
            return Err("failed to start fallback check timer".to_string());
        }
        Ok(Self { hwnd, id })
    }
}

impl Drop for WindowTimerGuard {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: `self.hwnd` is still valid when the timer guard drops before the window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), self.id);
            }
        }
    }
}

/// Returns `true` when a `WM_POWERBROADCAST` message signals a power-scheme change.
pub fn is_power_scheme_broadcast(wparam: WPARAM, lparam: LPARAM) -> bool {
    if wparam.0 != PBT_POWERSETTINGCHANGE as usize || lparam.0 == 0 {
        return false;
    }

    let ptr = lparam.0 as *const POWERBROADCAST_SETTING;
    // SAFETY: For `PBT_POWERSETTINGCHANGE`, Windows guarantees `lparam` points to a valid
    // `POWERBROADCAST_SETTING` header for the duration of the window procedure call.
    let setting_guid = unsafe { std::ptr::addr_of!((*ptr).PowerSetting).read_unaligned() };
    setting_guid == GUID_POWERSCHEME_PERSONALITY
}

/// Formats a Win32 `GUID` into canonical lowercase `8-4-4-4-12` notation.
pub(crate) fn format_win32_guid(guid: &GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7],
    )
}

/// Queries the active Windows power scheme GUID directly via `PowerGetActiveScheme`.
///
/// Spawns no child process and immediately frees the buffer returned by Windows via `LocalFree`.
pub fn query_active_scheme_guid_native() -> Result<PowerPlanGuid, String> {
    let mut guid_ptr: *mut GUID = std::ptr::null_mut();

    // SAFETY: `guid_ptr` is a valid out-pointer; Windows allocates the returned `GUID`
    // with `LocalAlloc` when returning `ERROR_SUCCESS`.
    let err = unsafe { PowerGetActiveScheme(None, &mut guid_ptr) };
    if err != ERROR_SUCCESS {
        return Err(format!("PowerGetActiveScheme failed with error {}", err.0));
    }
    if guid_ptr.is_null() {
        return Err("PowerGetActiveScheme returned a null GUID pointer".to_string());
    }

    // SAFETY: `guid_ptr` is non-null and initialized by `PowerGetActiveScheme`; copy the
    // value and immediately release the OS-allocated memory with `LocalFree`.
    let guid = unsafe {
        let copy = *guid_ptr;
        let _ = LocalFree(Some(HLOCAL(guid_ptr.cast())));
        copy
    };

    PowerPlanGuid::parse(&format_win32_guid(&guid)).map_err(|parse_err| parse_err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::detector::{PowerCfgDetector, PowerPlanDetector};
    use crate::power::model::GUID_BALANCED;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };

    #[test]
    fn formats_win32_guid_canonically() {
        let balanced = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        assert_eq!(format_win32_guid(&balanced), GUID_BALANCED);
    }

    #[test]
    fn native_active_scheme_matches_powercfg() {
        let native_guid = query_active_scheme_guid_native().expect("native query succeeds");
        let cfg_active = PowerCfgDetector
            .active_scheme()
            .expect("powercfg query succeeds");
        assert_eq!(native_guid, cfg_active.guid);
    }

    #[test]
    fn registers_and_unregisters_power_notification_cleanly() {
        // SAFETY: Creates a temporary built-in STATIC window and destroys it after
        // dropping the notification guard.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Power Plan Controller Notify Test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .expect("create temporary window");

        let guard = PowerNotificationGuard::register(hwnd).expect("registration succeeds");
        drop(guard);

        // SAFETY: `hwnd` is valid and owned by this test.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
