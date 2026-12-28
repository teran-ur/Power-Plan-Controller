use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};

use crate::app::APP_NAME;
use crate::power::model::{PowerPlanGuid, PowerPlanSnapshot};

pub const MENU_ID_OPEN: &str = "ppc.action.open";
pub const MENU_ID_POWER_OPTIONS: &str = "ppc.action.power_options";
pub const MENU_ID_REFRESH: &str = "ppc.action.refresh";
pub const MENU_ID_EXIT: &str = "ppc.action.exit";
const MENU_ID_PLAN_PREFIX: &str = "ppc.plan.";

/// Maximum UTF-16 code units allowed in Windows `NOTIFYICONDATAW.szTip` excluding NUL.
const MAX_TOOLTIP_UTF16_UNITS: usize = 127;

/// Parsed user command emitted from the system tray context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    SelectPlan(PowerPlanGuid),
    Open,
    OpenPowerOptions,
    Refresh,
    Exit,
}

/// Builds the stable menu item ID representing a power plan GUID.
pub fn plan_menu_id(guid: &PowerPlanGuid) -> String {
    format!("{MENU_ID_PLAN_PREFIX}{}", guid.as_str())
}

/// Parses a `muda` menu item ID back into a typed [`TrayCommand`].
pub fn parse_menu_id(id: &str) -> Option<TrayCommand> {
    match id {
        MENU_ID_OPEN => Some(TrayCommand::Open),
        MENU_ID_POWER_OPTIONS => Some(TrayCommand::OpenPowerOptions),
        MENU_ID_REFRESH => Some(TrayCommand::Refresh),
        MENU_ID_EXIT => Some(TrayCommand::Exit),
        other => other
            .strip_prefix(MENU_ID_PLAN_PREFIX)
            .and_then(|raw_guid| PowerPlanGuid::parse(raw_guid).ok())
            .map(TrayCommand::SelectPlan),
    }
}

/// Formats the tray icon tooltip, clamping safely to Windows' 127 UTF-16 unit limit.
pub fn format_tooltip(snapshot: &PowerPlanSnapshot) -> String {
    let full = format!("{APP_NAME} — {}", snapshot.active_display_name());
    if full.encode_utf16().count() <= MAX_TOOLTIP_UTF16_UNITS {
        return full;
    }

    let ellipsis = '…';
    let budget = MAX_TOOLTIP_UTF16_UNITS.saturating_sub(ellipsis.len_utf16());
    let mut truncated = String::new();
    let mut used = 0usize;

    for ch in full.chars() {
        let ch_units = ch.len_utf16();
        if used + ch_units > budget {
            break;
        }
        truncated.push(ch);
        used += ch_units;
    }
    truncated.push(ellipsis);
    truncated
}

/// Constructs the native tray context menu reflecting the confirmed `snapshot`.
///
/// When `busy` is `true`, plan entries and `Refresh` are temporarily disabled to
/// prevent overlapping switch requests while preserving `Open` and `Exit`.
pub fn build_tray_menu(
    snapshot: &PowerPlanSnapshot,
    busy: bool,
) -> Result<Menu, tray_icon::menu::Error> {
    let menu = Menu::new();

    let header = MenuItem::new(APP_NAME, false, None);
    menu.append(&header)?;
    menu.append(&PredefinedMenuItem::separator())?;

    if snapshot.plans.is_empty() {
        let empty = MenuItem::new("(No power plans found)", false, None);
        menu.append(&empty)?;
    } else {
        for plan in &snapshot.plans {
            let item = CheckMenuItem::with_id(
                plan_menu_id(&plan.guid),
                &plan.name,
                !busy,
                plan.is_active,
                None,
            );
            menu.append(&item)?;
        }

        if snapshot.active_plan().is_none() {
            let unlisted = MenuItem::new(
                format!("Active: {} (unlisted)", snapshot.active_display_name()),
                false,
                None,
            );
            menu.append(&unlisted)?;
        }
    }

    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&MenuItem::with_id(MENU_ID_OPEN, "Open", true, None))?;
    menu.append(&MenuItem::with_id(
        MENU_ID_POWER_OPTIONS,
        "Power Options...",
        true,
        None,
    ))?;
    menu.append(&MenuItem::with_id(MENU_ID_REFRESH, "Refresh", !busy, None))?;
    menu.append(&MenuItem::with_id(MENU_ID_EXIT, "Exit", true, None))?;

    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::model::{ActiveScheme, PlanCategory, PowerPlan, GUID_BALANCED};

    fn make_snapshot(active_name: &str) -> PowerPlanSnapshot {
        let guid = PowerPlanGuid::parse(GUID_BALANCED).expect("valid");
        PowerPlanSnapshot {
            plans: vec![PowerPlan {
                guid: guid.clone(),
                name: active_name.to_string(),
                is_active: true,
                category: PlanCategory::Balanced,
            }],
            active: ActiveScheme {
                guid,
                name: Some(active_name.to_string()),
            },
        }
    }

    #[test]
    fn menu_id_round_trips_for_plans_and_actions() {
        let guid = PowerPlanGuid::parse(GUID_BALANCED).expect("valid");
        let plan_id = plan_menu_id(&guid);
        assert_eq!(parse_menu_id(&plan_id), Some(TrayCommand::SelectPlan(guid)));
        assert_eq!(parse_menu_id(MENU_ID_OPEN), Some(TrayCommand::Open));
        assert_eq!(
            parse_menu_id(MENU_ID_POWER_OPTIONS),
            Some(TrayCommand::OpenPowerOptions)
        );
        assert_eq!(parse_menu_id(MENU_ID_REFRESH), Some(TrayCommand::Refresh));
        assert_eq!(parse_menu_id(MENU_ID_EXIT), Some(TrayCommand::Exit));
        assert_eq!(parse_menu_id("ppc.plan.invalid-guid"), None);
        assert_eq!(parse_menu_id("ppc.unknown"), None);
    }

    #[test]
    fn tooltip_formats_normally_and_clamps_utf16_length() {
        let normal = format_tooltip(&make_snapshot("Balanced"));
        assert_eq!(normal, "Power Plan Controller — Balanced");
        assert!(normal.encode_utf16().count() <= MAX_TOOLTIP_UTF16_UNITS);

        let long_ascii = "A".repeat(200);
        let clamped_ascii = format_tooltip(&make_snapshot(&long_ascii));
        assert!(clamped_ascii.ends_with('…'));
        assert!(clamped_ascii.encode_utf16().count() <= MAX_TOOLTIP_UTF16_UNITS);

        // Surrogate-pair emoji characters occupy 2 UTF-16 code units each.
        let long_unicode = "🔋".repeat(100);
        let clamped_unicode = format_tooltip(&make_snapshot(&long_unicode));
        assert!(clamped_unicode.ends_with('…'));
        assert!(clamped_unicode.encode_utf16().count() <= MAX_TOOLTIP_UTF16_UNITS);
    }
}
