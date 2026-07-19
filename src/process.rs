use std::{
    collections::VecDeque,
    ffi::OsStr,
    sync::{Arc, Mutex},
};

use anyhow::{Result, anyhow};
use tokio::process::Command;

const SENSITIVE_CHILD_ENV_VARS: &[&str] = &["REPLOY_JWT_SECRET"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl RunOutput {
    pub fn success(stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            status: 0,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    pub fn ensure_success(self, program: &str) -> Result<Self> {
        if self.status == 0 {
            Ok(self)
        } else {
            Err(anyhow!(
                "{program} exited with status {}: {}",
                self.status,
                self.stderr.trim()
            ))
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct CommandRunner;

impl CommandRunner {
    fn command<I, S>(program: &str, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = Command::new(program);
        command.args(args);
        for variable in SENSITIVE_CHILD_ENV_VARS {
            command.env_remove(variable);
        }
        command
    }

    pub async fn run<I, S>(&self, program: &str, args: I) -> Result<RunOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let output = Self::command(program, args).output().await?;
        Ok(RunOutput {
            status: output.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::CommandRunner;

    #[test]
    fn child_commands_remove_the_jwt_secret() {
        let command = CommandRunner::command("true", std::iter::empty::<&str>());
        let jwt_setting = command
            .as_std()
            .get_envs()
            .find(|(name, _)| *name == "REPLOY_JWT_SECRET");

        assert!(matches!(jwt_setting, Some((_, None))));
    }
}

#[derive(Debug, Clone)]
pub struct FakeCommandRunner {
    outputs: Arc<Mutex<VecDeque<RunOutput>>>,
    commands: Arc<Mutex<Vec<Vec<String>>>>,
}

impl FakeCommandRunner {
    pub fn new(outputs: Vec<RunOutput>) -> Self {
        Self {
            outputs: Arc::new(Mutex::new(outputs.into())),
            commands: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub async fn run<I, S>(&self, program: &str, args: I) -> Result<RunOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = vec![program.to_string()];
        command.extend(
            args.into_iter()
                .map(|arg| arg.as_ref().to_string_lossy().to_string()),
        );
        self.commands.lock().unwrap().push(command);
        self.outputs
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| anyhow!("fake command output queue is empty"))
    }

    pub fn commands(&self) -> Vec<Vec<String>> {
        self.commands.lock().unwrap().clone()
    }
}
