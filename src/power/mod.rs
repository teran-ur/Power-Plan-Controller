use std::process::Command;

pub mod controller;
pub mod detector;
pub mod model;
pub mod parser;

pub use controller::PowerPlanController;
pub use model::PowerPlanSnapshot;

use model::PowerError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Invokes `powercfg.exe` directly with explicit arguments and returns captured stdout.
pub(crate) fn run_powercfg(args: &[&str]) -> Result<String, PowerError> {
    let command_label = format!("powercfg {}", args.join(" "));
    let mut command = Command::new("powercfg");
    command.args(args);

    // Prevent a transient console window from flashing when launched as a GUI app.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let output = command
        .output()
        .map_err(|source| PowerError::CommandSpawnFailed {
            command: command_label.clone(),
            source,
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let details = if stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        } else {
            stderr
        };
        return Err(PowerError::CommandFailed {
            command: command_label,
            exit_code: output.status.code(),
            stderr: details,
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
