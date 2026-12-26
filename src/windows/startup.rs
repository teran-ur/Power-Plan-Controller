use std::path::Path;

use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "PowerPlanController";

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is exclusively owned by this guard and closed once.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

/// Quotes an executable path for safe invocation via the Windows `Run` registry key.
pub(crate) fn format_startup_command(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.display())
}

/// Returns `true` when the per-user Windows `Run` entry for Power Plan Controller exists.
///
/// Read-only: never creates or modifies registry keys.
pub fn is_launch_at_login_enabled() -> bool {
    let subkey = HSTRING::from(RUN_SUBKEY);
    let value_name = HSTRING::from(RUN_VALUE_NAME);
    let mut hkey = HKEY::default();

    // SAFETY: `subkey` is a valid NUL-terminated UTF-16 string and `hkey` is writable.
    let open_err =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_QUERY_VALUE, &mut hkey) };
    if open_err != ERROR_SUCCESS {
        return false;
    }
    let guard = RegKeyGuard(hkey);

    // SAFETY: `guard.0` is open with `KEY_QUERY_VALUE` and passing `None` for the data
    // buffer queries existence without writing.
    let query_err = unsafe { RegQueryValueExW(guard.0, &value_name, None, None, None, None) };
    query_err == ERROR_SUCCESS
}

/// Adds or removes the per-user `HKCU\...\Run` entry for Power Plan Controller.
///
/// Called only when the user explicitly toggles the "Start with Windows" preference.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let subkey = HSTRING::from(RUN_SUBKEY);
    let value_name = HSTRING::from(RUN_VALUE_NAME);

    if !enabled {
        let mut hkey = HKEY::default();
        // SAFETY: `subkey` is valid UTF-16 and `hkey` is writable.
        let open_err =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_SET_VALUE, &mut hkey) };
        if open_err == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if open_err != ERROR_SUCCESS {
            return Err(format!(
                "failed to open Windows startup registry key (error {})",
                open_err.0
            ));
        }
        let guard = RegKeyGuard(hkey);

        // SAFETY: `guard.0` is open with `KEY_SET_VALUE` and `value_name` is valid UTF-16.
        let delete_err = unsafe { RegDeleteValueW(guard.0, &value_name) };
        if delete_err == ERROR_SUCCESS || delete_err == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        return Err(format!(
            "failed to remove Windows startup entry (error {})",
            delete_err.0
        ));
    }

    let exe_path = std::env::current_exe()
        .map_err(|err| format!("failed to locate current executable: {err}"))?;
    let command = format_startup_command(&exe_path);
    let wide_units: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_slice: &[u8] =
        // SAFETY: `wide_units` is an initialized contiguous slice of `u16` values;
        // reinterpreting as bytes with `len * 2` is aligned and valid for reading.
        unsafe { std::slice::from_raw_parts(wide_units.as_ptr().cast::<u8>(), wide_units.len() * 2) };

    let mut hkey = HKEY::default();
    // SAFETY: `subkey` is valid UTF-16 and `hkey` is writable.
    let create_err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &subkey,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if create_err != ERROR_SUCCESS {
        return Err(format!(
            "failed to open/create Windows startup registry key (error {})",
            create_err.0
        ));
    }
    let guard = RegKeyGuard(hkey);

    // SAFETY: `guard.0` is open with `KEY_SET_VALUE`, `value_name` is valid UTF-16,
    // and `byte_slice` holds a NUL-terminated UTF-16 `REG_SZ` payload.
    let set_err = unsafe { RegSetValueExW(guard.0, &value_name, None, REG_SZ, Some(byte_slice)) };
    if set_err != ERROR_SUCCESS {
        return Err(format!(
            "failed to write Windows startup entry (error {})",
            set_err.0
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn quotes_executable_paths_with_spaces() {
        let path = PathBuf::from(r"C:\Program Files\Power Plan Controller\PowerPlanController.exe");
        assert_eq!(
            format_startup_command(&path),
            r#""C:\Program Files\Power Plan Controller\PowerPlanController.exe""#
        );
    }
}
