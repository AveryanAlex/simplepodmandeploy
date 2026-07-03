use serde::{Deserialize, Serialize};
use thiserror::Error;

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

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DeployRequestError {
    #[error("at least one image pattern is required")]
    NoImages,
    #[error("image pattern must not be blank")]
    BlankImage,
}
