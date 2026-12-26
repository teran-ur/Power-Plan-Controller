use std::error::Error;
use std::fmt;

use tray_icon::{BadIcon, TrayIcon, TrayIconBuilder};
use windows::Win32::Foundation::HWND;

use crate::power::PowerPlanSnapshot;
use crate::windows::icons::IconLibrary;

pub mod menu;

const TRAY_ICON_ID: &str = "power-plan-controller";

/// Errors produced when creating or updating the system tray icon and menu.
#[derive(Debug)]
pub enum TrayError {
    Tray(tray_icon::Error),
    Icon(BadIcon),
    Menu(tray_icon::menu::Error),
}

impl fmt::Display for TrayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tray(err) => write!(f, "tray icon error: {err}"),
            Self::Icon(err) => write!(f, "tray icon image error: {err}"),
            Self::Menu(err) => write!(f, "tray menu error: {err}"),
        }
    }
}

impl Error for TrayError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Tray(err) => Some(err),
            Self::Icon(err) => Some(err),
            Self::Menu(err) => Some(err),
        }
    }
}

impl From<tray_icon::Error> for TrayError {
    fn from(err: tray_icon::Error) -> Self {
        Self::Tray(err)
    }
}

impl From<BadIcon> for TrayError {
    fn from(err: BadIcon) -> Self {
        Self::Icon(err)
    }
}

impl From<tray_icon::menu::Error> for TrayError {
    fn from(err: tray_icon::menu::Error) -> Self {
        Self::Menu(err)
    }
}

/// Manages the application's notification-area icon, tooltip, and context menu.
pub struct TrayController {
    tray_icon: TrayIcon,
}

impl TrayController {
    /// Creates the system tray icon initialized from `snapshot` and `icons`.
    pub fn new(snapshot: &PowerPlanSnapshot, icons: &IconLibrary) -> Result<Self, TrayError> {
        let category = IconLibrary::category_for_snapshot(snapshot);
        let tray_menu = menu::build_tray_menu(snapshot, false)?;
        let tooltip = menu::format_tooltip(snapshot);

        let tray_icon = TrayIconBuilder::new()
            .with_id(TRAY_ICON_ID)
            .with_menu(Box::new(tray_menu))
            .with_icon(icons.tray_icon(category))
            .with_tooltip(tooltip)
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .build()?;

        icons.apply_to_window(HWND(tray_icon.window_handle()), category);

        Ok(Self { tray_icon })
    }

    /// Synchronizes the tray icon, host window icon, context menu, and tooltip with `snapshot`.
    pub fn update(
        &self,
        snapshot: &PowerPlanSnapshot,
        icons: &IconLibrary,
        busy: bool,
    ) -> Result<(), TrayError> {
        let category = IconLibrary::category_for_snapshot(snapshot);
        let tray_menu = menu::build_tray_menu(snapshot, busy)?;
        self.tray_icon.set_icon(Some(icons.tray_icon(category)))?;
        icons.apply_to_window(HWND(self.tray_icon.window_handle()), category);
        self.tray_icon.set_menu(Some(Box::new(tray_menu)));
        self.tray_icon
            .set_tooltip(Some(menu::format_tooltip(snapshot)))?;
        Ok(())
    }
}
