use crate::{installer::Status, process::LogLine, worker::View};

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
        let percent = remaining
            .split_whitespace()
            .next()?
            .trim_end_matches('%')
            .parse::<f32>()
            .ok()?;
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
            None,
        );
    }
    // Steam output is scoped to the current explicit app_update, not a prior run
    // or the metadata/bootstrap command.
    if view.notice.starts_with("Preparing a staged install") {
        for line in log.iter().rev() {
            match line.source {
                "HUB" if line.text.starts_with("SteamCMD is still running") => {
                    return Report::new(&line.text, None);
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
                    if let Some(report) = steam_progress(&line.text) {
                        return report;
                    }
                }
                _ => {}
            }
        }
        return Report::new("Preparing the server download", None);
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
        assert_eq!(steam_progress("Update state (0x81) verifying update, progress: 98.8 (3 / 4)\rUpdate state (0x81) verifying update, progress: 100.0 (4 / 4)").unwrap().label, "Verifying server files");
        assert_eq!(
            steam_progress("Update state (0x61) downloading, progress: NaN (3 / 4)"),
            None
        );
    }
}
