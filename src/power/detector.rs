use super::model::{ActiveScheme, PowerError, PowerPlan, PowerPlanSnapshot};
use super::parser::{parse_active_scheme, parse_plan_list, reconcile_snapshot};

/// Abstraction for querying available and active Windows power plans.
///
/// Allows substituting native Windows power APIs or mocks in tests without
/// changing callers.
pub trait PowerPlanDetector {
    fn list_plans(&self) -> Result<Vec<PowerPlan>, PowerError>;
    fn active_scheme(&self) -> Result<ActiveScheme, PowerError>;

    fn snapshot(&self) -> Result<PowerPlanSnapshot, PowerError> {
        let plans = self.list_plans()?;
        let active = self.active_scheme()?;
        Ok(reconcile_snapshot(plans, active))
    }
}

/// Discovers power plans by invoking `powercfg.exe` directly with explicit arguments.
#[derive(Debug, Default, Clone, Copy)]
pub struct PowerCfgDetector;

impl PowerPlanDetector for PowerCfgDetector {
    fn list_plans(&self) -> Result<Vec<PowerPlan>, PowerError> {
        let stdout = super::run_powercfg(&["/list"])?;
        Ok(parse_plan_list(&stdout))
    }

    fn active_scheme(&self) -> Result<ActiveScheme, PowerError> {
        let stdout = super::run_powercfg(&["/getactivescheme"])?;
        parse_active_scheme(&stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::model::{PlanCategory, PowerPlanGuid, GUID_BALANCED, GUID_POWER_SAVER};

    struct MockDetector {
        plans: Result<Vec<PowerPlan>, PowerError>,
        active: Result<ActiveScheme, PowerError>,
    }

    impl PowerPlanDetector for MockDetector {
        fn list_plans(&self) -> Result<Vec<PowerPlan>, PowerError> {
            match &self.plans {
                Ok(plans) => Ok(plans.clone()),
                Err(err) => Err(PowerError::UnexpectedOutput {
                    command: "mock".to_string(),
                    details: err.to_string(),
                }),
            }
        }

        fn active_scheme(&self) -> Result<ActiveScheme, PowerError> {
            match &self.active {
                Ok(active) => Ok(active.clone()),
                Err(err) => Err(PowerError::UnexpectedOutput {
                    command: "mock".to_string(),
                    details: err.to_string(),
                }),
            }
        }
    }

    #[test]
    fn snapshot_reconciles_plans_and_propagates_errors() {
        let detector = MockDetector {
            plans: Ok(vec![
                PowerPlan {
                    guid: PowerPlanGuid::parse(GUID_BALANCED).expect("valid"),
                    name: "Balanced".to_string(),
                    is_active: true,
                    category: PlanCategory::Balanced,
                },
                PowerPlan {
                    guid: PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid"),
                    name: "Power saver".to_string(),
                    is_active: false,
                    category: PlanCategory::PowerSaver,
                },
            ]),
            active: Ok(ActiveScheme {
                guid: PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid"),
                name: Some("Power saver".to_string()),
            }),
        };

        let snapshot = detector.snapshot().expect("snapshot succeeds");
        assert!(!snapshot.plans[0].is_active);
        assert!(snapshot.plans[1].is_active);
        assert_eq!(snapshot.active_display_name(), "Power saver");

        let failing_detector = MockDetector {
            plans: Err(PowerError::UnexpectedOutput {
                command: "mock /list".to_string(),
                details: "boom".to_string(),
            }),
            active: Ok(ActiveScheme {
                guid: PowerPlanGuid::parse(GUID_BALANCED).expect("valid"),
                name: None,
            }),
        };
        assert!(failing_detector.snapshot().is_err());
    }
}
