use std::collections::{BTreeMap, BTreeSet};

use crate::{
    patterns::image_matches_any,
    podman::{AutoUpdateContainer, PullOutcome},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployPlan {
    pub matched_images: Vec<String>,
    pub pulled_images: Vec<String>,
    pub restart_units: Vec<String>,
}

pub fn build_restart_plan(
    containers: &[AutoUpdateContainer],
    requested_patterns: &[String],
    pull_outcomes: &BTreeMap<String, PullOutcome>,
) -> DeployPlan {
    let matching: Vec<&AutoUpdateContainer> = containers
        .iter()
        .filter(|container| image_matches_any(&container.image, requested_patterns))
        .collect();

    let matched_images: Vec<String> = matching
        .iter()
        .map(|container| container.image.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let pulled_images: Vec<String> = pull_outcomes
        .iter()
        .filter_map(|(image, outcome)| (*outcome == PullOutcome::Updated).then_some(image.clone()))
        .collect();

    let updated_images: BTreeSet<String> = pulled_images.iter().cloned().collect();
    let restart_units: Vec<String> = matching
        .into_iter()
        .filter(|container| updated_images.contains(&container.image))
        .map(|container| container.systemd_unit.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    DeployPlan {
        matched_images,
        pulled_images,
        restart_units,
    }
}
