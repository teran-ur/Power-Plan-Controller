use std::collections::HashMap;

use super::model::{
    is_valid_guid_bytes, ActiveScheme, PlanCategory, PowerError, PowerPlan, PowerPlanGuid,
    PowerPlanSnapshot,
};

const ACTIVE_SCHEME_COMMAND: &str = "powercfg /getactivescheme";

/// Finds the byte span `(start, end)` of the first standalone 36-byte ASCII GUID in `line`.
///
/// Scanning ASCII bytes avoids locale-specific prefix matching and ensures slice bounds
/// always fall on valid UTF-8 character boundaries.
fn find_guid_span(line: &str) -> Option<(usize, usize)> {
    const GUID_LEN: usize = 36;
    let bytes = line.as_bytes();
    if bytes.len() < GUID_LEN {
        return None;
    }

    for start in 0..=(bytes.len() - GUID_LEN) {
        let end = start + GUID_LEN;
        if !is_valid_guid_bytes(&bytes[start..end]) {
            continue;
        }

        let preceded_by_hex = start > 0 && bytes[start - 1].is_ascii_hexdigit();
        let followed_by_hex = end < bytes.len() && bytes[end].is_ascii_hexdigit();
        if !preceded_by_hex && !followed_by_hex {
            return Some((start, end));
        }
    }

    None
}

/// Parses a single `powercfg` output line containing a power scheme GUID.
///
/// Returns `(normalized_guid, optional_display_name, has_active_marker)`.
fn parse_scheme_line(line: &str) -> Option<(PowerPlanGuid, Option<String>, bool)> {
    let (start, end) = find_guid_span(line)?;
    let guid = PowerPlanGuid::parse(&line[start..end]).ok()?;

    let mut remainder = line[end..].trim();
    let mut is_active = false;

    if let Some(without_star) = remainder.strip_suffix('*') {
        let before_star = without_star.trim_end();
        if before_star.is_empty() || before_star.ends_with(')') {
            is_active = true;
            remainder = before_star;
        }
    }

    let name = remainder
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Some((guid, name, is_active))
}

/// Parses stdout from `powercfg /list` into discovered power plans.
///
/// Preserves discovery order, deduplicates by normalized GUID (retaining the first entry
/// while preserving `is_active` if a duplicate is marked active), and falls back to the
/// GUID string when a plan line has no display name.
pub fn parse_plan_list(output: &str) -> Vec<PowerPlan> {
    let mut plans: Vec<PowerPlan> = Vec::new();
    let mut seen: HashMap<PowerPlanGuid, usize> = HashMap::new();

    for line in output.lines() {
        let Some((guid, maybe_name, is_active)) = parse_scheme_line(line) else {
            continue;
        };

        if let Some(&existing_index) = seen.get(&guid) {
            if is_active {
                plans[existing_index].is_active = true;
            }
            continue;
        }

        let name = maybe_name.unwrap_or_else(|| guid.as_str().to_string());
        let category = PlanCategory::from_plan(&guid, &name);
        seen.insert(guid.clone(), plans.len());
        plans.push(PowerPlan {
            guid,
            name,
            is_active,
            category,
        });
    }

    plans
}

/// Parses stdout from `powercfg /getactivescheme` into the active scheme identity.
pub fn parse_active_scheme(output: &str) -> Result<ActiveScheme, PowerError> {
    for line in output.lines() {
        if let Some((guid, name, _)) = parse_scheme_line(line) {
            return Ok(ActiveScheme { guid, name });
        }
    }

    let preview = output.trim();
    let details = if preview.is_empty() {
        "command produced no output".to_string()
    } else {
        format!("no valid power scheme GUID found in '{preview}'")
    };

    Err(PowerError::UnexpectedOutput {
        command: ACTIVE_SCHEME_COMMAND.to_string(),
        details,
    })
}

/// Reconciles discovered plans with the authoritative active scheme from `/getactivescheme`.
///
/// Every plan's `is_active` flag is set strictly by matching `active.guid`. If the active
/// GUID is absent from `plans`, all discovered plans are marked inactive and `snapshot.active`
/// still retains the active scheme.
pub fn reconcile_snapshot(mut plans: Vec<PowerPlan>, active: ActiveScheme) -> PowerPlanSnapshot {
    for plan in &mut plans {
        plan.is_active = plan.guid == active.guid;
    }

    PowerPlanSnapshot { plans, active }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::model::{
        GUID_BALANCED, GUID_HIGH_PERFORMANCE, GUID_POWER_SAVER, GUID_ULTIMATE_PERFORMANCE,
    };

    #[test]
    fn parses_realistic_english_plan_list_with_custom_and_nested_parentheses() {
        let sample = "\
Existing Power Schemes (* Active)
-----------------------------------
Power Scheme GUID: 05be8288-4079-442a-8ba1-b30926faacd7  (Sleep Mode)
Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)
Power Scheme GUID: 44444444-4444-4444-4444-444444444452  (Hone Ultimate Power Plan V5)
Power Scheme GUID: 6705b63c-717e-4b39-a1c7-6bf51fe659a2  (Never Sleep (Balanced))
Power Scheme GUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (High performance)
Power Scheme GUID: a1841308-3541-4fab-bc81-f71556f20b4a  (Power saver) *
Power Scheme GUID: a932f39f-4125-41ef-945d-027259f046a7  (Ultimate Performance)
";

        let plans = parse_plan_list(sample);
        assert_eq!(plans.len(), 7);

        assert_eq!(plans[0].name, "Sleep Mode");
        assert_eq!(plans[0].category, PlanCategory::Custom);
        assert!(!plans[0].is_active);

        assert_eq!(plans[1].guid.as_str(), GUID_BALANCED);
        assert_eq!(plans[1].category, PlanCategory::Balanced);

        assert_eq!(plans[2].name, "Hone Ultimate Power Plan V5");
        assert_eq!(plans[2].category, PlanCategory::Custom);

        assert_eq!(plans[3].name, "Never Sleep (Balanced)");
        assert_eq!(plans[3].category, PlanCategory::Custom);

        assert_eq!(plans[4].guid.as_str(), GUID_HIGH_PERFORMANCE);
        assert_eq!(plans[4].category, PlanCategory::HighPerformance);

        assert_eq!(plans[5].guid.as_str(), GUID_POWER_SAVER);
        assert_eq!(plans[5].category, PlanCategory::PowerSaver);
        assert!(plans[5].is_active);

        assert_eq!(plans[6].name, "Ultimate Performance");
        assert_eq!(plans[6].category, PlanCategory::UltimatePerformance);
        assert!(!plans[6].is_active);
    }

    #[test]
    fn parses_localized_plan_lists_using_guid_identity() {
        let german = "\
Bestehende Energieschemen (* Aktiv)
-----------------------------------
GUID des Energieschemas: 381b4222-f694-41f0-9685-ff5bb260df2e  (Ausbalanciert) *
GUID des Energieschemas: a1841308-3541-4fab-bc81-f71556f20b4a  (Energiesparmodus)
";
        let french = "\
Modes de gestion de l'alimentation existants (* Actif)
------------------------------------------------------
GUID du mode de gestion de l'alimentation : 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (Performances élevées) *
";
        let japanese = "\
既存の電源設定 (* アクティブ)
-----------------------------------
電源設定の GUID: e9a42b02-d5df-448d-aa00-03f14749eb61  (究極のパフォーマンス) *
";

        let de = parse_plan_list(german);
        assert_eq!(de.len(), 2);
        assert_eq!(de[0].name, "Ausbalanciert");
        assert_eq!(de[0].category, PlanCategory::Balanced);
        assert!(de[0].is_active);
        assert_eq!(de[1].category, PlanCategory::PowerSaver);
        assert!(!de[1].is_active);

        let fr = parse_plan_list(french);
        assert_eq!(fr.len(), 1);
        assert_eq!(fr[0].name, "Performances élevées");
        assert_eq!(fr[0].category, PlanCategory::HighPerformance);
        assert!(fr[0].is_active);

        let ja = parse_plan_list(japanese);
        assert_eq!(ja.len(), 1);
        assert_eq!(ja[0].name, "究極のパフォーマンス");
        assert_eq!(ja[0].category, PlanCategory::UltimatePerformance);
        assert!(ja[0].is_active);
    }

    #[test]
    fn parses_active_scheme_across_formats_and_rejects_malformed_output() {
        let english = "Power Scheme GUID: a1841308-3541-4fab-bc81-f71556f20b4a  (Power saver)\r\n";
        let parsed = parse_active_scheme(english).expect("valid english output");
        assert_eq!(parsed.guid.as_str(), GUID_POWER_SAVER);
        assert_eq!(parsed.name.as_deref(), Some("Power saver"));

        let uppercase_localized =
            "電源設定の GUID: 381B4222-F694-41F0-9685-FF5BB260DF2E  (バランス)";
        let parsed = parse_active_scheme(uppercase_localized).expect("valid localized output");
        assert_eq!(parsed.guid.as_str(), GUID_BALANCED);
        assert_eq!(parsed.name.as_deref(), Some("バランス"));

        let no_name = "GUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
        let parsed = parse_active_scheme(no_name).expect("valid guid without name");
        assert_eq!(parsed.guid.as_str(), GUID_HIGH_PERFORMANCE);
        assert_eq!(parsed.name, None);

        assert!(matches!(
            parse_active_scheme(""),
            Err(PowerError::UnexpectedOutput { .. })
        ));
        assert!(matches!(
            parse_active_scheme("No active power scheme found"),
            Err(PowerError::UnexpectedOutput { .. })
        ));
    }

    #[test]
    fn validates_and_normalizes_guids_strictly() {
        assert_eq!(
            PowerPlanGuid::parse("381b4222-f694-41f0-9685-ff5bb260df2e")
                .expect("lowercase")
                .as_str(),
            GUID_BALANCED
        );
        assert_eq!(
            PowerPlanGuid::parse("  381B4222-F694-41F0-9685-FF5BB260DF2E  ")
                .expect("uppercase padded")
                .as_str(),
            GUID_BALANCED
        );
        assert_eq!(
            PowerPlanGuid::parse("{A1841308-3541-4FAB-BC81-F71556F20B4A}")
                .expect("braced")
                .as_str(),
            GUID_POWER_SAVER
        );

        assert!(PowerPlanGuid::parse("381b4222-f694-41f0-9685-ff5bb260df2").is_err());
        assert!(PowerPlanGuid::parse("381b4222-f694-41f0-9685-ff5bb260df2g").is_err());
        assert!(PowerPlanGuid::parse("381b4222f694-41f0-9685-ff5bb260df2e").is_err());
        assert!(PowerPlanGuid::parse("{381b4222-f694-41f0-9685-ff5bb260df2e").is_err());

        // Adjacent hex digits must prevent matching a substring as a standalone GUID.
        assert_eq!(
            find_guid_span("a381b4222-f694-41f0-9685-ff5bb260df2e"),
            None
        );
        assert_eq!(
            find_guid_span("381b4222-f694-41f0-9685-ff5bb260df2ef"),
            None
        );
    }

    #[test]
    fn reconciles_active_scheme_and_handles_missing_or_empty_plans() {
        let plans = parse_plan_list(
            "\
Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *
Power Scheme GUID: a1841308-3541-4fab-bc81-f71556f20b4a  (Power saver)
",
        );

        // Authoritative /getactivescheme disagrees with /list '*' marker.
        let active = ActiveScheme {
            guid: PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid"),
            name: Some("Power saver".to_string()),
        };
        let snapshot = reconcile_snapshot(plans.clone(), active);
        assert!(!snapshot.plans[0].is_active);
        assert!(snapshot.plans[1].is_active);
        assert_eq!(
            snapshot.active_plan().map(|p| p.guid.as_str()),
            Some(GUID_POWER_SAVER)
        );
        assert_eq!(snapshot.active_display_name(), "Power saver");

        // Active GUID missing from discovered list.
        let missing_active = ActiveScheme {
            guid: PowerPlanGuid::parse("11111111-2222-3333-4444-555555555555").expect("valid"),
            name: Some("External Plan".to_string()),
        };
        let snapshot = reconcile_snapshot(plans, missing_active);
        assert!(snapshot.plans.iter().all(|p| !p.is_active));
        assert!(snapshot.active_plan().is_none());
        assert_eq!(snapshot.active_display_name(), "External Plan");

        // Empty plan list and active scheme with no display name.
        let nameless_active = ActiveScheme {
            guid: PowerPlanGuid::parse("11111111-2222-3333-4444-555555555555").expect("valid"),
            name: None,
        };
        let snapshot = reconcile_snapshot(Vec::new(), nameless_active);
        assert!(snapshot.plans.is_empty());
        assert!(snapshot.active_plan().is_none());
        assert_eq!(
            snapshot.active_display_name(),
            "11111111-2222-3333-4444-555555555555"
        );
    }

    #[test]
    fn deduplicates_repeated_guids_in_plan_list() {
        let sample = "\
Power Scheme GUID: 381B4222-F694-41F0-9685-FF5BB260DF2E  (Balanced)
Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced Duplicate) *
";
        let plans = parse_plan_list(sample);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].name, "Balanced");
        assert!(plans[0].is_active);
    }

    #[test]
    fn classifies_plan_categories_conservatively() {
        let balanced_guid = PowerPlanGuid::parse(GUID_BALANCED).expect("valid");
        let saver_guid = PowerPlanGuid::parse(GUID_POWER_SAVER).expect("valid");
        let high_guid = PowerPlanGuid::parse(GUID_HIGH_PERFORMANCE).expect("valid");
        let ultimate_guid = PowerPlanGuid::parse(GUID_ULTIMATE_PERFORMANCE).expect("valid");
        let custom_guid =
            PowerPlanGuid::parse("a932f39f-4125-41ef-945d-027259f046a7").expect("valid");

        assert_eq!(
            PlanCategory::from_plan(&balanced_guid, "Localized"),
            PlanCategory::Balanced
        );
        assert_eq!(
            PlanCategory::from_plan(&saver_guid, "Localized"),
            PlanCategory::PowerSaver
        );
        assert_eq!(
            PlanCategory::from_plan(&high_guid, "Localized"),
            PlanCategory::HighPerformance
        );
        assert_eq!(
            PlanCategory::from_plan(&ultimate_guid, "Localized"),
            PlanCategory::UltimatePerformance
        );
        assert_eq!(
            PlanCategory::from_plan(&custom_guid, "  ultimate performance "),
            PlanCategory::UltimatePerformance
        );
        assert_eq!(
            PlanCategory::from_plan(&custom_guid, "Sleep Mode"),
            PlanCategory::Custom
        );
        assert_eq!(
            PlanCategory::from_plan(&custom_guid, "Never Sleep (Balanced)"),
            PlanCategory::Custom
        );
        assert_eq!(
            PlanCategory::from_plan(&custom_guid, "Hone Ultimate Power Plan V5"),
            PlanCategory::Custom
        );
    }
}
