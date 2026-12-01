use crate::{
    installer::{Phase, Status},
    process::LogLine,
    worker::View,
};

#[derive(Debug, PartialEq)]
pub(crate) struct Report {
    pub label: String,
    pub percent: Option<f32>,
}

impl Report {
    fn new(label: impl Into<String>, percent: Option<f32>) -> Self {
        Self {
            label: label.into(),
            percent,
        }
    }
}

fn steam_progress(line: &str) -> Option<Report> {
    for chunk in line.split('\r').rev() {
        let chunk = chunk.trim();
        if !chunk.starts_with("Update state ") {
            continue;
        }
        let Some((phase, remaining)) = chunk.split_once(", progress:") else {
            continue;
        };
        let Some(percent) = remaining
            .split_whitespace()
            .next()
            .and_then(|value| value.trim_end_matches('%').parse::<f32>().ok())
        else {
            continue;
        };
        if !(0.0..=100.0).contains(&percent) {
            continue;
        }
        let label = if phase.contains("verifying") {
            "Verifying server files"
        } else if phase.contains("downloading") {
            "Downloading server files"
        } else if phase.contains("staging") || phase.contains("committing") {
            "Installing server files"
        } else if phase.contains("preallocating") {
            "Reserving space for server files"
        } else {
            continue;
        };
        return Some(Report::new(label, Some(percent)));
    }
    None
}

pub(crate) fn current(view: &View, log: &[LogLine]) -> Report {
    if let Status::Running {
        phase, cancelling, ..
    } = view.steam_setup
    {
        return Report::new(
            if cancelling {
                "Stopping SteamCMD setup"
            } else {
                phase.label()
            },
            match (cancelling, phase) {
                (false, Phase::Downloading(Some(percent)) | Phase::RuntimeDownload(percent)) => {
                    Some(f32::from(percent))
                }
                _ => None,
            },
        );
    }
    // Steam output is scoped to the current explicit app_update, not a prior run
    // or the metadata/bootstrap command.
    if view.notice.starts_with("Preparing a staged install") {
        let mut waiting = false;
        for line in log.iter().rev() {
            match line.source {
                "HUB" if line.text.starts_with("SteamCMD is still running") => {
                    waiting = true;
                }
                "HUB" if line.text.starts_with("Active Steam build") => {
                    return Report::new("Finishing the server installation", None);
                }
                "HUB" if line.text == "Checking the downloaded server files" => {
                    return Report::new("Checking the downloaded server files", None);
                }
                "HUB" if line.text.starts_with("SteamCMD target build") => {
                    return Report::new("Waiting for Steam to start the download", None);
                }
                "HUB" if line.text.starts_with("Preparing a staged install") => break,
                "STEAM OUT" => {
                    if line
                        .text
                        .to_ascii_lowercase()
                        .contains("verifying installation")
                    {
                        return Report::new("SteamCMD is verifying its installation", None);
                    }
                    if line.text.starts_with("Success! App '1690800'") {
                        return Report::new("Checking the downloaded server files", None);
                    }
                    if let Some(mut report) = steam_progress(&line.text) {
                        if waiting {
                            report.label.push_str(" (last reported)");
                        }
                        return report;
                    }
                }
                _ => {}
            }
        }
        return Report::new(
            if waiting {
                "Waiting for SteamCMD progress"
            } else {
                "Preparing the server download"
            },
            None,
        );
    }
    if view.server_updating {
        return Report::new("Checking Steam for the target server build", None);
    }
    if view.first_installing || view.busy {
        for line in log.iter().rev() {
            if line.source == "HUB" && line.text.starts_with("SteamCMD executable") {
                break;
            }
            if line.source == "STEAM OUT"
                && line
                    .text
                    .to_ascii_lowercase()
                    .contains("verifying installation")
            {
                return Report::new("SteamCMD is verifying its installation", None);
            }
            if line.source == "HUB" && line.text.starts_with("SteamCMD is still running") {
                return Report::new(&line.text, None);
            }
        }
    }
    if view.notice.is_empty()
        || view
            .notice
            .starts_with("Preparing the first server install")
    {
        Report::new("Checking the server folder and SteamCMD", None)
    } else {
        Report::new(&view.notice, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steamcmd_reports_measured_archive_and_runtime_but_not_guesses() {
        use crate::installer::{Intent, Plan};

        let report = |phase, cancelling| {
            current(
                &View {
                    steam_setup: Status::Running {
                        plan: Plan {
                            id: "test".into(),
                            intent: Intent::Install,
                            previous_override: None,
                            previous_selection: None,
                        },
                        phase,
                        cancelling,
                    },
                    ..View::default()
                },
                &[],
            )
        };
        assert_eq!(
            report(Phase::Downloading(Some(42)), false).percent,
            Some(42.)
        );
        assert_eq!(report(Phase::Downloading(None), false).percent, None);
        assert_eq!(report(Phase::Bootstrap, false).percent, None);
        assert_eq!(report(Phase::RuntimeDownload(57), false).percent, Some(57.));
        assert_eq!(report(Phase::RuntimeInstalling, false).percent, None);
        assert_eq!(report(Phase::RuntimeDownload(57), true).percent, None);
        assert_eq!(report(Phase::Downloading(Some(42)), true).percent, None);
    }

    #[test]
    fn uses_only_real_progress_for_this_server_download() {
        let line = |source, text: &str| LogLine {
            time: String::new(),
            source,
            text: text.into(),
        };
        let v = View {
            notice: "Preparing a staged install of Steam build 123".into(),
            ..View::default()
        };
        let logs = [
            line(
                "STEAM OUT",
                "Update state (0x61) downloading, progress: 90.00 (123 / 456)",
            ),
            line("HUB", "Preparing a staged install of Steam build 123"),
            line("HUB", "SteamCMD target build 123"),
            line(
                "STEAM OUT",
                "Update state (0x61) downloading, progress: 21.25 (1 / 4)",
            ),
        ];
        assert_eq!(current(&v, &logs).percent, Some(21.25));
        assert_eq!(current(&v, &logs[..3]).percent, None);
        assert_eq!(current(&v, &logs[..2]).percent, None);
        let mut stalled = logs.to_vec();
        stalled.push(line(
            "HUB",
            "SteamCMD is still running; no new progress has been reported.",
        ));
        let last = current(&v, &stalled);
        assert_eq!(last.percent, Some(21.25));
        assert!(last.label.contains("last reported"));
        stalled.push(line("HUB", "Checking the downloaded server files"));
        assert_eq!(current(&v, &stalled).percent, None);
        assert_eq!(steam_progress("Update state (0x81) verifying update, progress: 98.8 (3 / 4)\rUpdate state (0x81) verifying update, progress: 100.0 (4 / 4)").unwrap().label, "Verifying server files");
        assert_eq!(
            steam_progress("Update state (0x61) downloading, progress: NaN (3 / 4)"),
            None
        );
    }
}
