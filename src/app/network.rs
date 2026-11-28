use super::pages::settings_native as setting_art;
use super::{Action, Hub, ORANGE, View, button, dashboard, disclosure, display, muted, primary};
use crate::files::{
    Config,
    network::{AccessMode, GAME_PORT, RELIABLE_PORT},
};
use crate::network_tuning::Patch;
use crate::process::forwarding::{self, Rule, Wan};
use crate::process::listeners::{Binding, Protocol};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, RichText, Ui};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

#[derive(Clone, Default)]
struct Draft {
    revision: String,
    ticks: String,
    internet: String,
    lan: String,
    initial_timeout: String,
    connected_timeout: String,
    rotating_autosaves: String,
}

fn integer(input: &str, label: &str) -> Result<Option<u32>> {
    let input = input.trim();
    if input.is_empty() {
        Ok(None)
    } else {
        Ok(Some(input.parse().with_context(|| {
            format!("{label} must be a whole number")
        })?))
    }
}

impl Draft {
    fn patch(&self) -> Result<Patch> {
        let patch = Patch {
            tick_rate: integer(&self.ticks, "Tick cap")?,
            internet_rate: rate(&self.internet).context("Check the internet rate")?,
            lan_rate: rate(&self.lan).context("Check the LAN rate")?,
            initial_timeout: integer(&self.initial_timeout, "Initial connection timeout")?,
            connected_timeout: integer(&self.connected_timeout, "Active connection timeout")?,
            rotating_autosaves: integer(&self.rotating_autosaves, "Rolling auto-saves")?,
        };
        patch.validate()?;
        Ok(patch)
    }

    fn empty(&self) -> bool {
        [
            &self.ticks,
            &self.internet,
            &self.lan,
            &self.initial_timeout,
            &self.connected_timeout,
            &self.rotating_autosaves,
        ]
        .into_iter()
        .all(|value| value.trim().is_empty())
    }
}

fn rate(text: &str) -> Result<Option<u32>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    ensure!(
        !whole.is_empty()
            && whole.bytes().all(|x| x.is_ascii_digit())
            && part.len() <= 3
            && part.bytes().all(|x| x.is_ascii_digit()),
        "Enter kB/s with at most three decimal places"
    );
    let whole = whole
        .parse::<u32>()?
        .checked_mul(1000)
        .context("Rate is too large")?;
    let fraction = if part.is_empty() {
        0
    } else {
        part.parse::<u32>()? * 10_u32.pow(3 - part.len() as u32)
    };
    Ok(Some(
        whole.checked_add(fraction).context("Rate is too large")?,
    ))
}

fn kbps(value: u32) -> String {
    let fraction = value % 1000;
    if fraction == 0 {
        format!("{}", value / 1000)
    } else {
        format!("{}.{fraction:03}", value / 1000)
            .trim_end_matches('0')
            .to_owned()
    }
}

fn number_input(
    ui: &mut Ui,
    current: Option<u32>,
    unit: &str,
    value: &mut String,
    input_rate: bool,
) {
    ui.horizontal_wrapped(|ui| {
        let current = current.map(|n| if input_rate { kbps(n) } else { n.to_string() });
        let editor = egui::TextEdit::singleline(value)
            .desired_width(110.0)
            .char_limit(11)
            .hint_text(current.as_deref().unwrap_or("Game default"));
        if ui.add(editor).changed() {
            value
                .retain(|character| character.is_ascii_digit() || (input_rate && character == '.'));
        }
        muted(ui, unit);
    });
}

const TICK_PRESETS: [&str; 3] = ["30", "45", "60"];

impl Hub {
    pub(super) fn network_tuning(
        &mut self,
        ui: &mut Ui,
        view: &View,
        ready: bool,
        saves: bool,
        bandwidth: bool,
        heading: Option<setting_art::PaneHeading>,
    ) {
        use self::setting_art::{Glyph, divider, headed_panel, row};
        let installed = view.install.ready();
        let stopped = dashboard::stopped(view);
        let can_apply = ready && installed && stopped && !view.interrupted;
        let read_key = ui.make_persistent_id(("startup-config-read", &view.config.server));
        if view.net_tuning.is_none()
            && installed
            && ready
            && !ui.data(|data| data.get_temp::<bool>(read_key).unwrap_or(false))
        {
            ui.data_mut(|data| data.insert_temp(read_key, true));
            self.send(Action::ReadNetworkTuning);
        }
        let name = if saves {
            "Save storage"
        } else if bandwidth {
            "Bandwidth and timeouts"
        } else {
            "Simulation"
        };
        let tag = Some("Applies on next start");
        let read = |this: &mut Hub, ui: &mut Ui| {
            if button(ui, ready && installed, "Read configured limits") {
                this.send(Action::ReadNetworkTuning);
            }
        };
        let Some(current) = &view.net_tuning else {
            headed_panel(ui, name, tag, heading, |ui| {
                let (icon, label) = if saves {
                    (Glyph::Storage, "Rolling auto-save copies")
                } else if bandwidth {
                    (Glyph::Network, "Transfer and connection limits")
                } else {
                    (Glyph::Meter, "Server tick rate")
                };
                row(
                    ui,
                    icon,
                    label,
                    if !installed {
                        "Install the dedicated server first."
                    } else {
                        "Read the configured values from the installation."
                    },
                    |ui| read(self, ui),
                );
                if !saves && !bandwidth {
                    divider(ui);
                    self.capacity_setting(ui, view, ready);
                }
            });
            return;
        };
        let id = egui::Id::new(("satishost-startup-settings", &view.config.server, saves));
        let mut draft = ui
            .data_mut(|data| data.get_temp::<Draft>(id))
            .unwrap_or_default();
        if draft.revision != current.revision {
            draft = Draft {
                revision: current.revision.clone(),
                ..Draft::default()
            };
        }
        headed_panel(ui, name, tag, heading, |ui| {
            let custom_id = egui::Id::new((
                "satishost-custom-tick",
                &view.config.server,
                &current.revision,
            ));
            let supported = current.tick_rate.unwrap_or(30);
            if !stopped {
                muted(ui, "Stop the server before saving startup changes.");
            }
            if current.mixed {
                muted(
                    ui,
                    "Some network settings differ. Only the fields you change will be synchronized.",
                );
            }
            {
                if saves {
                    row(
                        ui,
                        Glyph::Storage,
                        "Rolling auto-save copies",
                        "How many automatic copies the game rotates for each world. Changing this does not immediately delete any save.",
                        |ui| {
                            ui.add_enabled_ui(can_apply, |ui| {
                                number_input(
                                    ui,
                                    current.rotating_autosaves.or(Some(3)),
                                    "copies",
                                    &mut draft.rotating_autosaves,
                                    false,
                                )
                            })
                        },
                    );
                } else if bandwidth {
                    for (index, (title, help, current, unit, value, rate)) in [
                        (
                            "Internet rate per player",
                            "Maximum transfer rate to each internet player.",
                            current.internet_rate,
                            "kB/s",
                            &mut draft.internet,
                            true,
                        ),
                        (
                            "General / LAN rate per player",
                            "Maximum transfer rate on the local network.",
                            current.lan_rate,
                            "kB/s",
                            &mut draft.lan,
                            true,
                        ),
                        (
                            "Initial connection timeout",
                            "How long a new connection can take before it times out.",
                            current.initial_timeout.or(Some(30)),
                            "seconds",
                            &mut draft.initial_timeout,
                            false,
                        ),
                        (
                            "Active connection timeout",
                            "How long an established connection can be unresponsive.",
                            current.connected_timeout.or(Some(30)),
                            "seconds",
                            &mut draft.connected_timeout,
                            false,
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if index > 0 {
                            divider(ui);
                        }
                        row(
                            ui,
                            if rate { Glyph::Network } else { Glyph::Clock },
                            title,
                            help,
                            |ui| {
                                ui.add_enabled_ui(can_apply, |ui| {
                                    number_input(ui, current, unit, value, rate)
                                })
                            },
                        );
                    }
                    muted(
                        ui,
                        "Changing the game's Network Quality preset can replace some custom limits.",
                    );
                } else {
                    let effective = if draft.ticks.is_empty() {
                        supported.to_string()
                    } else {
                        draft.ticks.clone()
                    };
                    let mut custom = ui.data(|data| {
                        data.get_temp::<bool>(custom_id)
                            .unwrap_or(!TICK_PRESETS.contains(&effective.as_str()))
                    });
                    row(
                        ui,
                        Glyph::Meter,
                        "Server tick rate",
                        "Choose 30 TPS (game default), up to 60 TPS. Higher rates can increase CPU use.",
                        |ui| {
                                let mut selected = if custom {
                                    "custom"
                                } else {
                                    TICK_PRESETS
                                        .into_iter()
                                        .find(|value| *value == effective)
                                        .unwrap_or("custom")
                                };
                                let prior = selected;
                                setting_art::segments_enabled(
                                    ui,
                                    "tick-cap-preset",
                                    &mut selected,
                                    &[
                                        ("30", "30 TPS"),
                                        ("45", "45 TPS"),
                                        ("60", "60 TPS"),
                                        ("custom", "Custom"),
                                    ],
                                    can_apply,
                                );
                                if prior != selected {
                                    custom = selected == "custom";
                                    if !custom {
                                        draft.ticks = selected.to_owned();
                                    }
                                }
                        },
                    );
                    if custom {
                        row(
                            ui,
                            Glyph::Meter,
                            "Custom tick cap",
                            "Enter a whole number from 1 to 60 ticks per second.",
                            |ui| {
                                ui.add_enabled_ui(can_apply, |ui| {
                                    number_input(
                                        ui,
                                        Some(supported),
                                        "TPS",
                                        &mut draft.ticks,
                                        false,
                                    )
                                })
                            },
                        );
                    }
                    ui.data_mut(|data| data.insert_temp(custom_id, custom));
                }
            }
            if !saves && !bandwidth {
                divider(ui);
                self.capacity_setting(ui, view, ready);
            }
            let patch = if draft.empty() {
                None
            } else {
                match draft.patch() {
                    Ok(patch) => Some(patch),
                    Err(error) => {
                        ui.label(RichText::new(format!("{error:#}")).color(ORANGE));
                        None
                    }
                }
            };
            divider(ui);
            ui.horizontal_wrapped(|ui| {
                read(self, ui);
                if primary(ui, can_apply && patch.is_some(), "Review startup changes")
                    && let Some(patch) = patch
                {
                    let details = [
                        patch.tick_rate.map(|n| format!("Tick cap: {n} ticks/s")),
                        patch.internet_rate.map(|n| format!("Internet per player: {} kB/s", kbps(n))),
                        patch.lan_rate.map(|n| format!("General / LAN per player: {} kB/s", kbps(n))),
                        patch.initial_timeout.map(|n| format!("Initial connection timeout: {n} s")),
                        patch.connected_timeout.map(|n| format!("Active connection timeout: {n} s")),
                        patch.rotating_autosaves.map(|n| format!("Rolling auto-save copies: {n}")),
                    ].into_iter().flatten().collect::<Vec<_>>().join("\n");
                    self.ask("Save startup changes?", format!("{details}\n\nThe game reads these settings at its next start. An existing Engine.ini is backed up."),
                        "Save for next start", Action::ApplyNetworkTuning(patch, current.revision.clone()));
                }
            });
            ui.data_mut(|data| data.insert_temp(id, draft));
        });
    }

    fn capacity_setting(&mut self, ui: &mut Ui, view: &View, ready: bool) {
        use self::setting_art::{Glyph, row};
        {
            let can_edit = ready && dashboard::stopped(view) && !view.interrupted;
            let key =
                ui.make_persistent_id(("player-cap", &view.config.server, view.config.max_players));
            let mut value = ui
                .data(|data| data.get_temp::<String>(key))
                .unwrap_or_default();
            row(
                ui,
                Glyph::Players,
                "Maximum players",
                "Satisfactory is tuned for four. More players can increase CPU, bandwidth and save times.",
                |ui| {
                    ui.add_enabled_ui(can_edit, |ui| {
                        number_input(
                            ui,
                            view.config.max_players.map(u32::from),
                            "players",
                            &mut value,
                            false,
                        );
                    });
                    let max = value.parse::<u8>().ok().filter(|n| (1..=127).contains(n));
                    if !value.is_empty() && max.is_none() {
                        muted(ui, "Enter 1–127 players.");
                    }
                    if !value.is_empty() || view.config.max_players.is_some() {
                        ui.horizontal_wrapped(|ui| {
                            if primary(
                                ui,
                                can_edit && max.is_some() && max != view.config.max_players,
                                "Save player limit",
                            ) {
                                let mut cfg = view.config.clone();
                                cfg.max_players = max;
                                self.send(Action::Configure(Box::new(cfg)));
                            }
                            if button(
                                ui,
                                can_edit && view.config.max_players.is_some(),
                                "Use server default",
                            ) {
                                let mut cfg = view.config.clone();
                                cfg.max_players = None;
                                self.send(Action::Configure(Box::new(cfg)));
                            }
                        });
                    }
                },
            );
            ui.data_mut(|data| data.insert_temp(key, value));
        }
    }
}

#[derive(Clone)]
struct AccessDraft {
    origin: Config,
    mode: AccessMode,
    port: String,
    reliable: String,
    external: String,
    bind: String,
}

impl AccessDraft {
    fn new(config: &Config) -> Self {
        Self {
            mode: config.access_mode(),
            port: config.port.to_string(),
            reliable: config
                .reliable_port
                .map(|port| port.to_string())
                .unwrap_or_default(),
            external: config
                .external_reliable_port
                .map(|port| port.to_string())
                .unwrap_or_default(),
            bind: config
                .bind
                .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
                .map(|ip| ip.to_string())
                .unwrap_or_default(),
            origin: config.clone(),
        }
    }

    fn read(&self, local: &[Ipv4Addr]) -> Result<Config> {
        fn optional<T: std::str::FromStr>(text: &str, name: &str) -> Result<Option<T>> {
            if text.trim().is_empty() {
                return Ok(None);
            }
            text.trim()
                .parse()
                .map(Some)
                .map_err(|_| anyhow::anyhow!("Invalid {name}"))
        }
        let mut config = self.origin.clone();
        config.access_mode = Some(self.mode);
        config.port =
            optional(&self.port, "game and API port")?.context("Enter the game and API port")?;
        config.reliable_port = optional(&self.reliable, "reliable port")?;
        config.external_reliable_port = if self.mode == AccessMode::Internet {
            optional(&self.external, "external reliable port")?
        } else {
            None
        };
        config.bind = if self.mode == AccessMode::ThisPc {
            None
        } else {
            optional(&self.bind, "IPv4 interface address")?
        };
        config.validate()?;
        if let Some(ip) = config.effective_bind().filter(|ip| !ip.is_loopback()) {
            ensure!(
                local.contains(&ip),
                "The bind address is not assigned to this PC."
            );
        }
        Ok(config)
    }

    fn changed(&self) -> bool {
        let original = Self::new(&self.origin);
        self.mode != original.mode
            || self.port != original.port
            || self.reliable != original.reliable
            || self.external != original.external
            || self.bind != original.bind
    }
}

// Quick Setup shares the same next-start settings and validation as the advanced
// page without offering adapter, port, or router changes.
pub(super) fn guided_access_config(view: &View, mode: AccessMode) -> Result<Config> {
    let mut draft = AccessDraft::new(&view.config);
    draft.mode = mode;
    draft.read(&view.local_ipv4)
}

fn field_port(ui: &mut Ui, title: &str, hint: &str, value: &mut String) {
    ui.horizontal_wrapped(|ui| {
        if !title.is_empty() {
            ui.label(title);
        }
        if ui
            .add(
                egui::TextEdit::singleline(value)
                    .char_limit(5)
                    .desired_width(70.)
                    .hint_text(hint),
            )
            .changed()
        {
            value.retain(|character| character.is_ascii_digit());
        }
    });
}

pub(super) fn management_label(view: &View) -> String {
    view.network_management.map_or_else(
        || "Local management endpoint not verified".to_owned(),
        |socket| format!("Management endpoint: {socket}"),
    )
}

fn mode_label(mode: AccessMode) -> &'static str {
    match mode {
        AccessMode::ThisPc => "This PC only",
        AccessMode::Lan => "Local network (LAN)",
        AccessMode::Internet => "Internet",
    }
}

fn addresses(
    mode: AccessMode,
    bindings: &[Binding],
    port: u16,
    local: &[Ipv4Addr],
    manual: Option<Ipv4Addr>,
) -> Vec<Ipv4Addr> {
    let candidate = |ip| {
        bindings.iter().any(|tcp| {
            tcp.port == port
                && tcp.covers_ipv4(ip)
                && tcp.protocol == Protocol::Tcp
                && bindings.iter().any(|udp| {
                    udp.pid == tcp.pid
                        && udp.port == port
                        && udp.covers_ipv4(ip)
                        && udp.protocol == Protocol::Udp
                })
        })
    };
    match mode {
        AccessMode::ThisPc => [Ipv4Addr::LOCALHOST]
            .into_iter()
            .filter(|ip| candidate(*ip))
            .collect(),
        AccessMode::Lan | AccessMode::Internet => local
            .iter()
            .copied()
            .filter(|ip| manual.is_none_or(|manual| manual == *ip) && candidate(*ip))
            .collect(),
    }
}

pub(super) fn verified_rail_address(view: &View) -> Option<String> {
    let cfg = &view.config;
    if view.stopping
        || !matches!(
            view.link,
            super::Link::Connected | super::Link::TokenNeeded | super::Link::TokenRejected
        )
    {
        return None;
    }
    let mode = cfg.access_mode();
    let local = addresses(
        mode,
        view.network_bindings.as_deref().unwrap_or_default(),
        cfg.port,
        &view.local_ipv4,
        cfg.effective_bind(),
    );
    let label = if mode == AccessMode::ThisPc {
        "PC"
    } else {
        "LAN"
    };
    local
        .first()
        .map(|ip| format!("{label}  {ip}:{}", cfg.port))
}

impl Hub {
    pub(super) fn overview_join(&mut self, ui: &mut Ui, view: &View, ready: bool) {
        use super::Link;
        let cfg = &view.config;
        let mode = cfg.access_mode();
        let online = !view.stopping
            && matches!(
                view.link,
                Link::Connected | Link::TokenNeeded | Link::TokenRejected
            );
        dashboard::card(ui, |ui| {
            ui.set_min_height(if mode == AccessMode::Internet {
                108.
            } else {
                112.
            });
            ui.horizontal_wrapped(|ui| {
                super::dashboard_art::title(
                    ui,
                    super::dashboard_art::Glyph::join,
                    "Join your server",
                    17.,
                );
                muted(ui, mode_label(mode));
            });
            muted(ui, "In the game: Server Manager › Add Server.");
            if !online {
                muted(ui, "Addresses appear once the server is listening.");
                return;
            }
            let local = addresses(
                mode,
                view.network_bindings.as_deref().unwrap_or_default(),
                cfg.port,
                &view.local_ipv4,
                cfg.effective_bind(),
            );
            ui.add_space(4.);
            if local.is_empty() {
                muted(ui, "No matching local TCP and UDP listeners verified.");
            }
            for ip in local {
                let scope = if mode == AccessMode::ThisPc { "THIS PC" } else { "LOCAL NETWORK" };
                overview_address(ui, scope, SocketAddrV4::new(ip, cfg.port).to_string());
            }
            if mode != AccessMode::Internet {
                return;
            }
            ui.add_space(6.);
            if !view.router_status.as_ref().is_some_and(|r| matches!(forwarding::wan_address(r.wan, cfg.port), Wan::Public(_))) {
                ui.label(RichText::new("Internet access").size(13.).color(super::TEXT));
            }
            let router = view.router_status.as_ref();
            match forwarding::wan_address(router.and_then(|status| status.wan), cfg.port) {
                Wan::Public(address) => {
                    overview_address(ui, "INTERNET", address.to_string());
                    muted(
                        ui,
                        "Reported by your router. Test joining from another network to confirm access.",
                    );
                }
                Wan::Shared => muted(
                    ui,
                    "Your router reports a shared carrier address (likely CGNAT).",
                ),
                Wan::Private => muted(
                    ui,
                    "Your router reports a private address, not a public IP.",
                ),
                Wan::Unknown => muted(ui, "No public address reported yet."),
            };
            if !router.is_some_and(|status| status.has_owned)
                && button(
                    ui,
                    ready && view.owned && matches!(view.link, Link::Connected),
                    "Check router for public IP",
                )
            {
                self.send(Action::ReviewForwarding);
            }
        });
    }
    pub(super) fn player_access(&mut self, ui: &mut Ui, view: &View, ready: bool, heading: Option<setting_art::PaneHeading>) {
        use self::setting_art::{Glyph, headed_panel, row};
        let saved_mode = view.config.access_mode();
        let (id, mut draft, edit) = Self::access_inputs(ui, view, ready);
        let compact = heading.is_none() && ui.clip_rect().height() < 390.;
        let controls = |ui: &mut Ui, mode: &mut AccessMode| {
                setting_art::segments_enabled(
                    ui,
                    "player-access-mode",
                    mode,
                    &[
                        (AccessMode::ThisPc, mode_label(AccessMode::ThisPc)),
                        (AccessMode::Lan, mode_label(AccessMode::Lan)),
                        (AccessMode::Internet, mode_label(AccessMode::Internet)),
                    ],
                    edit,
                );
        };
        if compact {
            controls(ui, &mut draft.mode);
            self.save_access_inputs(ui, view, &draft, edit);
            muted(ui, draft.mode.description());
        } else {
            headed_panel(ui, "Reachability", None, heading, |ui| {
                let help = draft.mode.description();
                row(ui, Glyph::Globe, "Access mode", help, |ui| {
                    controls(ui, &mut draft.mode)
                });
                self.save_access_inputs(ui, view, &draft, edit);
            });
        }
        if !dashboard::stopped(view) {
            muted(ui, "Stop the server to change how players join.");
        }
        if button(ui, true, "Ports and network adapter") {
            self.settings_tab = super::SettingsTab::Connection;
        }
        super::dashboard::card(ui, |ui| show_player_status(ui, view));
        if saved_mode == AccessMode::Internet {
            self.router_forwarding(ui, view, ready);
        }
        ui.data_mut(|data| data.insert_temp(id, draft));
    }

    pub(super) fn connection_ports(&mut self, ui: &mut Ui, view: &View, ready: bool, heading: Option<setting_art::PaneHeading>) {
        use self::setting_art::{Glyph, divider, headed_panel, row};
        let (id, mut draft, edit) = Self::access_inputs(ui, view, ready);
        headed_panel(
            ui,
            "Management endpoint",
            Some("Applies on next start"),
            heading,
            |ui| {
                muted(ui, management_label(view));
                if !edit {
                    muted(
                        ui,
                        "To edit the ports, stop the server and remove any forwarding rules created by SatisHost.",
                    );
                }
                ui.add_enabled_ui(edit, |ui| {
                row(ui, Glyph::Port, "Game and API port", "TCP and UDP use the same port. On the router it must use the same number inside and outside.", |ui|
                    field_port(ui, "", "7777", &mut draft.port));
                divider(ui);
                row(ui, Glyph::Network, "Bind address", "Choose a specific IPv4 adapter or leave it automatic.", |ui| {
                    ui.add_enabled_ui(draft.mode != AccessMode::ThisPc, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut draft.bind).desired_width(135.).hint_text("Automatic"));
                    });
                });
                divider(ui);
                row(ui, Glyph::Port, "Reliable TCP port", "Optional override for builds that support reliable messaging.", |ui|
                    field_port(ui, "", "8888", &mut draft.reliable));
                if draft.mode == AccessMode::Internet {
                    divider(ui);
                    row(ui, Glyph::Port, "External reliable port", "On the router, leave blank to use the same TCP port.", |ui|
                        field_port(ui, "", "Same port", &mut draft.external));
                }
            });
                if !view.local_ipv4.is_empty() {
                    let addresses = view
                        .local_ipv4
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" · ");
                    muted(ui, format!("Addresses on this PC: {addresses}"));
                }
                self.save_access_inputs(ui, view, &draft, edit);
            },
        );
        ui.data_mut(|data| data.insert_temp(id, draft));
    }

    fn access_inputs(ui: &Ui, view: &View, ready: bool) -> (egui::Id, AccessDraft, bool) {
        let id = egui::Id::new(("satishost-player-access-draft", &view.config.server));
        let draft = ui
            .data(|data| data.get_temp::<AccessDraft>(id))
            .filter(|draft| draft.origin == view.config)
            .unwrap_or_else(|| AccessDraft::new(&view.config));
        let edit = ready
            && dashboard::stopped(view)
            && !view
                .router_status
                .as_ref()
                .is_some_and(|status| status.has_owned);
        (id, draft, edit)
    }

    fn save_access_inputs(&mut self, ui: &mut Ui, view: &View, draft: &AccessDraft, edit: bool) {
        if draft.changed() {
            ui.horizontal_wrapped(|ui| {
                muted(
                    ui,
                    format!(
                        "Unsaved changes · saved mode: {}",
                        mode_label(view.config.access_mode())
                    ),
                );
                if primary(ui, edit, "Save for next start") {
                    match draft.read(&view.local_ipv4) {
                        Ok(config) => self.send(Action::Configure(Box::new(config))),
                        Err(error) => self.input_error = error.to_string(),
                    }
                }
            });
        }
    }

    fn router_forwarding(&mut self, ui: &mut Ui, view: &View, ready: bool) {
        super::dashboard::card(ui, |ui| {
            ui.label(display("Router forwarding", 17.0));
            let routable = ready && view.owned && matches!(view.link, super::Link::Connected);
            if let Some(issue) = &view.router_issue {
                ui.add(egui::Label::new(RichText::new(issue).color(ORANGE)).wrap());
            }
            if let Some(status) = &view.router_status {
                muted(
                    ui,
                    format!("Router {} · this PC {}", status.router, status.local),
                );
                if let Some(wan) = status.wan {
                    muted(ui, format!("Router WAN address: {wan}. This is not an Internet reachability test."));
                }
                for (port, rule) in &status.ports {
                    let detail = match rule {
                        Rule::Available => "Not forwarded",
                        Rule::AlreadyMatches => "Matching existing rule · unchanged",
                        Rule::Conflicting => "Conflicting rule · unchanged",
                        Rule::OpenedBySatisHost => "Temporary rule confirmed",
                        Rule::Unverified => "Not verified",
                    };
                    muted(
                        ui,
                        format!(
                            "{} {} → {} · {detail}",
                            port.external, port.protocol, port.internal
                        ),
                    );
                }
                if status.has_owned {
                    if button(ui, ready, "Close SatisHost’s ports") {
                        self.send(Action::ReleaseForwarding);
                    }
                    muted(
                        ui,
                        "Only SatisHost’s rules are removed. Temporary leases expire if the router cannot be reached.",
                    );
                }
                if status.can_enable && primary(ui, routable, "Open temporary ports…") {
                    let summary = status
                        .ports
                        .iter()
                        .filter(|(_, rule)| *rule == Rule::Available)
                        .map(|(port, _)| {
                            format!(
                                "{} {} → {}:{}",
                                port.protocol, port.external, status.local, port.internal
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(
                            "
",
                        );
                    self.ask("Open these ports on your router?", format!(
                        "Players outside your network could reach the game, including its authenticated API on the shared port. No firewall settings change. Existing rules are not replaced.

{summary}

SatisHost renews its five-minute leases while this server is running. This does not verify that players can connect from the Internet."
                    ), "Open temporary ports", Action::EnableForwarding(status.plan_id));
                }
            } else {
                muted(
                    ui,
                    "No router rules have been checked. Selecting Internet did not open any ports.",
                );
            }
            if !view
                .router_status
                .as_ref()
                .is_some_and(|status| status.has_owned)
                && button(ui, routable, "Check router")
            {
                self.send(Action::ReviewForwarding);
            }
            if !routable {
                muted(
                    ui,
                    "Start and connect a server launched by SatisHost to check automatic forwarding.",
                );
            }
            disclosure(
                ui,
                "manual-player-forwarding",
                "Manual forwarding",
                false,
                |ui| {
                    let cfg = &view.config;
                    muted(
                        ui,
                        format!(
                            "In the router, forward {} TCP and UDP to the same port on the server PC’s LAN address.",
                            cfg.port
                        ),
                    );
                    let reliable = cfg.reliable_port.unwrap_or(RELIABLE_PORT);
                    let external = cfg.external_reliable_port.unwrap_or(reliable);
                    muted(
                        ui,
                        format!(
                            "For 1.1+, check the reliable port in Logs first. If the engine uses {reliable} TCP, forward {external} TCP to it. The engine can choose a different port when left on automatic."
                        ),
                    );
                    muted(
                        ui,
                        "Confirm your router and host firewall settings separately, then try joining from another network. SatisHost does not change the firewall or run external connectivity tests.",
                    );
                },
            );
        });
    }
}

fn show_player_status(ui: &mut Ui, view: &View) {
    let cfg = &view.config;
    let mode = cfg.access_mode();
    let observed = view.network_bindings.as_deref().unwrap_or_default();
    let player_addresses = addresses(
        mode,
        observed,
        cfg.port,
        &view.local_ipv4,
        cfg.effective_bind(),
    );
    ui.label(display("Address for players", 17.0));
    muted(
        ui,
        format!(
            "{} · {}",
            if dashboard::stopped(view) {
                "Saved mode"
            } else {
                "Selected configuration"
            },
            mode_label(mode)
        ),
    );
    match mode {
        AccessMode::Internet => {
            let status = view.router_status.as_ref();
            match forwarding::wan_address(status.and_then(|status| status.wan), cfg.port) {
                Wan::Public(address) => {
                    copy_address(ui, address.to_string());
                    muted(
                        ui,
                        "Address reported by the router. External access has not been verified.",
                    );
                }
                Wan::Shared => muted(
                    ui,
                    "The router reports a shared carrier address (probable CGNAT). Ask your provider about public IPv4.",
                ),
                Wan::Private => muted(
                    ui,
                    "The router reports a private address. Another router or provider may be translating the connection.",
                ),
                Wan::Unknown => muted(ui, "Public IPv4 unknown · external access not verified."),
            }
        }
        _ if dashboard::stopped(view) => muted(ui, "Start the server to observe the game address."),
        _ if player_addresses.is_empty() && view.network_bindings.is_none() => {
            muted(ui, "Windows has not verified the server sockets.")
        }
        _ if player_addresses.is_empty() => muted(
            ui,
            "No matching IPv4 game sockets have been observed for this mode.",
        ),
        _ => {
            for address in player_addresses {
                copy_address(ui, SocketAddrV4::new(address, cfg.port).to_string());
            }
            if mode == AccessMode::Lan {
                muted(
                    ui,
                    "Local address candidates. If you see more than one, use the adapter that shares the player’s network. Joining from another device is not verified.",
                );
            }
        }
    }
    if mode == AccessMode::ThisPc && observed.iter().any(|binding| !binding.local_only()) {
        ui.label(
            RichText::new(
                "Windows reports non-loopback sockets. Local-only access is not verified.",
            )
            .color(ORANGE),
        );
    }
    if mode == AccessMode::Lan {
        muted(
            ui,
            "SatisHost does not remove existing router or firewall rules.",
        );
    }
    ui.add_space(5.);
    ui.label(display("Server binding", 14.0));
    let planned = cfg.effective_bind().map_or_else(
        || "Game default / any interface".to_owned(),
        |ip| ip.to_string(),
    );
    muted(
        ui,
        format!("Configured: {planned} · {} TCP + UDP", cfg.port),
    );
    let reliable = cfg.reliable_port.unwrap_or(RELIABLE_PORT);
    muted(
        ui,
        format!(
            "Reliable Messaging (1.1+): {reliable} TCP{}",
            if cfg.reliable_port.is_none() {
                " expected by default"
            } else {
                " configured"
            }
        ),
    );
    disclosure(
        ui,
        "player-observed-sockets",
        "Observed sockets and defaults",
        false,
        |ui| {
            muted(
                ui,
                format!(
                    "Game defaults: {GAME_PORT} TCP + UDP · {RELIABLE_PORT} reliable TCP (1.1+)"
                ),
            );
            if observed.is_empty() {
                muted(ui, "No game sockets verified yet.");
            }
            for binding in observed
                .iter()
                .filter(|binding| binding.port == cfg.port || binding.protocol == Protocol::Tcp)
            {
                let label = if binding.port == cfg.port {
                    "Game / API"
                } else if binding.port == reliable {
                    "Expected reliable port"
                } else {
                    "Other server TCP socket · role unknown"
                };
                muted(
                    ui,
                    format!(
                        "{label}: {} {}",
                        SocketAddr::new(binding.address, binding.port),
                        binding.protocol
                    ),
                );
            }
            if let Some(reliable) = cfg.reliable_port_for(view.install.changelist)
                && !observed
                    .iter()
                    .any(|binding| binding.port == reliable && binding.protocol == Protocol::Tcp)
            {
                muted(
                    ui,
                    format!(
                        "Reliable TCP {reliable} not observed. The engine can choose another free port; check Logs."
                    ),
                );
            }
            muted(ui, management_label(view));
        },
    );
}

fn overview_address(ui: &mut Ui, scope: &'static str, address: String) {
    use super::{Frame, MUTED, Margin, TEXT};
    Frame::new()
        .fill(super::WELL)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(9, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, row) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 42.),
                    egui::Sense::hover(),
                );
                let p = ui.painter_at(rect);
                let font = egui::FontId::proportional(12.);
                let label_width = ["Copy address", "Copied"]
                    .into_iter()
                    .map(|text| p.layout_no_wrap(text.into(), font.clone(), MUTED).size().x)
                    .fold(0., f32::max);
                // 26pt for the icon and gap, plus a real trailing inset.
                // Preserve room for the address before choosing the text variant.
                let labelled_width = (26. + label_width + 12.).ceil();
                let with_label = rect.width() >= (labelled_width + 145.).max(270.);
                let edge = if with_label { labelled_width } else { 33. }.min(rect.width());
                let button_rect = egui::Rect::from_min_max(
                    rect.right_top() - egui::vec2(edge, -6.),
                    rect.right_bottom() - egui::vec2(0., 6.),
                );
                let response = ui.interact(button_rect, row.id.with("copy"), egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Copy address")
                });
                let when = ui.input(|input| input.time);
                let receipt = response.id.with("receipt");
                if response.clicked() {
                    ui.ctx().copy_text(address.clone());
                    ui.data_mut(|data| data.insert_temp(receipt, when + 1.2));
                }
                let copied = ui.data(|data| data.get_temp::<f64>(receipt)).is_some_and(|until| until > when);
                if copied {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                }
                let hover = super::eased(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus());
                let press = super::eased(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on());
                let success = super::eased(ui.ctx(), response.id.with("copied"), copied);
                let face = button_rect.shrink(1.4 * press);
                p.rect_filled(face, 7., egui::Color32::from_gray(54)
                    .lerp_to_gamma(super::ORANGE.gamma_multiply(0.56), hover)
                    .lerp_to_gamma(super::GREEN.gamma_multiply(0.5), success));
                let addr = egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(button_rect.left() - 6., rect.bottom()),
                );
                p.with_clip_rect(addr).text(
                    addr.left_top() + egui::vec2(1., 2.),
                    egui::Align2::LEFT_TOP,
                    scope,
                    egui::FontId::new(10., super::heading_font()),
                    if scope == "INTERNET" { super::ORANGE } else { super::BLUE },
                );
                p.with_clip_rect(addr).text(
                    addr.left_center() + egui::vec2(0., 7.),
                    egui::Align2::LEFT_CENTER,
                    &address,
                    egui::FontId::new(16., super::heading_font()),
                    TEXT,
                );
                let icon_x = if !with_label {
                    button_rect.center().x
                } else {
                    button_rect.left() + 13.
                };
                let icon_offset = if with_label {
                    super::dashboard_art::optical_offset(&p, egui::FontId::proportional(12.))
                } else {
                    0.
                };
                super::dashboard_art::Glyph::copy.paint(
                    &p,
                    egui::pos2(icon_x, rect.center().y + icon_offset),
                    14.,
                    255,
                );
                if with_label {
                    p.text(
                        button_rect.left_center() + egui::vec2(26., 0.),
                        egui::Align2::LEFT_CENTER,
                        if copied { "Copied" } else { "Copy address" },
                        font,
                        MUTED.lerp_to_gamma(TEXT, hover.max(success)),
                    );
                }
                response.on_hover_text(if copied { "Address copied".to_owned() } else { format!("Copy {address}") });
            });
        });
}

fn copy_address(ui: &mut Ui, address: String) {
    ui.horizontal_wrapped(|ui| {
        ui.label(&address);
        let (icon, _) = ui.allocate_exact_size(egui::vec2(15., 30.), egui::Sense::hover());
        let response = super::surface(ui, "Copy address", true, false, None);
        let y = response.rect.center().y
            + super::dashboard_art::optical_offset(ui.painter(), egui::FontId::proportional(14.));
        super::dashboard_art::Glyph::copy.paint(
            ui.painter(),
            egui::pos2(icon.center().x, y),
            15.,
            255,
        );
        if response.clicked() {
            ui.ctx().copy_text(address);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn overview_copy_caption_fits_and_both_sizes_copy_the_full_endpoint() {
        let endpoint = "203.0.113.124:7777";
        for (width, wants_label) in [(325_f32, true), (245_f32, false)] {
            let ctx = egui::Context::default();
            super::super::theme(&ctx);
            let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 110.));
            let run = |events| ctx.run(
                egui::RawInput { screen_rect: Some(canvas), events, ..Default::default() },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        super::overview_address(ui, "INTERNET", endpoint.to_owned());
                    });
                },
            );
            let first = run(Vec::new());
            let copy = first.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == "Copy address" => {
                    let visible = t.visual_bounding_rect();
                    assert!(shape.clip_rect.contains_rect(visible) && canvas.contains_rect(visible));
                    Some(visible)
                }
                _ => None,
            });
            assert_eq!(copy.is_some(), wants_label);
            let target = egui::pos2(width - 30., 31.);
            let mut output = egui::FullOutput::default();
            for pressed in [true, false] {
                output.append(run(vec![
                    egui::Event::PointerMoved(target),
                    egui::Event::PointerButton { pos: target, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
                ]));
            }
            assert!(output.platform_output.commands.iter().any(|c| matches!(c,
                egui::OutputCommand::CopyText(s) if s == endpoint)));
        }
    }
    use super::*;

    #[test]
    fn internet_mode_keeps_the_verified_local_join_address() {
        let local = Ipv4Addr::new(192, 168, 2, 5);
        let fallback = Ipv4Addr::new(192, 168, 2, 6);
        let make = |protocol, pid| Binding {
            address: local.into(),
            port: GAME_PORT,
            protocol,
            pid,
        };
        let tcp = make(Protocol::Tcp, 45);
        let udp = make(Protocol::Udp, 45);
        let local_ips = [local, fallback];
        assert_eq!(
            addresses(
                AccessMode::Internet,
                &[tcp, udp],
                GAME_PORT,
                &local_ips,
                None
            ),
            vec![local]
        );
        assert!(
            addresses(
                AccessMode::Internet,
                &[tcp, make(Protocol::Udp, 46)],
                GAME_PORT,
                &local_ips,
                None
            )
            .is_empty()
        );
    }

    #[test]
    fn rate_display_roundtrips_bytes_without_unit_loss() -> Result<()> {
        for input in [10_000, 300_100, 300_005, 10_000_000] {
            assert_eq!(rate(&kbps(input))?, Some(input));
        }
        assert!(rate("300.0001").is_err());
        assert!(rate("1,000").is_err());
        Ok(())
    }
}
