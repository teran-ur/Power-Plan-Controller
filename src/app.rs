use std::fmt::Write as _;
use std::process::ExitCode;

use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

use crate::config;
use crate::power::model::PowerPlanGuid;
use crate::power::{PowerPlanController, PowerPlanSnapshot};
use crate::tray::menu::{self, TrayCommand};
use crate::tray::TrayController;
use crate::ui::{MainWindow, WindowEvent, FALLBACK_TIMER_ID};
use crate::windows::icons::IconLibrary;
use crate::windows::notifications::{
    self, PowerNotificationGuard, WindowTimerGuard, FALLBACK_CHECK_INTERVAL_MS,
};
use crate::windows::{self, startup, SingleInstanceGuard};

/// Application display name used in window titles, tray tooltips, and diagnostics.
pub const APP_NAME: &str = "Power Plan Controller";

const SINGLE_INSTANCE_MUTEX: &str = "Local\\PowerPlanController_SingleInstance";
const USAGE: &str = "Usage: PowerPlanController [--list | --switch <GUID>]";

#[derive(Debug, PartialEq, Eq)]
enum AppAction {
    RunTray,
    ShowSnapshot,
    SwitchPlan(String),
}

/// Parses command-line arguments (excluding the executable path).
fn parse_args<I, S>(args: I) -> Result<AppAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    match iter.next() {
        None => Ok(AppAction::RunTray),
        Some(flag) if flag.as_ref() == "--list" => {
            if iter.next().is_some() {
                return Err(USAGE.to_string());
            }
            Ok(AppAction::ShowSnapshot)
        }
        Some(flag) if flag.as_ref() == "--switch" => {
            let Some(guid) = iter.next() else {
                return Err(USAGE.to_string());
            };
            if iter.next().is_some() {
                return Err(USAGE.to_string());
            }
            Ok(AppAction::SwitchPlan(guid.as_ref().to_string()))
        }
        Some(_) => Err(USAGE.to_string()),
    }
}

/// Formats a detected power-plan snapshot for CLI verification output.
fn format_snapshot(snapshot: &PowerPlanSnapshot) -> String {
    let mut output = String::new();
    let _ = writeln!(output, "{APP_NAME} v{}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(
        output,
        "Active power plan: {} ({})",
        snapshot.active_display_name(),
        snapshot.active.guid
    );

    if snapshot.active_plan().is_none() {
        let _ = writeln!(
            output,
            "Note: active power plan GUID is not present in the discovered plan list."
        );
    }

    let _ = writeln!(output, "Available power plans:");
    if snapshot.plans.is_empty() {
        let _ = writeln!(output, "  (no power plans discovered)");
    } else {
        for plan in &snapshot.plans {
            let marker = if plan.is_active { '*' } else { ' ' };
            let _ = writeln!(
                output,
                "  {marker} {} ({}) [{}]",
                plan.name,
                plan.guid,
                plan.category.label()
            );
        }
    }

    output
}

/// Synchronizes all visible status surfaces with the confirmed `snapshot`.
fn sync_all_surfaces(
    snapshot: &PowerPlanSnapshot,
    tray: &TrayController,
    main_window: &mut MainWindow,
    icons: &IconLibrary,
    busy: bool,
) {
    let _ = tray.update(snapshot, icons, busy);
    main_window.update_snapshot(snapshot, icons, busy);
}

fn handle_switch_plan(
    guid: &PowerPlanGuid,
    controller: &PowerPlanController,
    tray: &TrayController,
    main_window: &mut MainWindow,
    icons: &IconLibrary,
    current_snapshot: &mut PowerPlanSnapshot,
) {
    if *guid == current_snapshot.active.guid {
        // Re-sync native check/radio controls after click.
        if let Ok(fresh) = controller.snapshot() {
            *current_snapshot = fresh;
        }
        sync_all_surfaces(current_snapshot, tray, main_window, icons, false);
        return;
    }

    sync_all_surfaces(current_snapshot, tray, main_window, icons, true);
    match controller.switch_to(guid) {
        Ok(confirmed) => {
            *current_snapshot = confirmed;
            sync_all_surfaces(current_snapshot, tray, main_window, icons, false);
        }
        Err(err) => {
            if let Ok(fresh) = controller.snapshot() {
                *current_snapshot = fresh;
            }
            sync_all_surfaces(current_snapshot, tray, main_window, icons, false);
            windows::show_error_dialog(APP_NAME, &format!("Failed to switch power plan:\n\n{err}"));
        }
    }
}

fn handle_refresh(
    controller: &PowerPlanController,
    tray: &TrayController,
    main_window: &mut MainWindow,
    icons: &IconLibrary,
    current_snapshot: &mut PowerPlanSnapshot,
    show_error: bool,
) {
    match controller.snapshot() {
        Ok(fresh) => {
            *current_snapshot = fresh;
            sync_all_surfaces(current_snapshot, tray, main_window, icons, false);
        }
        Err(err) => {
            if show_error {
                windows::show_error_dialog(
                    APP_NAME,
                    &format!("Failed to refresh power plans:\n\n{err}"),
                );
            }
        }
    }
}

fn should_show_window_on_launch(settings: &config::Settings, is_first_launch: bool) -> bool {
    is_first_launch || !settings.start_minimized
}

fn save_settings_with_feedback(settings: &config::Settings) {
    if let Err(err) = config::settings::save(settings) {
        windows::show_error_dialog(APP_NAME, &format!("Failed to save preferences:\n\n{err}"));
    }
}

fn handle_open_power_options() {
    if let Err(err) = windows::open_power_options_control_panel() {
        windows::show_error_dialog(APP_NAME, &format!("Failed to open Power Options:\n\n{err}"));
    }
}

fn run_tray() -> ExitCode {
    windows::enable_dpi_awareness();

    let _instance_guard = match SingleInstanceGuard::acquire(SINGLE_INSTANCE_MUTEX) {
        Ok(Some(guard)) => guard,
        Ok(None) => return ExitCode::SUCCESS,
        Err(err) => {
            windows::show_error_dialog(
                APP_NAME,
                &format!("Failed to initialize single-instance lock:\n\n{err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    let loaded = config::settings::load_with_status();
    let is_first_launch = loaded.is_first_launch;
    let mut settings = loaded.settings;
    // Reconcile the launch-at-login checkbox with the real Windows registry state
    // without modifying the registry during startup.
    settings.start_with_windows = startup::is_launch_at_login_enabled();

    // Load icons before creating any window or tray handle so Rust's reverse drop order
    // guarantees `IconLibrary` outlives every handle referencing its `HICON`s.
    let mut icons = match IconLibrary::load() {
        Ok(icons) => icons,
        Err(err) => {
            windows::show_error_dialog(
                APP_NAME,
                &format!("Failed to load application icons:\n\n{err}"),
            );
            return ExitCode::FAILURE;
        }
    };
    icons.load_custom_overrides(&settings);

    let controller = PowerPlanController::with_powercfg();
    let mut current_snapshot = match controller.snapshot() {
        Ok(snapshot) => snapshot,
        Err(err) => {
            windows::show_error_dialog(
                APP_NAME,
                &format!("Failed to detect Windows power plans:\n\n{err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    let mut main_window = match MainWindow::new(&current_snapshot, &settings, &icons) {
        Ok(window) => window,
        Err(err) => {
            windows::show_error_dialog(
                APP_NAME,
                &format!("Failed to create main window:\n\n{err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    if should_show_window_on_launch(&settings, is_first_launch) {
        main_window.show();
    }
    if is_first_launch {
        let _ = config::settings::save(&settings);
    }

    // Event-driven power-setting notifications plus conservative 15s native fallback.
    // Registration failure degrades gracefully rather than crashing startup.
    let _power_notify = PowerNotificationGuard::register(main_window.hwnd()).ok();
    let _fallback_timer = WindowTimerGuard::start(
        main_window.hwnd(),
        FALLBACK_TIMER_ID,
        FALLBACK_CHECK_INTERVAL_MS,
    )
    .ok();

    let tray = match TrayController::new(&current_snapshot, &icons) {
        Ok(tray) => tray,
        Err(err) => {
            windows::show_error_dialog(
                APP_NAME,
                &format!("Failed to create system tray icon:\n\n{err}"),
            );
            return ExitCode::FAILURE;
        }
    };

    let mut exiting = false;
    let main_hwnd = main_window.hwnd();

    let loop_result = windows::run_message_loop(Some(main_hwnd), || {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let Some(command) = menu::parse_menu_id(event.id.as_ref()) else {
                continue;
            };

            match command {
                TrayCommand::SelectPlan(guid) => handle_switch_plan(
                    &guid,
                    &controller,
                    &tray,
                    &mut main_window,
                    &icons,
                    &mut current_snapshot,
                ),
                TrayCommand::Refresh => handle_refresh(
                    &controller,
                    &tray,
                    &mut main_window,
                    &icons,
                    &mut current_snapshot,
                    true,
                ),
                TrayCommand::Open => {
                    handle_refresh(
                        &controller,
                        &tray,
                        &mut main_window,
                        &icons,
                        &mut current_snapshot,
                        false,
                    );
                    main_window.show();
                }
                TrayCommand::OpenPowerOptions => handle_open_power_options(),
                TrayCommand::Exit => {
                    exiting = true;
                    windows::request_quit();
                }
            }
        }

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if exiting {
                continue;
            }
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                handle_refresh(
                    &controller,
                    &tray,
                    &mut main_window,
                    &icons,
                    &mut current_snapshot,
                    false,
                );
                main_window.show();
            }
        }

        for event in main_window.drain_events() {
            if exiting {
                continue;
            }
            match event {
                WindowEvent::SelectPlanIndex(index) => {
                    let target_guid = current_snapshot
                        .plans
                        .get(index)
                        .map(|plan| plan.guid.clone());
                    if let Some(guid) = target_guid {
                        handle_switch_plan(
                            &guid,
                            &controller,
                            &tray,
                            &mut main_window,
                            &icons,
                            &mut current_snapshot,
                        );
                    }
                }
                WindowEvent::Refresh => handle_refresh(
                    &controller,
                    &tray,
                    &mut main_window,
                    &icons,
                    &mut current_snapshot,
                    true,
                ),
                WindowEvent::OpenPowerOptions => handle_open_power_options(),
                WindowEvent::ChangeActivePlanIcon => {
                    let guid = current_snapshot.active.guid.clone();
                    if let Some(path) = windows::pick_icon_file(
                        main_window.hwnd(),
                        current_snapshot.active_display_name(),
                    ) {
                        match std::fs::read(&path) {
                            Ok(bytes) => match icons.set_custom_icon(guid.clone(), &bytes) {
                                Ok((normalized_ico, _retired)) => {
                                    sync_all_surfaces(
                                        &current_snapshot,
                                        &tray,
                                        &mut main_window,
                                        &icons,
                                        false,
                                    );
                                    match config::settings::save_custom_icon_bytes(
                                        guid.as_str(),
                                        &normalized_ico,
                                    ) {
                                        Ok(filename) => {
                                            settings
                                                .custom_icons
                                                .insert(guid.as_str().to_string(), filename);
                                            save_settings_with_feedback(&settings);
                                        }
                                        Err(err) => {
                                            windows::show_error_dialog(
                                                APP_NAME,
                                                &format!("Failed to store custom icon:\n\n{err}"),
                                            );
                                        }
                                    }
                                    // `_retired` drops here after all HICON references are replaced.
                                }
                                Err(err) => {
                                    windows::show_error_dialog(
                                        APP_NAME,
                                        &format!("Failed to load selected icon:\n\n{err}"),
                                    );
                                }
                            },
                            Err(err) => {
                                windows::show_error_dialog(
                                    APP_NAME,
                                    &format!("Failed to read icon file:\n\n{err}"),
                                );
                            }
                        }
                    }
                }
                WindowEvent::ResetActivePlanIcon => {
                    let guid = current_snapshot.active.guid.clone();
                    let _retired = icons.remove_custom_icon(&guid);
                    if let Some(old_file) = settings.custom_icons.remove(guid.as_str()) {
                        config::settings::remove_custom_icon_file(&old_file);
                    }
                    sync_all_surfaces(&current_snapshot, &tray, &mut main_window, &icons, false);
                    save_settings_with_feedback(&settings);
                    // `_retired` drops here after all HICON references are replaced.
                }
                WindowEvent::MinimiseToTray => main_window.hide(),
                WindowEvent::CloseRequested => {
                    if settings.close_to_tray {
                        main_window.hide();
                    } else {
                        exiting = true;
                        windows::request_quit();
                    }
                }
                WindowEvent::ExitRequested => {
                    exiting = true;
                    windows::request_quit();
                }
                WindowEvent::ToggleStartMinimized => {
                    settings.start_minimized = !settings.start_minimized;
                    main_window.update_settings(&settings);
                    save_settings_with_feedback(&settings);
                }
                WindowEvent::ToggleCloseToTray => {
                    settings.close_to_tray = !settings.close_to_tray;
                    main_window.update_settings(&settings);
                    save_settings_with_feedback(&settings);
                }
                WindowEvent::ToggleStartWithWindows => {
                    let desired = !settings.start_with_windows;
                    match startup::set_launch_at_login(desired) {
                        Ok(()) => {
                            settings.start_with_windows = desired;
                            main_window.update_settings(&settings);
                            save_settings_with_feedback(&settings);
                        }
                        Err(err) => {
                            main_window.update_settings(&settings);
                            windows::show_error_dialog(
                                APP_NAME,
                                &format!("Failed to update Windows startup setting:\n\n{err}"),
                            );
                        }
                    }
                }
                WindowEvent::ExternalPowerChange => handle_refresh(
                    &controller,
                    &tray,
                    &mut main_window,
                    &icons,
                    &mut current_snapshot,
                    false,
                ),
                WindowEvent::FallbackCheckTick => {
                    if let Ok(native_guid) = notifications::query_active_scheme_guid_native() {
                        if native_guid != current_snapshot.active.guid {
                            handle_refresh(
                                &controller,
                                &tray,
                                &mut main_window,
                                &icons,
                                &mut current_snapshot,
                                false,
                            );
                        }
                    }
                }
                WindowEvent::DpiChanged(new_dpi) => {
                    main_window.apply_dpi_change(new_dpi);
                }
            }
        }
    });

    if let Err(err) = loop_result {
        windows::show_error_dialog(APP_NAME, &format!("Application event loop error:\n\n{err}"));
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

/// Runs the application lifecycle.
///
/// With no arguments, launches the system tray utility and native main window.
/// `--list` and `--switch <GUID>` remain available for CLI verification.
pub fn run() -> ExitCode {
    let action = match parse_args(std::env::args().skip(1)) {
        Ok(action) => action,
        Err(usage) => {
            eprintln!("{usage}");
            return ExitCode::FAILURE;
        }
    };

    match action {
        AppAction::RunTray => run_tray(),
        AppAction::ShowSnapshot => {
            let controller = PowerPlanController::with_powercfg();
            match controller.snapshot() {
                Ok(snapshot) => {
                    print!("{}", format_snapshot(&snapshot));
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{APP_NAME}: failed to detect power plans: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        AppAction::SwitchPlan(raw_guid) => {
            let controller = PowerPlanController::with_powercfg();
            match controller.switch_to_guid_str(&raw_guid) {
                Ok(snapshot) => {
                    println!("Switched active power plan successfully.");
                    print!("{}", format_snapshot(&snapshot));
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{APP_NAME}: failed to switch power plan: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::model::{
        ActiveScheme, PlanCategory, PowerPlan, GUID_BALANCED, GUID_POWER_SAVER,
    };

    #[test]
    fn application_identity_constants_are_expected() {
        assert_eq!(APP_NAME, "Power Plan Controller");
    }

    #[test]
    fn shows_window_on_first_launch_and_respects_preference_afterwards() {
        let defaults = config::Settings::default();
        assert!(defaults.start_minimized);
        assert!(should_show_window_on_launch(&defaults, true));
        assert!(!should_show_window_on_launch(&defaults, false));

        let show_always = config::Settings {
            start_minimized: false,
            ..defaults
        };
        assert!(should_show_window_on_launch(&show_always, false));
    }

    #[test]
    fn parses_cli_arguments() {
        assert_eq!(parse_args::<[&str; 0], &str>([]), Ok(AppAction::RunTray));
        assert_eq!(parse_args(["--list"]), Ok(AppAction::ShowSnapshot));
        assert!(parse_args(["--list", "extra"]).is_err());
        assert_eq!(
            parse_args(["--switch", GUID_BALANCED]),
            Ok(AppAction::SwitchPlan(GUID_BALANCED.to_string()))
        );
        assert!(parse_args(["--switch"]).is_err());
        assert!(parse_args(["--switch", GUID_BALANCED, "extra"]).is_err());
        assert!(parse_args(["--unknown"]).is_err());
    }

    #[test]
    fn formats_normal_snapshot_with_active_marker() {
        let snapshot = PowerPlanSnapshot {
            plans: vec![
                PowerPlan {
                    guid: PowerPlanGuid::parse(GUID_BALANCED).expect("valid"),
                    name: "Balanced".to_string(),
                    is_active: false,
                    category: PlanCategory::Balanced,
                },
                PowerPlan {
                    guid: PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid"),
                    name: "Power saver".to_string(),
                    is_active: true,
                    category: PlanCategory::PowerSaver,
                },
            ],
            active: ActiveScheme {
                guid: PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid"),
                name: Some("Power saver".to_string()),
            },
        };

        let formatted = format_snapshot(&snapshot);
        assert!(formatted
            .contains("Active power plan: Power saver (a1841308-3541-4fab-bc81-f71556f20b4a)"));
        assert!(
            formatted.contains("    Balanced (381b4222-f694-41f0-9685-ff5bb260df2e) [Balanced]")
        );
        assert!(formatted
            .contains("  * Power saver (a1841308-3541-4fab-bc81-f71556f20b4a) [Power Saver]"));
        assert!(!formatted.contains("not present in the discovered plan list"));
    }

    #[test]
    fn formats_empty_and_missing_active_snapshot_gracefully() {
        let snapshot = PowerPlanSnapshot {
            plans: Vec::new(),
            active: ActiveScheme {
                guid: PowerPlanGuid::parse("11111111-2222-3333-4444-555555555555").expect("valid"),
                name: Some("External".to_string()),
            },
        };

        let formatted = format_snapshot(&snapshot);
        assert!(formatted
            .contains("Active power plan: External (11111111-2222-3333-4444-555555555555)"));
        assert!(formatted.contains("not present in the discovered plan list"));
        assert!(formatted.contains("(no power plans discovered)"));
    }
}
