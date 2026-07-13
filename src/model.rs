use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::podman::PullOutcome;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployRequest {
    pub images: Vec<String>,
}

impl DeployRequest {
    pub fn normalized(&self) -> Result<Self, DeployRequestError> {
        self.validate()?;

        Ok(Self {
            images: self
                .images
                .iter()
                .map(|image| image.trim().to_string())
                .collect(),
        })
    }

    pub fn validate(&self) -> Result<(), DeployRequestError> {
        if self.images.is_empty() {
            return Err(DeployRequestError::NoImages);
        }

        if self.images.iter().any(|image| image.trim().is_empty()) {
            return Err(DeployRequestError::BlankImage);
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployResponse {
    pub status: DeployStatus,
    pub requested_images: Vec<String>,
    pub matched_images: Vec<String>,
    pub pulled_images: Vec<String>,
    pub restarted_units: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployStatus {
    Queued,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeployEvent {
    Queued {
        requested_images: Vec<String>,
    },
    Discovering,
    Matched {
        images: Vec<String>,
    },
    Pulling {
        image: String,
        current: usize,
        total: usize,
    },
    PullCompleted {
        image: String,
        outcome: PullOutcome,
        current: usize,
        total: usize,
    },
    Restarting {
        units: Vec<String>,
    },
    RestartCompleted {
        units: Vec<String>,
    },
    Completed {
        response: DeployResponse,
    },
    Failed {
        response: DeployResponse,
    },
}

impl DeployEvent {
    pub fn event_type(&self) -> &'static str {
        match self {
            Self::Queued { .. } => "queued",
            Self::Discovering => "discovering",
            Self::Matched { .. } => "matched",
            Self::Pulling { .. } => "pulling",
            Self::PullCompleted { .. } => "pull_completed",
            Self::Restarting { .. } => "restarting",
            Self::RestartCompleted { .. } => "restart_completed",
            Self::Completed { .. } => "completed",
            Self::Failed { .. } => "failed",
        }
    }

    pub fn terminal_response(&self) -> Option<&DeployResponse> {
        match self {
            Self::Completed { response } | Self::Failed { response } => Some(response),
            _ => None,
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DeployRequestError {
    #[error("at least one image pattern is required")]
    NoImages,
    #[error("image pattern must not be blank")]
    BlankImage,
}
