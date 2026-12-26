use super::detector::{PowerCfgDetector, PowerPlanDetector};
use super::model::{PowerError, PowerPlanGuid, PowerPlanSnapshot};

/// Abstraction for switching the active Windows power plan.
///
/// Allows substituting native Windows power APIs or mocks in tests without
/// changing callers.
pub trait PowerPlanSwitcher {
    fn set_active_scheme(&self, guid: &PowerPlanGuid) -> Result<(), PowerError>;
}

/// Switches power plans by invoking `powercfg /setactive <GUID>` with explicit arguments.
#[derive(Debug, Default, Clone, Copy)]
pub struct PowerCfgSwitcher;

impl PowerPlanSwitcher for PowerCfgSwitcher {
    fn set_active_scheme(&self, guid: &PowerPlanGuid) -> Result<(), PowerError> {
        super::run_powercfg(&["/setactive", guid.as_str()])?;
        Ok(())
    }
}

/// Coordinates power plan discovery, validation, switching, and post-switch confirmation.
pub struct PowerPlanController<D = PowerCfgDetector, S = PowerCfgSwitcher> {
    detector: D,
    switcher: S,
}

impl PowerPlanController<PowerCfgDetector, PowerCfgSwitcher> {
    /// Creates a controller backed by `powercfg.exe`.
    pub fn with_powercfg() -> Self {
        Self::new(PowerCfgDetector, PowerCfgSwitcher)
    }
}

impl<D: PowerPlanDetector, S: PowerPlanSwitcher> PowerPlanController<D, S> {
    /// Creates a controller using the provided detector and switcher implementations.
    pub fn new(detector: D, switcher: S) -> Self {
        Self { detector, switcher }
    }

    /// Queries discovered plans reconciled with the currently active scheme.
    pub fn snapshot(&self) -> Result<PowerPlanSnapshot, PowerError> {
        self.detector.snapshot()
    }

    /// Parses and validates a raw GUID string, then switches to and confirms that plan.
    pub fn switch_to_guid_str(&self, raw_guid: &str) -> Result<PowerPlanSnapshot, PowerError> {
        let target = PowerPlanGuid::parse(raw_guid)?;
        self.switch_to(&target)
    }

    /// Validates that `target` exists in the discovered plans, requests the switch,
    /// and re-queries Windows to confirm the active plan before returning success.
    pub fn switch_to(&self, target: &PowerPlanGuid) -> Result<PowerPlanSnapshot, PowerError> {
        let plans = self.detector.list_plans()?;
        if !plans.iter().any(|plan| &plan.guid == target) {
            return Err(PowerError::PlanNotFound {
                guid: target.clone(),
            });
        }

        self.switcher.set_active_scheme(target)?;

        let confirmed = self.detector.snapshot()?;
        if confirmed.active.guid != *target {
            return Err(PowerError::SwitchNotConfirmed {
                requested: target.clone(),
                actual: confirmed.active.guid,
            });
        }

        Ok(confirmed)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::power::model::{
        ActiveScheme, PlanCategory, PowerPlan, GUID_BALANCED, GUID_POWER_SAVER,
    };

    const CUSTOM_GUID: &str = "6705b63c-717e-4b39-a1c7-6bf51fe659a2";

    struct FakeState {
        plans: Vec<PowerPlan>,
        active_guid: PowerPlanGuid,
        switched_calls: Vec<PowerPlanGuid>,
        apply_switch: bool,
        fail_switch_with: Option<PowerError>,
    }

    impl FakeState {
        fn new() -> Rc<RefCell<Self>> {
            let balanced = PowerPlanGuid::parse(GUID_BALANCED).expect("valid");
            let saver = PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid");
            let custom = PowerPlanGuid::parse(CUSTOM_GUID).expect("valid");

            Rc::new(RefCell::new(Self {
                plans: vec![
                    PowerPlan {
                        guid: balanced.clone(),
                        name: "Balanced".to_string(),
                        is_active: true,
                        category: PlanCategory::Balanced,
                    },
                    PowerPlan {
                        guid: saver,
                        name: "Power saver".to_string(),
                        is_active: false,
                        category: PlanCategory::PowerSaver,
                    },
                    PowerPlan {
                        guid: custom,
                        name: "Never Sleep (Balanced)".to_string(),
                        is_active: false,
                        category: PlanCategory::Custom,
                    },
                ],
                active_guid: balanced,
                switched_calls: Vec::new(),
                apply_switch: true,
                fail_switch_with: None,
            }))
        }
    }

    struct FakeBackend(Rc<RefCell<FakeState>>);

    impl PowerPlanDetector for FakeBackend {
        fn list_plans(&self) -> Result<Vec<PowerPlan>, PowerError> {
            Ok(self.0.borrow().plans.clone())
        }

        fn active_scheme(&self) -> Result<ActiveScheme, PowerError> {
            let state = self.0.borrow();
            let name = state
                .plans
                .iter()
                .find(|p| p.guid == state.active_guid)
                .map(|p| p.name.clone());
            Ok(ActiveScheme {
                guid: state.active_guid.clone(),
                name,
            })
        }
    }

    impl PowerPlanSwitcher for FakeBackend {
        fn set_active_scheme(&self, guid: &PowerPlanGuid) -> Result<(), PowerError> {
            let mut state = self.0.borrow_mut();
            state.switched_calls.push(guid.clone());
            if let Some(err) = state.fail_switch_with.take() {
                return Err(err);
            }
            if state.apply_switch {
                state.active_guid = guid.clone();
            }
            Ok(())
        }
    }

    fn make_controller(
        state: &Rc<RefCell<FakeState>>,
    ) -> PowerPlanController<FakeBackend, FakeBackend> {
        PowerPlanController::new(FakeBackend(Rc::clone(state)), FakeBackend(Rc::clone(state)))
    }

    #[test]
    fn switches_to_standard_plan_and_confirms_snapshot() {
        let state = FakeState::new();
        let controller = make_controller(&state);
        let target = PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid");

        let confirmed = controller.switch_to(&target).expect("switch succeeds");
        assert_eq!(confirmed.active.guid, target);
        assert_eq!(confirmed.active_display_name(), "Power saver");
        assert!(confirmed.plans[1].is_active);
        assert!(!confirmed.plans[0].is_active);
        assert_eq!(state.borrow().switched_calls, vec![target]);
    }

    #[test]
    fn switch_to_guid_str_normalizes_uppercase_braced_input() {
        let state = FakeState::new();
        let controller = make_controller(&state);
        let expected = PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid");

        let confirmed = controller
            .switch_to_guid_str("  {A1841308-3541-4FAB-BC81-F71556F20B4A}  ")
            .expect("normalized switch succeeds");
        assert_eq!(confirmed.active.guid, expected);
        assert_eq!(state.borrow().switched_calls, vec![expected]);
    }

    #[test]
    fn rejects_invalid_guid_without_calling_switcher() {
        let state = FakeState::new();
        let controller = make_controller(&state);

        let err = controller
            .switch_to_guid_str("not-a-guid")
            .expect_err("invalid GUID must fail");
        assert!(matches!(err, PowerError::InvalidGuid { .. }));
        assert!(state.borrow().switched_calls.is_empty());
    }

    #[test]
    fn rejects_undiscovered_or_stale_guid_without_calling_switcher() {
        let state = FakeState::new();
        let controller = make_controller(&state);
        let missing = PowerPlanGuid::parse("00000000-0000-0000-0000-000000000000").expect("valid");

        let err = controller
            .switch_to(&missing)
            .expect_err("missing plan must fail");
        assert!(matches!(err, PowerError::PlanNotFound { guid } if guid == missing));
        assert!(state.borrow().switched_calls.is_empty());
    }

    #[test]
    fn reports_error_when_windows_does_not_confirm_active_scheme() {
        let state = FakeState::new();
        state.borrow_mut().apply_switch = false;
        let controller = make_controller(&state);
        let target = PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid");
        let balanced = PowerPlanGuid::parse(GUID_BALANCED).expect("valid");

        let err = controller
            .switch_to(&target)
            .expect_err("unconfirmed switch must fail");
        assert!(matches!(
            err,
            PowerError::SwitchNotConfirmed { requested, actual }
            if requested == target && actual == balanced
        ));
    }

    #[test]
    fn propagates_switcher_command_failure() {
        let state = FakeState::new();
        state.borrow_mut().fail_switch_with = Some(PowerError::CommandFailed {
            command: "powercfg /setactive".to_string(),
            exit_code: Some(1),
            stderr: "Access is denied.".to_string(),
        });
        let controller = make_controller(&state);
        let target = PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid");

        let err = controller
            .switch_to(&target)
            .expect_err("command failure must propagate");
        assert!(matches!(err, PowerError::CommandFailed { .. }));
        assert_eq!(state.borrow().active_guid.as_str(), GUID_BALANCED);
    }

    #[test]
    fn switches_to_custom_plan_and_confirms() {
        let state = FakeState::new();
        let controller = make_controller(&state);
        let target = PowerPlanGuid::parse(CUSTOM_GUID).expect("valid");

        let confirmed = controller
            .switch_to(&target)
            .expect("custom plan switch succeeds");
        assert_eq!(confirmed.active.guid, target);
        assert_eq!(confirmed.active_display_name(), "Never Sleep (Balanced)");
        assert_eq!(confirmed.plans[2].category, PlanCategory::Custom);
        assert!(confirmed.plans[2].is_active);
    }
}
