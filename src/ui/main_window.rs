use std::cell::RefCell;
use std::sync::OnceLock;

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetSysColorBrush, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    COLOR_3DFACE, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HFONT,
    HGDIOBJ, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::{
    SS_CENTERIMAGE, SS_ETCHEDHORZ, SS_ICON, SS_LEFT, SS_REALSIZECONTROL,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, BST_UNCHECKED, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW,
    LoadCursorW, RegisterClassExW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, BM_SETCHECK, BN_CLICKED,
    BS_CHECKBOX, BS_PUSHBUTTON, BS_RADIOBUTTON, GWLP_USERDATA, IDC_ARROW, SPI_GETWORKAREA,
    STM_SETICON, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_DPICHANGED, WM_SETFONT, WM_TIMER, WNDCLASSEXW,
    WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::app::APP_NAME;
use crate::config::Settings;
use crate::power::model::{PowerPlanGuid, PowerPlanSnapshot};
use crate::windows::icons::IconLibrary;
use crate::windows::notifications;

/// Window timer identifier for the conservative external-change fallback check.
pub const FALLBACK_TIMER_ID: usize = 1;

const WINDOW_CLASS_NAME: windows::core::PCWSTR = w!("PowerPlanControllerMainWindow");
const WINDOW_STYLE_FLAGS: WINDOW_STYLE =
    WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

const ID_BTN_REFRESH: u16 = 1001;
const ID_BTN_MINIMISE: u16 = 1002;
const ID_BTN_EXIT: u16 = 1003;
const ID_BTN_CONTROL_PANEL: u16 = 1004;
const ID_BTN_CHANGE_ICON: u16 = 1005;
const ID_BTN_RESET_ICON: u16 = 1006;
const ID_CHK_START_MINIMIZED: u16 = 1101;
const ID_CHK_CLOSE_TO_TRAY: u16 = 1102;
const ID_CHK_START_WITH_WINDOWS: u16 = 1103;
const ID_PLAN_BASE: u16 = 2000;

const CLIENT_WIDTH_LOGICAL: i32 = 360;
const PADDING_LOGICAL: i32 = 16;
const SECTION_HEIGHT_LOGICAL: i32 = 16;
const ACTIVE_NAME_HEIGHT_LOGICAL: i32 = 24;
const ROW_HEIGHT_LOGICAL: i32 = 23;
const BUTTON_HEIGHT_LOGICAL: i32 = 27;
const DIVIDER_GAP_LOGICAL: i32 = 10;

/// Events emitted by the native Win32 main window to the application coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEvent {
    SelectPlanIndex(usize),
    Refresh,
    OpenPowerOptions,
    ChangeActivePlanIcon,
    ResetActivePlanIcon,
    MinimiseToTray,
    CloseRequested,
    ExitRequested,
    ToggleStartMinimized,
    ToggleCloseToTray,
    ToggleStartWithWindows,
    ExternalPowerChange,
    FallbackCheckTick,
    DpiChanged(u32),
}

struct OwnedFont(HFONT);

impl OwnedFont {
    fn create(point_size: i32, weight: i32, dpi: u32) -> Self {
        let height = -((point_size * dpi as i32 + 36) / 72);
        // SAFETY: `CreateFontW` accepts standard font parameters and returns an `HFONT`
        // owned by this wrapper (or null on failure, guarded in `Drop`).
        let font = unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                w!("Segoe UI"),
            )
        };
        Self(font)
    }

    fn as_wparam(&self) -> WPARAM {
        WPARAM(self.0 .0 as usize)
    }
}

impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is exclusively owned by this wrapper and deleted once.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct FontSet {
    section: OwnedFont,
    active: OwnedFont,
    body: OwnedFont,
}

impl FontSet {
    fn new(dpi: u32) -> Self {
        Self {
            section: OwnedFont::create(8, FW_SEMIBOLD.0 as i32, dpi),
            active: OwnedFont::create(11, FW_SEMIBOLD.0 as i32, dpi),
            body: OwnedFont::create(9, FW_NORMAL.0 as i32, dpi),
        }
    }
}

struct WindowState {
    events: RefCell<Vec<WindowEvent>>,
}

struct PlanControls {
    hwnds: Vec<HWND>,
    unlisted_label: Option<HWND>,
    empty_label: Option<HWND>,
    signature: Vec<(PowerPlanGuid, String)>,
}

impl PlanControls {
    fn destroy_all(&mut self) {
        for hwnd in self.hwnds.drain(..) {
            destroy_hwnd(hwnd);
        }
        if let Some(hwnd) = self.unlisted_label.take() {
            destroy_hwnd(hwnd);
        }
        if let Some(hwnd) = self.empty_label.take() {
            destroy_hwnd(hwnd);
        }
        self.signature.clear();
    }
}

fn destroy_hwnd(hwnd: HWND) {
    if !hwnd.is_invalid() {
        // SAFETY: `hwnd` is a valid child window owned by `MainWindow`.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// Scales a logical pixel dimension (96 DPI baseline) to the target window DPI.
pub(crate) fn scale_px(logical: i32, dpi: u32) -> i32 {
    let effective_dpi = if dpi == 0 { 96 } else { dpi };
    ((logical as i64 * effective_dpi as i64) + 48) as i32 / 96
}

fn module_instance() -> Result<HINSTANCE, String> {
    // SAFETY: Passing `None` returns the current executable's module handle.
    let module = unsafe { GetModuleHandleW(None) }
        .map_err(|err| format!("failed to query module handle: {err}"))?;
    Ok(HINSTANCE(module.0))
}

fn ensure_window_class_registered() -> Result<HINSTANCE, String> {
    let hinstance = module_instance()?;
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();

    let result = REGISTERED.get_or_init(|| {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        };
        // SAFETY: `icc` is fully initialized with the exact struct size.
        unsafe {
            let _ = InitCommonControlsEx(&icc);
        }

        // SAFETY: `IDC_ARROW` is a predefined system cursor ID.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|err| format!("failed to load standard arrow cursor: {err}"))?;
        // SAFETY: `COLOR_3DFACE` returns a shared system brush that must not be deleted.
        let background = unsafe { GetSysColorBrush(COLOR_3DFACE) };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: cursor,
            hbrBackground: background,
            lpszClassName: WINDOW_CLASS_NAME,
            ..Default::default()
        };

        // SAFETY: `wc` is fully initialized with a valid window procedure and static class name.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            return Err("failed to register main window class".to_string());
        }
        Ok(())
    });

    if let Err(err) = result {
        return Err(err.clone());
    }
    Ok(hinstance)
}

fn set_font(hwnd: HWND, font: &OwnedFont) {
    // SAFETY: `hwnd` is a valid control and `font` remains alive while assigned.
    unsafe {
        let _ = SendMessageW(hwnd, WM_SETFONT, Some(font.as_wparam()), Some(LPARAM(1)));
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let wide = HSTRING::from(text);
    // SAFETY: `hwnd` is valid and `wide` lives for the duration of `SetWindowTextW`.
    unsafe {
        let _ = SetWindowTextW(hwnd, &wide);
    }
}

fn set_checked(hwnd: HWND, checked: bool) {
    let state = if checked { BST_CHECKED } else { BST_UNCHECKED };
    // SAFETY: `hwnd` is a valid Win32 BUTTON control.
    unsafe {
        let _ = SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(state.0 as usize)), None);
    }
}

fn set_enabled(hwnd: HWND, enabled: bool) {
    // SAFETY: `hwnd` is a valid child window handle.
    unsafe {
        let _ = EnableWindow(hwnd, enabled);
    }
}

fn move_control(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    // SAFETY: `hwnd` is a valid child window; `SWP_NOZORDER | SWP_NOACTIVATE` preserves order.
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn create_child(
    class_name: windows::core::PCWSTR,
    text: &str,
    style: WINDOW_STYLE,
    id: usize,
    parent: HWND,
    hinstance: HINSTANCE,
) -> Result<HWND, String> {
    let wide_text = HSTRING::from(text);
    // SAFETY: `parent` and `hinstance` are valid, and `wide_text` outlives the call.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            &wide_text,
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style.0),
            0,
            0,
            10,
            10,
            Some(parent),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                id as *mut core::ffi::c_void,
            )),
            Some(hinstance),
            None,
        )
    }
    .map_err(|err| format!("failed to create child control '{text}': {err}"))
}

fn plan_signature(snapshot: &PowerPlanSnapshot) -> Vec<(PowerPlanGuid, String)> {
    snapshot
        .plans
        .iter()
        .map(|plan| (plan.guid.clone(), plan.name.clone()))
        .collect()
}

fn compute_window_outer_size(client_width: i32, client_height: i32) -> (i32, i32) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: client_width,
        bottom: client_height,
    };
    // SAFETY: `rect` is a valid mutable `RECT` representing the desired client area.
    unsafe {
        let _ = AdjustWindowRectEx(
            &mut rect,
            WINDOW_STYLE_FLAGS,
            false,
            WINDOW_EX_STYLE::default(),
        );
    }
    (rect.right - rect.left, rect.bottom - rect.top)
}

fn center_position(width: i32, height: i32) -> (i32, i32) {
    let mut work_area = RECT::default();
    // SAFETY: `work_area` is a valid writable `RECT`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work_area as *mut RECT).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() {
        let x = work_area.left + ((work_area.right - work_area.left) - width) / 2;
        let y = work_area.top + ((work_area.bottom - work_area.top) - height) / 2;
        (x.max(work_area.left), y.max(work_area.top))
    } else {
        (120, 120)
    }
}

/// Compact native Win32 utility window displaying the active plan, discovered plans,
/// and user preferences.
///
/// Ownership rule: `IconLibrary` must outlive `MainWindow` because `WM_SETICON`
/// stores borrowed `HICON` pointers on the window.
pub struct MainWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    state: Box<WindowState>,
    dpi: u32,
    fonts: FontSet,

    pic_active_icon: HWND,
    lbl_current_heading: HWND,
    lbl_active_plan: HWND,
    div_top: HWND,
    lbl_available_heading: HWND,
    plans: PlanControls,
    btn_change_icon: HWND,
    btn_reset_icon: HWND,
    btn_control_panel: HWND,
    div_mid: HWND,
    lbl_prefs_heading: HWND,
    chk_start_minimized: HWND,
    chk_close_to_tray: HWND,
    chk_start_with_windows: HWND,
    div_bot: HWND,
    btn_refresh: HWND,
    btn_minimise: HWND,
    btn_exit: HWND,
}

impl MainWindow {
    /// Creates the hidden native main window initialized from `snapshot`, `settings`, and `icons`.
    pub fn new(
        snapshot: &PowerPlanSnapshot,
        settings: &Settings,
        icons: &IconLibrary,
    ) -> Result<Self, String> {
        let hinstance = ensure_window_class_registered()?;
        let state = Box::new(WindowState {
            events: RefCell::new(Vec::new()),
        });
        let state_ptr = (&*state as *const WindowState) as *mut core::ffi::c_void;

        let title = HSTRING::from(APP_NAME);
        // SAFETY: `WINDOW_CLASS_NAME` was registered above, `title` lives for the call,
        // and `state_ptr` points to the heap-allocated `Box<WindowState>` cleared in `Drop`.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                WINDOW_CLASS_NAME,
                &title,
                WINDOW_STYLE_FLAGS,
                0,
                0,
                360,
                320,
                None,
                None,
                Some(hinstance),
                Some(state_ptr),
            )
        }
        .map_err(|err| format!("failed to create main window: {err}"))?;

        // SAFETY: `hwnd` is a valid window created above.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        }

        // SAFETY: `hwnd` is valid; fallback to 96 DPI if OS returns 0.
        let raw_dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi = if raw_dpi == 0 { 96 } else { raw_dpi };
        let fonts = FontSet::new(dpi);

        let pic_active_icon = create_child(
            w!("STATIC"),
            "",
            WINDOW_STYLE(SS_ICON.0 | SS_CENTERIMAGE.0 | SS_REALSIZECONTROL.0),
            0,
            hwnd,
            hinstance,
        )?;
        let lbl_current_heading = create_child(
            w!("STATIC"),
            "CURRENT POWER PLAN",
            WINDOW_STYLE(SS_LEFT.0),
            0,
            hwnd,
            hinstance,
        )?;
        let lbl_active_plan = create_child(
            w!("STATIC"),
            snapshot.active_display_name(),
            WINDOW_STYLE(SS_LEFT.0),
            0,
            hwnd,
            hinstance,
        )?;
        let div_top = create_child(
            w!("STATIC"),
            "",
            WINDOW_STYLE(SS_ETCHEDHORZ.0),
            0,
            hwnd,
            hinstance,
        )?;
        let lbl_available_heading = create_child(
            w!("STATIC"),
            "AVAILABLE POWER PLANS",
            WINDOW_STYLE(SS_LEFT.0),
            0,
            hwnd,
            hinstance,
        )?;
        let btn_change_icon = create_child(
            w!("BUTTON"),
            "Change Icon...",
            WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
            ID_BTN_CHANGE_ICON as usize,
            hwnd,
            hinstance,
        )?;
        let btn_reset_icon = create_child(
            w!("BUTTON"),
            "Reset Icon",
            WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
            ID_BTN_RESET_ICON as usize,
            hwnd,
            hinstance,
        )?;
        let btn_control_panel = create_child(
            w!("BUTTON"),
            "Power Options (Control Panel)",
            WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
            ID_BTN_CONTROL_PANEL as usize,
            hwnd,
            hinstance,
        )?;
        let div_mid = create_child(
            w!("STATIC"),
            "",
            WINDOW_STYLE(SS_ETCHEDHORZ.0),
            0,
            hwnd,
            hinstance,
        )?;
        let lbl_prefs_heading = create_child(
            w!("STATIC"),
            "PREFERENCES",
            WINDOW_STYLE(SS_LEFT.0),
            0,
            hwnd,
            hinstance,
        )?;
        let chk_start_minimized = create_child(
            w!("BUTTON"),
            "Start minimised to tray",
            WINDOW_STYLE(BS_CHECKBOX as u32 | WS_TABSTOP.0),
            ID_CHK_START_MINIMIZED as usize,
            hwnd,
            hinstance,
        )?;
        let chk_close_to_tray = create_child(
            w!("BUTTON"),
            "Close button minimises to tray",
            WINDOW_STYLE(BS_CHECKBOX as u32 | WS_TABSTOP.0),
            ID_CHK_CLOSE_TO_TRAY as usize,
            hwnd,
            hinstance,
        )?;
        let chk_start_with_windows = create_child(
            w!("BUTTON"),
            "Start with Windows",
            WINDOW_STYLE(BS_CHECKBOX as u32 | WS_TABSTOP.0),
            ID_CHK_START_WITH_WINDOWS as usize,
            hwnd,
            hinstance,
        )?;
        let div_bot = create_child(
            w!("STATIC"),
            "",
            WINDOW_STYLE(SS_ETCHEDHORZ.0),
            0,
            hwnd,
            hinstance,
        )?;
        let btn_refresh = create_child(
            w!("BUTTON"),
            "Refresh",
            WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
            ID_BTN_REFRESH as usize,
            hwnd,
            hinstance,
        )?;
        let btn_minimise = create_child(
            w!("BUTTON"),
            "Minimise to tray",
            WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
            ID_BTN_MINIMISE as usize,
            hwnd,
            hinstance,
        )?;
        let btn_exit = create_child(
            w!("BUTTON"),
            "Exit",
            WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
            ID_BTN_EXIT as usize,
            hwnd,
            hinstance,
        )?;

        let mut window = Self {
            hwnd,
            hinstance,
            state,
            dpi,
            fonts,
            pic_active_icon,
            lbl_current_heading,
            lbl_active_plan,
            div_top,
            lbl_available_heading,
            plans: PlanControls {
                hwnds: Vec::new(),
                unlisted_label: None,
                empty_label: None,
                signature: Vec::new(),
            },
            btn_change_icon,
            btn_reset_icon,
            btn_control_panel,
            div_mid,
            lbl_prefs_heading,
            chk_start_minimized,
            chk_close_to_tray,
            chk_start_with_windows,
            div_bot,
            btn_refresh,
            btn_minimise,
            btn_exit,
        };

        window.apply_fonts();
        window.update_snapshot(snapshot, icons, false);
        window.update_settings(settings);

        let (outer_w, outer_h) = window.outer_size();
        let (x, y) = center_position(outer_w, outer_h);
        // SAFETY: `window.hwnd` is valid; centers the hidden window before first show.
        unsafe {
            let _ = SetWindowPos(
                window.hwnd,
                None,
                x,
                y,
                outer_w,
                outer_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }

        Ok(window)
    }

    /// Returns the native Win32 handle of the main window.
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Shows and brings the main window to the foreground.
    pub fn show(&self) {
        // SAFETY: `self.hwnd` is a valid window owned by this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Hides the main window to the system tray without terminating the process.
    pub fn hide(&self) {
        // SAFETY: `self.hwnd` is a valid window owned by this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Updates displayed power plans, active label, busy state, and window/taskbar icons.
    pub fn update_snapshot(
        &mut self,
        snapshot: &PowerPlanSnapshot,
        icons: &IconLibrary,
        busy: bool,
    ) {
        set_text(self.lbl_active_plan, snapshot.active_display_name());

        let new_sig = plan_signature(snapshot);
        let unlisted_needed = !snapshot.plans.is_empty() && snapshot.active_plan().is_none();
        let unlisted_mismatch = unlisted_needed != self.plans.unlisted_label.is_some();

        if new_sig != self.plans.signature || unlisted_mismatch {
            self.plans.destroy_all();

            if snapshot.plans.is_empty() {
                if let Ok(lbl) = create_child(
                    w!("STATIC"),
                    "(No power plans discovered)",
                    WINDOW_STYLE(SS_LEFT.0),
                    0,
                    self.hwnd,
                    self.hinstance,
                ) {
                    set_font(lbl, &self.fonts.body);
                    self.plans.empty_label = Some(lbl);
                }
            } else {
                for (index, plan) in snapshot.plans.iter().enumerate() {
                    let control_id = usize::from(ID_PLAN_BASE) + index;
                    if let Ok(btn) = create_child(
                        w!("BUTTON"),
                        &plan.name,
                        WINDOW_STYLE(BS_RADIOBUTTON as u32 | WS_TABSTOP.0),
                        control_id,
                        self.hwnd,
                        self.hinstance,
                    ) {
                        set_font(btn, &self.fonts.body);
                        self.plans.hwnds.push(btn);
                    }
                }

                if unlisted_needed {
                    let text = format!("Active: {} (unlisted)", snapshot.active_display_name());
                    if let Ok(lbl) = create_child(
                        w!("STATIC"),
                        &text,
                        WINDOW_STYLE(SS_LEFT.0),
                        0,
                        self.hwnd,
                        self.hinstance,
                    ) {
                        set_font(lbl, &self.fonts.body);
                        self.plans.unlisted_label = Some(lbl);
                    }
                }
            }

            self.plans.signature = new_sig;
            self.relayout();
        } else if let Some(unlisted_hwnd) = self.plans.unlisted_label {
            set_text(
                unlisted_hwnd,
                &format!("Active: {} (unlisted)", snapshot.active_display_name()),
            );
        }

        for (btn_hwnd, plan) in self.plans.hwnds.iter().zip(snapshot.plans.iter()) {
            set_checked(*btn_hwnd, plan.is_active);
            set_enabled(*btn_hwnd, !busy);
        }
        set_enabled(self.btn_refresh, !busy);
        set_enabled(self.btn_change_icon, !busy);
        set_enabled(
            self.btn_reset_icon,
            !busy && icons.has_custom_icon(&snapshot.active.guid),
        );

        icons.apply_to_window_for_snapshot(self.hwnd, snapshot);
        let big_hicon = icons.window_big_hicon_for_snapshot(snapshot);
        // SAFETY: `self.pic_active_icon` is a valid `SS_ICON` static control owned by `self`,
        // and `big_hicon` remains valid inside `IconLibrary` while attached.
        unsafe {
            let _ = SendMessageW(
                self.pic_active_icon,
                STM_SETICON,
                Some(WPARAM(big_hicon.0 as usize)),
                None,
            );
        }
    }

    /// Synchronizes preference checkboxes with `settings`.
    pub fn update_settings(&self, settings: &Settings) {
        set_checked(self.chk_start_minimized, settings.start_minimized);
        set_checked(self.chk_close_to_tray, settings.close_to_tray);
        set_checked(self.chk_start_with_windows, settings.start_with_windows);
    }

    /// Updates DPI-scaled fonts and control layout after a `WM_DPICHANGED` event.
    pub fn apply_dpi_change(&mut self, new_dpi: u32) {
        if new_dpi == 0 || new_dpi == self.dpi {
            return;
        }
        self.dpi = new_dpi;
        self.fonts = FontSet::new(self.dpi);
        self.apply_fonts();
        self.relayout();
    }

    /// Drains all queued window events collected during message dispatch.
    pub fn drain_events(&self) -> Vec<WindowEvent> {
        std::mem::take(&mut *self.state.events.borrow_mut())
    }

    fn apply_fonts(&self) {
        set_font(self.lbl_current_heading, &self.fonts.section);
        set_font(self.lbl_active_plan, &self.fonts.active);
        set_font(self.lbl_available_heading, &self.fonts.section);
        for hwnd in &self.plans.hwnds {
            set_font(*hwnd, &self.fonts.body);
        }
        if let Some(hwnd) = self.plans.unlisted_label {
            set_font(hwnd, &self.fonts.body);
        }
        if let Some(hwnd) = self.plans.empty_label {
            set_font(hwnd, &self.fonts.body);
        }
        set_font(self.btn_change_icon, &self.fonts.body);
        set_font(self.btn_reset_icon, &self.fonts.body);
        set_font(self.btn_control_panel, &self.fonts.body);
        set_font(self.lbl_prefs_heading, &self.fonts.section);
        set_font(self.chk_start_minimized, &self.fonts.body);
        set_font(self.chk_close_to_tray, &self.fonts.body);
        set_font(self.chk_start_with_windows, &self.fonts.body);
        set_font(self.btn_refresh, &self.fonts.body);
        set_font(self.btn_minimise, &self.fonts.body);
        set_font(self.btn_exit, &self.fonts.body);
    }

    fn client_height(&self) -> i32 {
        let pad = scale_px(PADDING_LOGICAL, self.dpi);
        let sec = scale_px(SECTION_HEIGHT_LOGICAL, self.dpi);
        let active_h = scale_px(ACTIVE_NAME_HEIGHT_LOGICAL, self.dpi);
        let row_h = scale_px(ROW_HEIGHT_LOGICAL, self.dpi);
        let btn_h = scale_px(BUTTON_HEIGHT_LOGICAL, self.dpi);
        let gap = scale_px(DIVIDER_GAP_LOGICAL, self.dpi);

        let plan_rows = if self.plans.hwnds.is_empty() {
            1
        } else {
            self.plans.hwnds.len() as i32 + i32::from(self.plans.unlisted_label.is_some())
        };

        pad + sec
            + scale_px(2, self.dpi)
            + active_h
            + gap
            + 2
            + gap
            + sec
            + scale_px(4, self.dpi)
            + plan_rows * row_h
            + scale_px(8, self.dpi)
            + btn_h
            + scale_px(8, self.dpi)
            + btn_h
            + gap
            + 2
            + gap
            + sec
            + scale_px(4, self.dpi)
            + 3 * row_h
            + gap
            + 2
            + gap
            + btn_h
            + pad
    }

    fn outer_size(&self) -> (i32, i32) {
        let cw = scale_px(CLIENT_WIDTH_LOGICAL, self.dpi);
        let ch = self.client_height();
        compute_window_outer_size(cw, ch)
    }

    fn relayout(&self) {
        let pad = scale_px(PADDING_LOGICAL, self.dpi);
        let cw = scale_px(CLIENT_WIDTH_LOGICAL, self.dpi);
        let inner_w = cw - pad * 2;
        let sec = scale_px(SECTION_HEIGHT_LOGICAL, self.dpi);
        let active_h = scale_px(ACTIVE_NAME_HEIGHT_LOGICAL, self.dpi);
        let row_h = scale_px(ROW_HEIGHT_LOGICAL, self.dpi);
        let btn_h = scale_px(BUTTON_HEIGHT_LOGICAL, self.dpi);
        let gap = scale_px(DIVIDER_GAP_LOGICAL, self.dpi);

        let mut y = pad;
        let header_h = sec + scale_px(2, self.dpi) + active_h;
        let icon_size = scale_px(32, self.dpi);
        let icon_gap = scale_px(10, self.dpi);
        let text_x = pad + icon_size + icon_gap;
        let text_w = inner_w - icon_size - icon_gap;

        move_control(
            self.pic_active_icon,
            pad,
            y + (header_h - icon_size) / 2,
            icon_size,
            icon_size,
        );
        move_control(self.lbl_current_heading, text_x, y, text_w, sec);
        y += sec + scale_px(2, self.dpi);
        move_control(self.lbl_active_plan, text_x, y, text_w, active_h);
        y += active_h + gap;

        move_control(self.div_top, pad, y, inner_w, 2);
        y += 2 + gap;

        move_control(self.lbl_available_heading, pad, y, inner_w, sec);
        y += sec + scale_px(4, self.dpi);

        if let Some(empty_hwnd) = self.plans.empty_label {
            move_control(empty_hwnd, pad, y, inner_w, row_h);
            y += row_h;
        } else {
            for btn in &self.plans.hwnds {
                move_control(
                    *btn,
                    pad + scale_px(2, self.dpi),
                    y,
                    inner_w - scale_px(2, self.dpi),
                    row_h,
                );
                y += row_h;
            }
            if let Some(unlisted_hwnd) = self.plans.unlisted_label {
                move_control(
                    unlisted_hwnd,
                    pad + scale_px(2, self.dpi),
                    y,
                    inner_w - scale_px(2, self.dpi),
                    row_h,
                );
                y += row_h;
            }
        }
        y += scale_px(8, self.dpi);
        let change_icon_w = scale_px(118, self.dpi);
        let reset_icon_w = scale_px(94, self.dpi);
        let row_btn_gap = scale_px(8, self.dpi);
        move_control(self.btn_change_icon, pad, y, change_icon_w, btn_h);
        move_control(
            self.btn_reset_icon,
            pad + change_icon_w + row_btn_gap,
            y,
            reset_icon_w,
            btn_h,
        );
        y += btn_h + scale_px(8, self.dpi);
        move_control(
            self.btn_control_panel,
            pad,
            y,
            scale_px(190, self.dpi),
            btn_h,
        );
        y += btn_h + gap;

        move_control(self.div_mid, pad, y, inner_w, 2);
        y += 2 + gap;

        move_control(self.lbl_prefs_heading, pad, y, inner_w, sec);
        y += sec + scale_px(4, self.dpi);
        move_control(
            self.chk_start_minimized,
            pad + scale_px(2, self.dpi),
            y,
            inner_w - scale_px(2, self.dpi),
            row_h,
        );
        y += row_h;
        move_control(
            self.chk_close_to_tray,
            pad + scale_px(2, self.dpi),
            y,
            inner_w - scale_px(2, self.dpi),
            row_h,
        );
        y += row_h;
        move_control(
            self.chk_start_with_windows,
            pad + scale_px(2, self.dpi),
            y,
            inner_w - scale_px(2, self.dpi),
            row_h,
        );
        y += row_h + gap;

        move_control(self.div_bot, pad, y, inner_w, 2);
        y += 2 + gap;

        let refresh_w = scale_px(76, self.dpi);
        let exit_w = scale_px(64, self.dpi);
        let minimise_w = scale_px(116, self.dpi);
        let btn_gap = scale_px(8, self.dpi);

        move_control(self.btn_refresh, pad, y, refresh_w, btn_h);
        move_control(self.btn_exit, cw - pad - exit_w, y, exit_w, btn_h);
        move_control(
            self.btn_minimise,
            cw - pad - exit_w - btn_gap - minimise_w,
            y,
            minimise_w,
            btn_h,
        );

        let (outer_w, outer_h) = self.outer_size();
        // SAFETY: `self.hwnd` is valid; keeps current position and focus while fitting content.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                outer_w,
                outer_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

impl Drop for MainWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Clear `GWLP_USERDATA` before destroying the window so `wnd_proc`
            // cannot observe a dangling `WindowState` pointer during destruction messages.
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
        // `self.fonts` and `self.state` drop safely after the window is destroyed.
        let _ = &self.state;
    }
}

fn push_event(hwnd: HWND, event: WindowEvent) {
    // SAFETY: `GWLP_USERDATA` is either 0 (during teardown) or a valid pointer to
    // `MainWindow`'s heap-allocated `WindowState`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowState;
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` is non-null and guaranteed valid until `MainWindow::drop` clears it.
    let state = unsafe { &*ptr };
    state.events.borrow_mut().push(event);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let control_id = (wparam.0 & 0xFFFF) as u16;
            let notify_code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if notify_code == BN_CLICKED {
                match control_id {
                    ID_BTN_REFRESH => push_event(hwnd, WindowEvent::Refresh),
                    ID_BTN_CONTROL_PANEL => push_event(hwnd, WindowEvent::OpenPowerOptions),
                    ID_BTN_CHANGE_ICON => push_event(hwnd, WindowEvent::ChangeActivePlanIcon),
                    ID_BTN_RESET_ICON => push_event(hwnd, WindowEvent::ResetActivePlanIcon),
                    ID_BTN_MINIMISE => push_event(hwnd, WindowEvent::MinimiseToTray),
                    ID_BTN_EXIT => push_event(hwnd, WindowEvent::ExitRequested),
                    ID_CHK_START_MINIMIZED => push_event(hwnd, WindowEvent::ToggleStartMinimized),
                    ID_CHK_CLOSE_TO_TRAY => push_event(hwnd, WindowEvent::ToggleCloseToTray),
                    ID_CHK_START_WITH_WINDOWS => {
                        push_event(hwnd, WindowEvent::ToggleStartWithWindows)
                    }
                    id if id >= ID_PLAN_BASE => push_event(
                        hwnd,
                        WindowEvent::SelectPlanIndex((id - ID_PLAN_BASE) as usize),
                    ),
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            push_event(hwnd, WindowEvent::CloseRequested);
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_POWERBROADCAST => {
            if notifications::is_power_scheme_broadcast(wparam, lparam) {
                push_event(hwnd, WindowEvent::ExternalPowerChange);
                return LRESULT(1);
            }
            // SAFETY: Forwards unhandled power broadcasts to the default window procedure.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TIMER => {
            if wparam.0 == FALLBACK_TIMER_ID {
                push_event(hwnd, WindowEvent::FallbackCheckTick);
                return LRESULT(0);
            }
            // SAFETY: Forwards unhandled timers to the default window procedure.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            if lparam.0 != 0 {
                // SAFETY: Windows passes a valid `RECT` pointer in `lparam` for `WM_DPICHANGED`.
                let rect = unsafe { *(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            push_event(hwnd, WindowEvent::DpiChanged(new_dpi));
            LRESULT(0)
        }
        // SAFETY: Forwards all other messages to the default window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::model::{
        ActiveScheme, PlanCategory, PowerPlan, GUID_BALANCED, GUID_HIGH_PERFORMANCE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{ICON_BIG, ICON_SMALL, WM_GETICON};

    fn make_snapshot(active_balanced: bool) -> PowerPlanSnapshot {
        let balanced = PowerPlanGuid::parse(GUID_BALANCED).expect("valid");
        let high = PowerPlanGuid::parse(GUID_HIGH_PERFORMANCE).expect("valid");
        let active_guid = if active_balanced {
            balanced.clone()
        } else {
            high.clone()
        };
        let active_name = if active_balanced {
            "Balanced"
        } else {
            "High performance"
        };

        PowerPlanSnapshot {
            plans: vec![
                PowerPlan {
                    guid: balanced,
                    name: "Balanced".to_string(),
                    is_active: active_balanced,
                    category: PlanCategory::Balanced,
                },
                PowerPlan {
                    guid: high,
                    name: "High performance".to_string(),
                    is_active: !active_balanced,
                    category: PlanCategory::HighPerformance,
                },
            ],
            active: ActiveScheme {
                guid: active_guid,
                name: Some(active_name.to_string()),
            },
        }
    }

    #[test]
    fn scales_logical_pixels_for_common_windows_dpi() {
        assert_eq!(scale_px(100, 96), 100);
        assert_eq!(scale_px(100, 120), 125);
        assert_eq!(scale_px(100, 144), 150);
        assert_eq!(scale_px(100, 192), 200);
        assert_eq!(scale_px(100, 0), 100);
    }

    #[test]
    fn main_window_creates_updates_icons_and_drops_cleanly() {
        let icons = IconLibrary::load().expect("icon library loads");
        let settings = Settings::default();
        let snap_balanced = make_snapshot(true);
        let snap_high = make_snapshot(false);

        let mut window = MainWindow::new(&snap_balanced, &settings, &icons)
            .expect("main window creates cleanly");

        // SAFETY: `window.hwnd()` is a valid window owned by this test.
        let small_1 = unsafe {
            SendMessageW(
                window.hwnd(),
                WM_GETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                None,
            )
        }
        .0;
        let big_1 = unsafe {
            SendMessageW(
                window.hwnd(),
                WM_GETICON,
                Some(WPARAM(ICON_BIG as usize)),
                None,
            )
        }
        .0;
        assert_ne!(small_1, 0);
        assert_ne!(big_1, 0);

        window.update_snapshot(&snap_high, &icons, false);

        // SAFETY: `window.hwnd()` is still valid.
        let small_2 = unsafe {
            SendMessageW(
                window.hwnd(),
                WM_GETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                None,
            )
        }
        .0;
        let big_2 = unsafe {
            SendMessageW(
                window.hwnd(),
                WM_GETICON,
                Some(WPARAM(ICON_BIG as usize)),
                None,
            )
        }
        .0;
        assert_ne!(small_2, 0);
        assert_ne!(big_2, 0);
        assert_ne!(small_1, small_2);
        assert_ne!(big_1, big_2);

        window.update_settings(&Settings {
            start_minimized: false,
            close_to_tray: false,
            start_with_windows: false,
            ..Settings::default()
        });
        drop(window);
    }
}
