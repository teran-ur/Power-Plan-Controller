use std::error::Error;
use std::fmt;
use std::mem::ManuallyDrop;

use tray_icon::Icon as TrayImage;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, GetSystemMetrics, SendMessageW, HICON, ICON_BIG,
    ICON_SMALL, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
};

use crate::power::model::{PlanCategory, PowerPlanSnapshot};

const ICO_BALANCED: &[u8] = include_bytes!("../../assets/icons/balanced.ico");
const ICO_POWER_SAVER: &[u8] = include_bytes!("../../assets/icons/power-saver.ico");
const ICO_HIGH_PERFORMANCE: &[u8] = include_bytes!("../../assets/icons/high-performance.ico");
const ICO_ULTIMATE_PERFORMANCE: &[u8] =
    include_bytes!("../../assets/icons/ultimate-performance.ico");
const ICO_DEFAULT: &[u8] = include_bytes!("../../assets/icons/default.ico");

/// Version parameter required by Win32 `CreateIconFromResourceEx` (`0x00030000`).
const ICON_RESOURCE_VERSION: u32 = 0x0003_0000;

/// Errors produced when parsing `.ico` resources or creating Win32 `HICON` handles.
#[derive(Debug)]
pub enum IconError {
    InvalidIcoFormat(&'static str),
    EmptyIconDirectory,
    Win32CreateFailed(windows::core::Error),
}

impl fmt::Display for IconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIcoFormat(reason) => write!(f, "invalid ICO format: {reason}"),
            Self::EmptyIconDirectory => write!(f, "ICO file contains no icon entries"),
            Self::Win32CreateFailed(err) => write!(f, "failed to create Win32 icon handle: {err}"),
        }
    }
}

impl Error for IconError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Win32CreateFailed(err) => Some(err),
            _ => None,
        }
    }
}

/// A parsed image entry inside a Windows `.ico` container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IcoEntry<'a> {
    pub width: u32,
    pub height: u32,
    pub data: &'a [u8],
}

/// Parses an `.ico` container into bounds-checked image slices without unsafe code.
pub fn parse_ico_entries(bytes: &[u8]) -> Result<Vec<IcoEntry<'_>>, IconError> {
    if bytes.len() < 6 {
        return Err(IconError::InvalidIcoFormat("header truncated"));
    }

    let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
    let resource_type = u16::from_le_bytes([bytes[2], bytes[3]]);
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;

    if reserved != 0 || resource_type != 1 {
        return Err(IconError::InvalidIcoFormat("unexpected ICONDIR header"));
    }
    if count == 0 {
        return Err(IconError::EmptyIconDirectory);
    }

    let dir_end = 6usize
        .checked_add(
            count
                .checked_mul(16)
                .ok_or(IconError::InvalidIcoFormat("directory size overflow"))?,
        )
        .ok_or(IconError::InvalidIcoFormat("directory offset overflow"))?;
    if bytes.len() < dir_end {
        return Err(IconError::InvalidIcoFormat("directory truncated"));
    }

    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let off = 6 + index * 16;
        let raw_w = bytes[off];
        let raw_h = bytes[off + 1];
        let width = if raw_w == 0 { 256 } else { u32::from(raw_w) };
        let height = if raw_h == 0 { 256 } else { u32::from(raw_h) };

        let bytes_in_res = u32::from_le_bytes([
            bytes[off + 8],
            bytes[off + 9],
            bytes[off + 10],
            bytes[off + 11],
        ]) as usize;
        let image_offset = u32::from_le_bytes([
            bytes[off + 12],
            bytes[off + 13],
            bytes[off + 14],
            bytes[off + 15],
        ]) as usize;

        if bytes_in_res == 0 {
            return Err(IconError::InvalidIcoFormat("empty image entry"));
        }
        let image_end = image_offset
            .checked_add(bytes_in_res)
            .ok_or(IconError::InvalidIcoFormat("image range overflow"))?;
        if image_end > bytes.len() {
            return Err(IconError::InvalidIcoFormat("image data truncated"));
        }

        entries.push(IcoEntry {
            width,
            height,
            data: &bytes[image_offset..image_end],
        });
    }

    Ok(entries)
}

/// Selects the best `.ico` entry for `target_size`.
///
/// Prefers an exact width match, otherwise the smallest entry larger than
/// `target_size`, otherwise the largest available entry.
pub fn select_best_entry<'a>(
    entries: &'a [IcoEntry<'a>],
    target_size: u32,
) -> Option<&'a IcoEntry<'a>> {
    if let Some(exact) = entries.iter().find(|entry| entry.width == target_size) {
        return Some(exact);
    }

    if let Some(larger) = entries
        .iter()
        .filter(|entry| entry.width >= target_size)
        .min_by_key(|entry| entry.width)
    {
        return Some(larger);
    }

    entries.iter().max_by_key(|entry| entry.width)
}

/// RAII owner for a native Win32 `HICON` created via `CreateIconFromResourceEx`.
///
/// Automatically destroys the handle on drop unless ownership is explicitly
/// transferred via [`OwnedIcon::into_raw`].
struct OwnedIcon(HICON);

impl OwnedIcon {
    /// Borrows the underlying handle without transferring ownership.
    fn as_raw(&self) -> HICON {
        self.0
    }

    /// Transfers ownership of the underlying `HICON` to the caller (e.g., `tray-icon`).
    fn into_raw(self) -> HICON {
        let this = ManuallyDrop::new(self);
        this.0
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is exclusively owned by this `OwnedIcon` and destroyed once.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

fn system_metric_or_default(
    metric: windows::Win32::UI::WindowsAndMessaging::SYSTEM_METRICS_INDEX,
    fallback: u32,
) -> u32 {
    // SAFETY: `GetSystemMetrics` has no pointer preconditions and accepts any metric enum value.
    let value = unsafe { GetSystemMetrics(metric) };
    if value > 0 {
        value as u32
    } else {
        fallback
    }
}

fn create_hicon_from_ico(
    ico_bytes: &[u8],
    width: u32,
    height: u32,
) -> Result<OwnedIcon, IconError> {
    let entries = parse_ico_entries(ico_bytes)?;
    let entry =
        select_best_entry(&entries, width.max(height)).ok_or(IconError::EmptyIconDirectory)?;

    // SAFETY: `entry.data` is a bounds-checked slice from a valid `.ico` container
    // (either a 32-bpp DIB or a PNG payload) and lives for the duration of this call.
    let handle = unsafe {
        CreateIconFromResourceEx(
            entry.data,
            true,
            ICON_RESOURCE_VERSION,
            width as i32,
            height as i32,
            LR_DEFAULTCOLOR,
        )
    }
    .map_err(IconError::Win32CreateFailed)?;

    Ok(OwnedIcon(handle))
}

struct CategoryIcons {
    tray: TrayImage,
    window_small: OwnedIcon,
    window_big: OwnedIcon,
}

impl CategoryIcons {
    fn from_ico(
        ico_bytes: &[u8],
        small_size: (u32, u32),
        big_size: (u32, u32),
    ) -> Result<Self, IconError> {
        // Tray icon gets its own dedicated HICON because `tray_icon::Icon::from_handle`
        // assumes ownership and destroys the handle inside its own `Drop`.
        let tray_hicon = create_hicon_from_ico(ico_bytes, small_size.0, small_size.1)?;
        let tray = TrayImage::from_handle(tray_hicon.into_raw().0 as isize);

        let window_small = create_hicon_from_ico(ico_bytes, small_size.0, small_size.1)?;
        let window_big = create_hicon_from_ico(ico_bytes, big_size.0, big_size.1)?;

        Ok(Self {
            tray,
            window_small,
            window_big,
        })
    }
}

/// Holds loaded native icons for every [`PlanCategory`] for the lifetime of the app.
///
/// Ownership rule: `IconLibrary` must outlive any window passed to
/// [`IconLibrary::apply_to_window`] because Win32 stores `WM_SETICON` handles
/// without copying them.
pub struct IconLibrary {
    balanced: CategoryIcons,
    power_saver: CategoryIcons,
    high_performance: CategoryIcons,
    ultimate_performance: CategoryIcons,
    custom: CategoryIcons,
}

impl IconLibrary {
    /// Loads the embedded icon family for the current system small and large icon sizes.
    ///
    /// Falls back to `default.ico` if a specific category asset fails to instantiate;
    /// returns `Err` only if the default icon itself cannot be created.
    pub fn load() -> Result<Self, IconError> {
        let small_size = (
            system_metric_or_default(SM_CXSMICON, 16),
            system_metric_or_default(SM_CYSMICON, 16),
        );
        let big_size = (
            system_metric_or_default(SM_CXICON, 32),
            system_metric_or_default(SM_CYICON, 32),
        );

        let load_or_default = |bytes: &[u8]| -> Result<CategoryIcons, IconError> {
            CategoryIcons::from_ico(bytes, small_size, big_size)
                .or_else(|_| CategoryIcons::from_ico(ICO_DEFAULT, small_size, big_size))
        };

        Ok(Self {
            balanced: load_or_default(ICO_BALANCED)?,
            power_saver: load_or_default(ICO_POWER_SAVER)?,
            high_performance: load_or_default(ICO_HIGH_PERFORMANCE)?,
            ultimate_performance: load_or_default(ICO_ULTIMATE_PERFORMANCE)?,
            custom: CategoryIcons::from_ico(ICO_DEFAULT, small_size, big_size)?,
        })
    }

    fn get(&self, category: PlanCategory) -> &CategoryIcons {
        match category {
            PlanCategory::Balanced => &self.balanced,
            PlanCategory::PowerSaver => &self.power_saver,
            PlanCategory::HighPerformance => &self.high_performance,
            PlanCategory::UltimatePerformance => &self.ultimate_performance,
            PlanCategory::Custom => &self.custom,
        }
    }

    /// Returns a cheap `Arc`-cloned tray icon for `category`.
    pub fn tray_icon(&self, category: PlanCategory) -> TrayImage {
        self.get(category).tray.clone()
    }

    /// Applies the small (title bar) and large (taskbar / Alt+Tab) icons for `category`
    /// to `hwnd` via `WM_SETICON`.
    ///
    /// Callers must ensure `self` outlives `hwnd` (or clears the window icons first).
    pub fn apply_to_window(&self, hwnd: HWND, category: PlanCategory) {
        if hwnd.is_invalid() {
            return;
        }
        let icons = self.get(category);
        // SAFETY: `hwnd` is checked non-null and both `HICON` handles remain owned and
        // valid inside `self` while attached to the window.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(icons.window_small.as_raw().0 as isize)),
            );
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(icons.window_big.as_raw().0 as isize)),
            );
        }
    }

    /// Determines the icon category representing the active plan in `snapshot`.
    pub fn category_for_snapshot(snapshot: &PowerPlanSnapshot) -> PlanCategory {
        snapshot
            .active_plan()
            .map(|plan| plan.category)
            .unwrap_or_else(|| {
                PlanCategory::from_plan(&snapshot.active.guid, snapshot.active_display_name())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WM_GETICON, WS_OVERLAPPEDWINDOW,
    };

    const ICO_APP: &[u8] = include_bytes!("../../assets/icons/app.ico");

    #[test]
    fn all_embedded_ico_assets_contain_required_resolutions() {
        let assets = [
            ("app.ico", ICO_APP),
            ("default.ico", ICO_DEFAULT),
            ("balanced.ico", ICO_BALANCED),
            ("power-saver.ico", ICO_POWER_SAVER),
            ("high-performance.ico", ICO_HIGH_PERFORMANCE),
            ("ultimate-performance.ico", ICO_ULTIMATE_PERFORMANCE),
        ];

        for (name, bytes) in assets {
            let entries = parse_ico_entries(bytes).expect(name);
            let sizes: Vec<(u32, u32)> = entries.iter().map(|e| (e.width, e.height)).collect();
            assert_eq!(
                sizes,
                vec![(16, 16), (32, 32), (48, 48), (256, 256)],
                "unexpected frame sizes in {name}"
            );
        }
    }

    #[test]
    fn selects_best_entry_for_target_size() {
        let entries = parse_ico_entries(ICO_BALANCED).expect("valid balanced.ico");
        assert_eq!(select_best_entry(&entries, 16).map(|e| e.width), Some(16));
        assert_eq!(select_best_entry(&entries, 24).map(|e| e.width), Some(32));
        assert_eq!(select_best_entry(&entries, 32).map(|e| e.width), Some(32));
        assert_eq!(select_best_entry(&entries, 48).map(|e| e.width), Some(48));
        assert_eq!(select_best_entry(&entries, 96).map(|e| e.width), Some(256));
        assert_eq!(select_best_entry(&entries, 512).map(|e| e.width), Some(256));
    }

    #[test]
    fn rejects_invalid_or_truncated_ico_data() {
        assert!(parse_ico_entries(&[]).is_err());
        assert!(parse_ico_entries(&[0, 0, 2, 0, 1, 0]).is_err()); // wrong type (CUR)
        assert!(parse_ico_entries(&[0, 0, 1, 0, 0, 0]).is_err()); // zero entries
        assert!(parse_ico_entries(&[0, 0, 1, 0, 1, 0, 16, 16]).is_err()); // truncated dir
    }

    #[test]
    fn applies_and_updates_window_icons_for_all_categories() {
        let library = IconLibrary::load().expect("icon library loads");

        // SAFETY: Creates a temporary message-less built-in STATIC window for WM_SETICON testing
        // and destroys it before `library` is dropped.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Power Plan Controller Icon Test"),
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
        .expect("create temporary test window");

        let categories = [
            PlanCategory::Balanced,
            PlanCategory::PowerSaver,
            PlanCategory::HighPerformance,
            PlanCategory::UltimatePerformance,
            PlanCategory::Custom,
        ];

        for category in categories {
            library.apply_to_window(hwnd, category);

            let expected_small = library.get(category).window_small.as_raw().0 as isize;
            let expected_big = library.get(category).window_big.as_raw().0 as isize;

            // SAFETY: `hwnd` is a valid window owned by this test until `DestroyWindow` below.
            let actual_small =
                unsafe { SendMessageW(hwnd, WM_GETICON, Some(WPARAM(ICON_SMALL as usize)), None) }
                    .0;
            let actual_big =
                unsafe { SendMessageW(hwnd, WM_GETICON, Some(WPARAM(ICON_BIG as usize)), None) }.0;

            assert_eq!(actual_small, expected_small);
            assert_eq!(actual_big, expected_big);
            assert_ne!(actual_small, 0);
            assert_ne!(actual_big, 0);
        }

        // SAFETY: `hwnd` is valid and destroyed before `library` goes out of scope.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
