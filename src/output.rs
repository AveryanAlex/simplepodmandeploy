use std::{
    env,
    io::{self, Write},
    time::{Duration, Instant},
};

use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};

use crate::{
    cli::OutputMode,
    model::{DeployEvent, DeployResponse, DeployStatus},
    podman::PullOutcome,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedOutputMode {
    Fancy,
    Plain,
    Json,
}

pub fn resolve_output_mode(mode: OutputMode, stderr_is_terminal: bool) -> ResolvedOutputMode {
    let term = env::var("TERM").ok();
    let no_color = env::var_os("NO_COLOR").is_some();
    resolve_output_mode_for(mode, stderr_is_terminal, term.as_deref(), no_color)
}

pub fn resolve_output_mode_for(
    mode: OutputMode,
    stderr_is_terminal: bool,
    term: Option<&str>,
    no_color: bool,
) -> ResolvedOutputMode {
    match mode {
        OutputMode::Auto if stderr_is_terminal && term != Some("dumb") && !no_color => {
            ResolvedOutputMode::Fancy
        }
        OutputMode::Auto | OutputMode::Plain => ResolvedOutputMode::Plain,
        OutputMode::Json => ResolvedOutputMode::Json,
    }
}

pub struct EventRenderer<W>
where
    W: Write,
{
    mode: ResolvedOutputMode,
    writer: W,
    progress: Option<ProgressBar>,
    started: Instant,
}

impl<W> EventRenderer<W>
where
    W: Write,
{
    pub fn new(mode: ResolvedOutputMode, writer: W) -> Self {
        Self::with_started(mode, writer, Instant::now())
    }

    pub fn with_started(mode: ResolvedOutputMode, writer: W, started: Instant) -> Self {
        let target = match mode {
            ResolvedOutputMode::Fancy => ProgressDrawTarget::stderr(),
            ResolvedOutputMode::Plain | ResolvedOutputMode::Json => ProgressDrawTarget::hidden(),
        };
        Self::with_draw_target(mode, writer, target, started)
    }

    fn with_draw_target(
        mode: ResolvedOutputMode,
        writer: W,
        target: ProgressDrawTarget,
        started: Instant,
    ) -> Self {
        let progress = (mode == ResolvedOutputMode::Fancy).then(|| {
            let progress = ProgressBar::with_draw_target(None, target);
            progress.set_style(spinner_style());
            progress.set_message("Waiting for deployment");
            progress.enable_steady_tick(Duration::from_millis(80));
            progress
        });

        Self {
            mode,
            writer,
            progress,
            started,
        }
    }

    pub fn render_event(&mut self, event: &DeployEvent) -> io::Result<Option<DeployResponse>> {
        match self.mode {
            ResolvedOutputMode::Fancy => self.render_fancy_event(event),
            ResolvedOutputMode::Plain => self.render_plain_event(event)?,
            ResolvedOutputMode::Json => {}
        }

        let response = terminal_response(event).cloned();
        if let Some(response) = &response {
            self.finish_progress();
            self.render_summary(response)?;
        }
        Ok(response)
    }

    pub fn render_immediate_response(&mut self, response: &DeployResponse) -> io::Result<()> {
        self.finish_progress();
        match self.mode {
            ResolvedOutputMode::Json => self.render_json(response),
            ResolvedOutputMode::Fancy | ResolvedOutputMode::Plain => self.render_summary(response),
        }
    }

    pub fn into_inner(mut self) -> W {
        self.finish_progress();
        self.writer
    }

    fn render_plain_event(&mut self, event: &DeployEvent) -> io::Result<()> {
        match event {
            DeployEvent::Queued { requested_images } => writeln!(
                self.writer,
                "queued: {} image pattern(s): {}",
                requested_images.len(),
                display_list(requested_images)
            ),
            DeployEvent::Discovering => writeln!(self.writer, "discovering deploy targets"),
            DeployEvent::Matched { images } => writeln!(
                self.writer,
                "matched: {} image(s): {}",
                images.len(),
                display_list(images)
            ),
            DeployEvent::Pulling {
                image,
                current,
                total,
            } => writeln!(self.writer, "pulling [{current}/{total}]: {image}"),
            DeployEvent::PullCompleted {
                image,
                outcome,
                current,
                total,
            } => writeln!(
                self.writer,
                "pulled [{current}/{total}]: {image} ({})",
                outcome_label(*outcome)
            ),
            DeployEvent::Restarting { units } => writeln!(
                self.writer,
                "restarting: {} target(s): {}",
                units.len(),
                display_list(units)
            ),
            DeployEvent::RestartCompleted { units } => writeln!(
                self.writer,
                "restarted: {} target(s): {}",
                units.len(),
                display_list(units)
            ),
            DeployEvent::Completed { .. } => writeln!(self.writer, "deployment completed"),
            DeployEvent::Failed { response } => {
                writeln!(self.writer, "deployment failed: {}", response.message)
            }
        }
    }

    fn render_fancy_event(&mut self, event: &DeployEvent) {
        let Some(progress) = &self.progress else {
            return;
        };

        match event {
            DeployEvent::Queued { requested_images } => {
                progress.set_message(format!(
                    "Queued {} image pattern(s)",
                    requested_images.len()
                ));
                progress.println(format!("→ Requested {}", display_list(requested_images)));
            }
            DeployEvent::Discovering => {
                progress.set_style(spinner_style());
                progress.set_message("Discovering deploy targets");
            }
            DeployEvent::Matched { images } => {
                progress.println(format!("→ Matched {} image(s)", images.len()));
                progress.set_length(images.len() as u64);
                progress.set_position(0);
                progress.set_style(bar_style());
                progress.set_message("Pulling images");
            }
            DeployEvent::Pulling {
                image,
                current,
                total,
            } => {
                progress.set_length(*total as u64);
                progress.set_position(current.saturating_sub(1) as u64);
                progress.set_message(format!("Pulling {image}"));
            }
            DeployEvent::PullCompleted {
                image,
                outcome,
                current,
                total,
            } => {
                progress.set_length(*total as u64);
                progress.set_position(*current as u64);
                let marker = match outcome {
                    PullOutcome::Updated => "✓ updated",
                    PullOutcome::Unchanged => "• current",
                };
                progress.println(format!("{marker} {image}"));
            }
            DeployEvent::Restarting { units } => {
                progress.set_style(spinner_style());
                progress.set_message(format!("Restarting {} target(s)", units.len()));
                if !units.is_empty() {
                    progress.println(format!("→ Restarting {}", display_list(units)));
                }
            }
            DeployEvent::RestartCompleted { units } => {
                progress.println(format!("✓ Restarted {} target(s)", units.len()));
            }
            DeployEvent::Completed { .. } => {
                progress.set_message("Deployment completed");
            }
            DeployEvent::Failed { response } => {
                progress.println(format!("✗ {}", response.message));
            }
        }
    }

    fn render_summary(&mut self, response: &DeployResponse) -> io::Result<()> {
        let heading = match response.status {
            DeployStatus::Queued => "Deployment queued",
            DeployStatus::Completed => "Deployment completed",
            DeployStatus::Failed => "Deployment failed",
        };
        writeln!(self.writer, "{heading}")?;
        writeln!(
            self.writer,
            "  Requested: {}",
            display_list(&response.requested_images)
        )?;
        writeln!(
            self.writer,
            "  Matched:   {}",
            display_list(&response.matched_images)
        )?;
        writeln!(
            self.writer,
            "  Updated:   {}",
            display_list(&response.pulled_images)
        )?;
        writeln!(
            self.writer,
            "  Restarted: {}",
            display_list(&response.restarted_units)
        )?;
        writeln!(
            self.writer,
            "  Elapsed:   {}",
            format_elapsed(self.started.elapsed())
        )?;
        writeln!(self.writer, "  Message:   {}", response.message)
    }

    fn render_json(&mut self, response: &DeployResponse) -> io::Result<()> {
        serde_json::to_writer_pretty(&mut self.writer, response).map_err(io::Error::other)?;
        writeln!(self.writer)
    }

    fn finish_progress(&mut self) {
        if let Some(progress) = self.progress.take() {
            progress.finish_and_clear();
        }
    }
}

fn terminal_response(event: &DeployEvent) -> Option<&DeployResponse> {
    match event {
        DeployEvent::Completed { response } | DeployEvent::Failed { response } => Some(response),
        _ => None,
    }
}

fn outcome_label(outcome: PullOutcome) -> &'static str {
    match outcome {
        PullOutcome::Updated => "updated",
        PullOutcome::Unchanged => "already current",
    }
}

fn display_list(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

fn format_elapsed(elapsed: Duration) -> String {
    if elapsed.as_secs() == 0 {
        format!("{}ms", elapsed.as_millis())
    } else {
        format!("{:.1}s", elapsed.as_secs_f64())
    }
}

fn spinner_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner:.cyan} {msg}")
        .expect("valid progress spinner template")
        .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"])
}

fn bar_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner:.cyan} [{bar:32.cyan/blue}] {pos}/{len} {msg}")
        .expect("valid progress bar template")
        .progress_chars("━━╾")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed_response() -> DeployResponse {
        DeployResponse {
            status: DeployStatus::Completed,
            requested_images: vec!["ghcr.io/example/*".to_string()],
            matched_images: vec!["ghcr.io/example/api:main".to_string()],
            pulled_images: vec!["ghcr.io/example/api:main".to_string()],
            restarted_units: vec!["container-api.service".to_string()],
            message: "deploy completed".to_string(),
        }
    }

    #[test]
    fn auto_resolves_from_terminal_state() {
        assert_eq!(
            resolve_output_mode_for(OutputMode::Auto, true, Some("xterm-256color"), false),
            ResolvedOutputMode::Fancy
        );
        assert_eq!(
            resolve_output_mode_for(OutputMode::Auto, false, Some("xterm-256color"), false),
            ResolvedOutputMode::Plain
        );
        assert_eq!(
            resolve_output_mode_for(OutputMode::Plain, true, Some("xterm-256color"), false),
            ResolvedOutputMode::Plain
        );
        assert_eq!(
            resolve_output_mode_for(OutputMode::Json, true, Some("xterm-256color"), false),
            ResolvedOutputMode::Json
        );
        assert_eq!(
            resolve_output_mode_for(OutputMode::Auto, true, Some("dumb"), false),
            ResolvedOutputMode::Plain
        );
        assert_eq!(
            resolve_output_mode_for(OutputMode::Auto, true, Some("xterm-256color"), true),
            ResolvedOutputMode::Plain
        );
    }

    #[test]
    fn plain_renderer_writes_stable_logs_and_summary_without_terminal_sequences() {
        let mut renderer = EventRenderer::with_draw_target(
            ResolvedOutputMode::Plain,
            Vec::new(),
            ProgressDrawTarget::hidden(),
            Instant::now(),
        );
        renderer
            .render_event(&DeployEvent::Queued {
                requested_images: vec!["ghcr.io/example/*".to_string()],
            })
            .unwrap();
        renderer
            .render_event(&DeployEvent::PullCompleted {
                image: "ghcr.io/example/api:main".to_string(),
                outcome: PullOutcome::Updated,
                current: 1,
                total: 1,
            })
            .unwrap();
        let terminal = renderer
            .render_event(&DeployEvent::Completed {
                response: completed_response(),
            })
            .unwrap();
        let output = String::from_utf8(renderer.into_inner()).unwrap();

        assert_eq!(terminal.unwrap().status, DeployStatus::Completed);
        assert!(output.contains("queued: 1 image pattern(s): ghcr.io/example/*"));
        assert!(output.contains("pulled [1/1]: ghcr.io/example/api:main (updated)"));
        assert!(output.contains("Deployment completed\n"));
        assert!(output.contains("Restarted: container-api.service"));
        assert!(!output.contains('\u{1b}'));
        assert!(!output.contains('\r'));
    }

    #[test]
    fn forced_fancy_renderer_still_writes_terminal_summary() {
        let mut renderer = EventRenderer::with_draw_target(
            ResolvedOutputMode::Fancy,
            Vec::new(),
            ProgressDrawTarget::hidden(),
            Instant::now(),
        );
        renderer
            .render_event(&DeployEvent::Completed {
                response: completed_response(),
            })
            .unwrap();
        let output = String::from_utf8(renderer.into_inner()).unwrap();

        assert!(output.starts_with("Deployment completed\n"));
        assert!(output.contains("Updated:   ghcr.io/example/api:main"));
    }

    #[test]
    fn json_renderer_preserves_legacy_pretty_response() {
        let mut renderer = EventRenderer::with_draw_target(
            ResolvedOutputMode::Json,
            Vec::new(),
            ProgressDrawTarget::hidden(),
            Instant::now(),
        );
        renderer
            .render_immediate_response(&completed_response())
            .unwrap();
        let output = String::from_utf8(renderer.into_inner()).unwrap();

        assert!(output.starts_with("{\n  \"status\": \"completed\""));
        assert!(output.ends_with("\n"));
    }
}
