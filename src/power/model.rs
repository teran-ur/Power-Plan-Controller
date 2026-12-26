use std::error::Error;
use std::fmt;

/// Standard Windows GUID for the Balanced power plan.
/// Used solely for category/icon mapping, never to hardcode discovery.
pub const GUID_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

/// Standard Windows GUID for the Power Saver power plan.
/// Used solely for category/icon mapping, never to hardcode discovery.
pub const GUID_POWER_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";

/// Standard Windows GUID for the High Performance power plan.
/// Used solely for category/icon mapping, never to hardcode discovery.
pub const GUID_HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// Standard Windows GUID for the Ultimate Performance power plan.
/// Used solely for category/icon mapping, never to hardcode discovery.
pub const GUID_ULTIMATE_PERFORMANCE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

/// Validated, lowercase canonical Windows power plan GUID (`8-4-4-4-12`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PowerPlanGuid(String);

impl PowerPlanGuid {
    /// Validates and normalizes a GUID string to lowercase `8-4-4-4-12` format.
    ///
    /// Surrounding whitespace and a single matching `{...}` brace pair are allowed.
    pub fn parse(input: &str) -> Result<Self, PowerError> {
        let trimmed = input.trim();
        let unbraced = match trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(inner) => inner,
            None => trimmed,
        };

        if !is_valid_guid_bytes(unbraced.as_bytes()) {
            return Err(PowerError::InvalidGuid {
                input: input.to_string(),
            });
        }

        Ok(Self(unbraced.to_ascii_lowercase()))
    }

    /// Returns the normalized GUID string without surrounding braces.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PowerPlanGuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Returns `true` when `bytes` matches the exact 36-byte ASCII `8-4-4-4-12` GUID layout.
pub(crate) fn is_valid_guid_bytes(bytes: &[u8]) -> bool {
    if bytes.len() != 36 {
        return false;
    }

    for (index, &byte) in bytes.iter().enumerate() {
        let is_hyphen_slot = matches!(index, 8 | 13 | 18 | 23);
        if is_hyphen_slot {
            if byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }

    true
}

/// Semantic category used to pick an appropriate icon family member for a power plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanCategory {
    Balanced,
    PowerSaver,
    HighPerformance,
    UltimatePerformance,
    Custom,
}

impl PlanCategory {
    /// Classifies a power plan conservatively using:
    /// 1. Standard Microsoft GUIDs (locale-independent), then
    /// 2. Exact case-insensitive English built-in names to cover duplicated schemes
    ///    such as `Ultimate Performance` created via `powercfg -duplicatescheme`.
    ///
    /// All other plans (including custom names containing built-in words) map to `Custom`.
    pub fn from_plan(guid: &PowerPlanGuid, name: &str) -> Self {
        match guid.as_str() {
            GUID_BALANCED => Self::Balanced,
            GUID_POWER_SAVER => Self::PowerSaver,
            GUID_HIGH_PERFORMANCE => Self::HighPerformance,
            GUID_ULTIMATE_PERFORMANCE => Self::UltimatePerformance,
            _ => match name.trim().to_ascii_lowercase().as_str() {
                "balanced" => Self::Balanced,
                "power saver" => Self::PowerSaver,
                "high performance" => Self::HighPerformance,
                "ultimate performance" => Self::UltimatePerformance,
                _ => Self::Custom,
            },
        }
    }

    /// Human-readable label for diagnostics and future accessibility metadata.
    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::PowerSaver => "Power Saver",
            Self::HighPerformance => "High Performance",
            Self::UltimatePerformance => "Ultimate Performance",
            Self::Custom => "Custom",
        }
    }
}

/// A discovered Windows power plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPlan {
    pub guid: PowerPlanGuid,
    pub name: String,
    pub is_active: bool,
    pub category: PlanCategory,
}

/// The active scheme reported by `powercfg /getactivescheme`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveScheme {
    pub guid: PowerPlanGuid,
    pub name: Option<String>,
}

/// Combined view of discovered power plans reconciled with the active scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPlanSnapshot {
    pub plans: Vec<PowerPlan>,
    pub active: ActiveScheme,
}

impl PowerPlanSnapshot {
    /// Returns the discovered plan matching the active GUID, if present.
    pub fn active_plan(&self) -> Option<&PowerPlan> {
        self.plans.iter().find(|plan| plan.guid == self.active.guid)
    }

    /// Returns the best available display name for the currently active plan.
    pub fn active_display_name(&self) -> &str {
        if let Some(plan) = self.active_plan() {
            return &plan.name;
        }
        self.active
            .name
            .as_deref()
            .unwrap_or_else(|| self.active.guid.as_str())
    }
}

/// Errors produced during power plan validation, discovery, and parsing.
#[derive(Debug)]
pub enum PowerError {
    InvalidGuid {
        input: String,
    },
    CommandSpawnFailed {
        command: String,
        source: std::io::Error,
    },
    CommandFailed {
        command: String,
        exit_code: Option<i32>,
        stderr: String,
    },
    UnexpectedOutput {
        command: String,
        details: String,
    },
    PlanNotFound {
        guid: PowerPlanGuid,
    },
    SwitchNotConfirmed {
        requested: PowerPlanGuid,
        actual: PowerPlanGuid,
    },
}

impl fmt::Display for PowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGuid { input } => {
                write!(f, "invalid power plan GUID: '{input}'")
            }
            Self::CommandSpawnFailed { command, source } => {
                write!(f, "failed to execute '{command}': {source}")
            }
            Self::CommandFailed {
                command,
                exit_code,
                stderr,
            } => {
                let code = match exit_code {
                    Some(code) => code.to_string(),
                    None => "unknown".to_string(),
                };
                if stderr.is_empty() {
                    write!(f, "command '{command}' failed with exit code {code}")
                } else {
                    write!(
                        f,
                        "command '{command}' failed with exit code {code}: {stderr}"
                    )
                }
            }
            Self::UnexpectedOutput { command, details } => {
                write!(f, "unexpected output from '{command}': {details}")
            }
            Self::PlanNotFound { guid } => {
                write!(
                    f,
                    "power plan '{guid}' was not found in the discovered plans \
                     (it may have been removed or changed)"
                )
            }
            Self::SwitchNotConfirmed { requested, actual } => {
                write!(
                    f,
                    "requested switch to '{requested}', but Windows still reports '{actual}' as active"
                )
            }
        }
    }
}

impl Error for PowerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CommandSpawnFailed { source, .. } => Some(source),
            _ => None,
        }
    }
}
