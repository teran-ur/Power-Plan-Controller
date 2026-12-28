pub mod icons;
pub mod notifications;
pub mod startup;

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, IsDialogMessageW, IsWindowVisible, MessageBoxW, PostQuitMessage,
    TranslateMessage, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MESSAGEBOX_STYLE,
    MSG,
};

/// Owns a named Windows mutex enforcing single-instance execution.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Attempts to acquire a named mutex.
    ///
    /// Returns `Ok(None)` when another instance already owns a mutex with `name`.
    pub fn acquire(name: &str) -> Result<Option<Self>, String> {
        let wide_name = HSTRING::from(name);
        // SAFETY: `wide_name` is a valid NUL-terminated UTF-16 string and no
        // security attributes pointer is passed.
        let handle = unsafe { CreateMutexW(None, false, &wide_name) }
            .map_err(|err| format!("failed to create single-instance mutex: {err}"))?;

        // SAFETY: Called immediately after `CreateMutexW` on the same thread to
        // distinguish creating a new mutex from opening an existing one.
        let last_error = unsafe { GetLastError() };
        if last_error == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` is a valid handle returned by `CreateMutexW` above
            // and is not referenced again after closing.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Ok(None);
        }

        Ok(Some(Self { handle }))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is exclusively owned by this guard and closed once on drop.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Enables Per-Monitor V2 DPI awareness when not already set by the embedded manifest.
pub fn enable_dpi_awareness() {
    // SAFETY: `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` is a predefined OS constant;
    // failing here simply means awareness was already configured by the app manifest.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn show_message_box(owner: Option<HWND>, title: &str, message: &str, style: MESSAGEBOX_STYLE) {
    let wide_title = HSTRING::from(title);
    let wide_message = HSTRING::from(message);
    // SAFETY: Both `wide_title` and `wide_message` are valid NUL-terminated UTF-16
    // strings that live for the duration of the modal `MessageBoxW` call.
    unsafe {
        let _ = MessageBoxW(owner, &wide_message, &wide_title, style);
    }
}

/// Displays a native Windows error message box.
pub fn show_error_dialog(title: &str, message: &str) {
    show_message_box(
        None,
        title,
        message,
        MB_OK | MB_SETFOREGROUND | MB_ICONERROR,
    );
}

/// Displays a native Windows informational message box.
#[allow(dead_code)]
pub fn show_info_dialog(title: &str, message: &str) {
    show_message_box(
        None,
        title,
        message,
        MB_OK | MB_SETFOREGROUND | MB_ICONINFORMATION,
    );
}

/// Runs the blocking native Win32 message loop for the current thread.
///
/// When `dialog_hwnd` is visible, routes keyboard navigation messages through
/// `IsDialogMessageW` for standard Tab/Arrow/Space/Enter handling.
/// Calls `on_after_dispatch` after each message so queued events can be processed
/// without polling on a timer.
pub fn run_message_loop<F>(
    dialog_hwnd: Option<HWND>,
    mut on_after_dispatch: F,
) -> Result<(), String>
where
    F: FnMut(),
{
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a valid, writable `MSG` on the stack and `None` retrieves
        // messages for all windows owned by the current thread.
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if status.0 == -1 {
            return Err("Win32 GetMessageW failed".to_string());
        }
        if status.0 == 0 {
            break;
        }

        let handled_by_dialog = match dialog_hwnd {
            Some(hwnd) if !hwnd.is_invalid() => {
                // SAFETY: `hwnd` is a valid window owned by this thread and `msg` was
                // populated by `GetMessageW`.
                unsafe { IsWindowVisible(hwnd).as_bool() && IsDialogMessageW(hwnd, &msg).as_bool() }
            }
            _ => false,
        };

        if !handled_by_dialog {
            // SAFETY: `msg` was populated by a successful `GetMessageW` call above.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        on_after_dispatch();
    }
    Ok(())
}

/// Posts `WM_QUIT` to terminate the current thread's message loop cleanly.
pub fn request_quit() {
    // SAFETY: `PostQuitMessage` has no pointer invariants and always targets the
    // calling thread's message queue.
    unsafe { PostQuitMessage(0) };
}

/// Opens Windows Control Panel's Power Options page (`Microsoft.PowerOptions`).
pub fn open_power_options_control_panel() -> Result<(), String> {
    std::process::Command::new("control.exe")
        .args(["/name", "Microsoft.PowerOptions"])
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to open Control Panel Power Options: {err}"))
}

/// Opens a native Windows file picker for selecting a `.ico` or `.png` icon file.
pub fn pick_icon_file(owner: HWND, plan_name: &str) -> Option<std::path::PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let filter: Vec<u16> =
        "Icon and PNG files (*.ico;*.png)\0*.ico;*.png\0Windows Icons (*.ico)\0*.ico\0PNG Images (*.png)\0*.png\0\0"
            .encode_utf16()
            .collect();
    let title = HSTRING::from(format!("Choose Icon for {plan_name}"));
    let mut file_buf = vec![0u16; 4096];

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    // SAFETY: All pointers in `ofn` (`filter`, `file_buf`, `title`) are valid,
    // NUL-terminated UTF-16 buffers that outlive the modal `GetOpenFileNameW` call.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
    if !ok {
        return None;
    }

    let len = file_buf
        .iter()
        .position(|&ch| ch == 0)
        .unwrap_or(file_buf.len());
    if len == 0 {
        return None;
    }
    Some(std::path::PathBuf::from(String::from_utf16_lossy(
        &file_buf[..len],
    )))
}
