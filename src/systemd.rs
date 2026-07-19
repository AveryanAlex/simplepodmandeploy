use anyhow::Result;

use crate::process::{CommandRunner, FakeCommandRunner};

pub async fn restart_units(runner: &FakeCommandRunner, units: &[String]) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }

    let mut args = vec!["restart".to_string(), "--".to_string()];
    args.extend(units.iter().cloned());
    runner
        .run("systemctl", args)
        .await?
        .ensure_success("systemctl restart")?;
    Ok(())
}

pub async fn restart_units_real(runner: &CommandRunner, units: &[String]) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }

    let mut args = vec!["restart".to_string(), "--".to_string()];
    args.extend(units.iter().cloned());
    runner
        .run("systemctl", args)
        .await?
        .ensure_success("systemctl restart")?;
    Ok(())
}
