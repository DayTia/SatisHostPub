//! Optional, creation-only rules. Importing or loading an existing .sav never reads this draft.
use super::*;
use crate::api::world_creation::{
    CREATIVE_RULES, CreativeRule, GAME_MODE_MIN_CL, NodePurity, NodeRandomization, POWER_COSTS,
    RECIPE_COSTS, SPACE_ELEVATOR_COSTS, WorldCreation,
};
use egui::Ui;

#[derive(Default, Clone, Copy, PartialEq)]
enum Group {
    #[default]
    Costs,
    Resources,
    Creative,
}

#[derive(Default)]
pub(super) struct Draft {
    rules: WorldCreation,
    seed: String,
    group: Group,
}

fn multiplier(value: u16) -> String {
    let n = format!("{:.2}", value as f32 / 100.);
    format!("{}×", n.trim_end_matches('0').trim_end_matches('.'))
}

const TYPES: &[(NodeRandomization, &str)] = &[
    (NodeRandomization::Default, "Original"),
    (NodeRandomization::Random, "Random"),
    (NodeRandomization::BasicRich, "Basic-rich"),
    (NodeRandomization::AdvancedRich, "Advanced-rich"),
    (NodeRandomization::FossilRich, "Fossil-rich"),
];
const PURITY: &[(NodePurity, &str)] = &[
    (NodePurity::Default, "Original"),
    (NodePurity::AllPure, "All pure"),
    (NodePurity::MostlyPure, "Mostly pure"),
    (NodePurity::Average, "Average"),
    (NodePurity::MostlyImpure, "Mostly impure"),
    (NodePurity::AllImpure, "All impure"),
    (NodePurity::Random, "Random"),
];

fn selected_label<'a, T: PartialEq>(value: &T, list: &'a [(T, &str)]) -> &'a str {
    list.iter()
        .find(|(v, _)| value == v)
        .map_or("Original", |(_, name)| *name)
}

// A scroll area's inherited max rect may extend past the currently visible
// lane. Pack choices by measured button width so none disappear offscreen.
fn fitted_choices<T: Clone + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    let limit = ui.available_width().min(ui.clip_rect().width()).max(48.);
    let gap = ui.spacing().item_spacing.x;
    let widths = ui.fonts(|fonts| {
        options
            .iter()
            .map(|(_, text)| {
                fonts
                    .layout_no_wrap((*text).to_owned(), FontId::proportional(14.), TEXT)
                    .size()
                    .x
                    + 23.
            })
            .collect::<Vec<_>>()
    });
    ui.push_id(id, |ui| {
        let mut start = 0;
        while start < options.len() {
            let mut end = start + 1;
            let mut used = widths[start];
            while end < options.len() && used + gap + widths[end] <= limit {
                used += gap + widths[end];
                end += 1;
            }
            ui.push_id(start, |ui| choices(ui, "row", value, &options[start..end]));
            start = end;
        }
    });
}

fn seed_value(text: &str) -> Result<Option<i32>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.bytes().all(|n| n.is_ascii_digit()) {
        if let Ok(seed) = text.parse::<i32>() {
            return Ok((seed != 0).then_some(seed));
        }
    }
    Err("Use a whole-number seed from 0 to 2147483647, or leave it empty.")
}

impl Draft {
    pub(super) fn settings(&self, cl: Option<u32>) -> Result<WorldCreation, String> {
        let mut settings = self.rules.clone();
        settings.world_seed = seed_value(&self.seed)?;
        settings.validate(cl).map_err(|e| e.to_string())?;
        Ok(settings)
    }

    fn differences(&self, r: &WorldCreation) -> Vec<String> {
        let mut picked = Vec::new();
        for (name, value) in [
            ("Space Elevator", r.space_elevator_cost),
            ("Recipes", r.recipe_cost),
            ("Power", r.power_cost),
        ] {
            if value != 100 {
                picked.push(format!("{name} {}", multiplier(value)));
            }
        }
        if r.node_randomization != NodeRandomization::Default {
            picked.push(format!(
                "Nodes: {}",
                selected_label(&r.node_randomization, TYPES)
            ));
        }
        if r.node_purity != NodePurity::Default {
            picked.push(format!(
                "Purity: {}",
                selected_label(&r.node_purity, PURITY)
            ));
        }
        if let Some(seed) = r.world_seed {
            picked.push(format!("Seed {seed}"));
        }
        for (rule, title, _) in CREATIVE_RULES {
            if r.creative_rules.contains(rule) {
                picked.push((*title).to_owned());
            }
        }
        if let Some(tier) = r.starting_tier {
            picked.push(format!("Start at tier {tier}"));
        }
        picked
    }

    pub(super) fn review(&self, r: &WorldCreation) -> String {
        let changes = self.differences(r);
        if changes.is_empty() {
            return "The game’s original costs, resources and progression will be used.".into();
        }
        let consequence = if r.has_creative_rules() {
            "Creative Mode cannot be turned off for this save. Achievements will be permanently disabled."
        } else {
            "These Game Modes are fixed when the world is created. Achievements stay available."
        };
        format!("{}. {consequence}", changes.join(" · "))
    }

    pub(super) fn show(&mut self, ui: &mut Ui, changelist: Option<u32>) {
        let creative = self.rules.has_creative_rules();
        let changed =
            self.rules.has_game_modes() || seed_value(&self.seed).ok().flatten().is_some();
        let heading = if creative {
            "Creative world"
        } else if changed {
            "Custom game modes"
        } else {
            "Standard world"
        };
        let color = if creative || changed { ORANGE } else { MUTED };
        ui.horizontal_wrapped(|ui| {
            dashboard_art::labelled_icon(
                ui,
                25.,
                FontId::new(19., heading_font()),
                "World rules",
                TEXT,
                |ui, at| dashboard_art::Glyph::settings.paint(ui.painter(), at, 25., 255),
            );

            ui.label(RichText::new(heading).size(12.).color(color));
        });
        muted(
            ui,
            match (creative, changed) {
                (true, _) => "Creative rules selected. This save will not earn achievements.",
                (false, true) => "Custom costs or resources. Achievements are still available.",
                _ => "Keep the original game, or adjust costs, resource nodes and progression.",
            },
        );
        ui.add_space(6.);
        Frame::new().fill(WELL).corner_radius(9).inner_margin(Margin::symmetric(13, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
                choices(
                    ui,
                    "world-rules-group",
                    &mut self.group,
                    &[
                        (Group::Costs, "Costs"),
                        (Group::Resources, "Resources"),
                        (Group::Creative, "Creative"),
                    ],
                );
                ui.add_space(6.);
                if self.group != Group::Creative && changelist.is_none_or(|cl| cl < GAME_MODE_MIN_CL) {
                    muted(ui, if changelist.is_none() {
                        "You can edit this draft now. Custom costs and resources require a verified Satisfactory 1.2 or newer server."
                    } else {
                        "Your server is older than 1.2. Update it to use custom costs or resources, or reset the rules before creating the world."
                    });
                }
                    match self.group {
                        Group::Costs => {
                            muted(
                                ui,
                                "Set how much your factory needs. 1× is the original cost. These choices are locked at creation.",
                            );
                            let draw = |ui: &mut Ui, i: usize, r: &mut WorldCreation| match i {
                                0 => cost(
                                    ui,
                                    "Space Elevator",
                                    "Parts needed to finish each phase.",
                                    &mut r.space_elevator_cost,
                                    SPACE_ELEVATOR_COSTS,
                                ),
                                1 => cost(
                                    ui,
                                    "Recipes",
                                    "Ingredients consumed per recipe.",
                                    &mut r.recipe_cost,
                                    RECIPE_COSTS,
                                ),
                                _ => cost(
                                    ui,
                                    "Power",
                                    "Electricity used by machines.",
                                    &mut r.power_cost,
                                    POWER_COSTS,
                                ),
                            };
                            if ui.available_width() >= 620. {
                                ui.columns(3, |cols| {
                                    for (i, col) in cols.iter_mut().enumerate() {
                                        draw(col, i, &mut self.rules);
                                    }
                                });
                            } else {
                                for i in 0..3 {
                                    draw(ui, i, &mut self.rules);
                                }
                            }
                        }
                        Group::Resources => {
                            let resource = |ui: &mut Ui, r: &mut WorldCreation| {
                                ui.label(display("Resource mix", 15.));
                                muted(ui, "Change what deposits contain, not their locations.");
                                fitted_choices(ui, "resource-node-mix", &mut r.node_randomization, TYPES);
                            };
                            let purity = |ui: &mut Ui, r: &mut WorldCreation| {
                                ui.label(display("Node purity", 15.));
                                muted(ui, "Changes how much ore a node produces.");
                                fitted_choices(ui, "resource-node-purity", &mut r.node_purity, PURITY);
                            };
                            if ui.available_width() >= 730. {
                                ui.columns(2, |cols| {
                                    resource(&mut cols[0], &mut self.rules);
                                    purity(&mut cols[1], &mut self.rules);
                                });
                            } else {
                                resource(ui, &mut self.rules);
                                ui.add_space(5.);
                                purity(ui, &mut self.rules);
                            }
                            ui.add_space(7.);
                            let title = ui.label(display("World seed", 15.));
                            let width = ui.available_width().min(295.);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.seed)
                                    .hint_text("Use the game default")
                                    .desired_width((width - 16.).max(24.))
                                    .margin(Margin::symmetric(8, 7))
                                    .char_limit(24),
                            )
                            .labelled_by(title.id);
                            muted(ui, "Optional. Match the seed and resource settings to repeat a layout.");
                            if let Err(problem) = seed_value(&self.seed) { ui.label(RichText::new(problem).color(ORANGE)); }
                        }
                        Group::Creative => {
                            ui.label(display("Creative rules", 16.).color(ORANGE));
                            muted(
                                ui,
                                "Selecting any option here permanently disables achievements for the new save. Just viewing this tab changes nothing.",
                            );
                            let mut family = |ui: &mut Ui, unlocks: bool| {
                                ui.label(display(
                                    if unlocks {
                                        "Research & progression"
                                    } else {
                                        "Factory & wildlife"
                                    },
                                    15.,
                                ));
                                for &(rule, name, help) in CREATIVE_RULES {
                                    if matches!(
                                        rule,
                                        CreativeRule::UnlockAllTiers
                                            | CreativeRule::UnlockMam
                                            | CreativeRule::UnlockShop
                                            | CreativeRule::InstantAltRecipes
                                    ) != unlocks
                                    {
                                        continue;
                                    }
                                    let mut selected = self.rules.creative_rules.contains(&rule);
                                    let available = rule != CreativeRule::NoFuel
                                        || changelist.is_some_and(|cl| {
                                            cl >= crate::api::world_creation::NO_FUEL_MIN_CL
                                        });
                                    let help = if available {
                                        help
                                    } else {
                                        "No fuel requires Satisfactory 1.1 or newer."
                                    };
                                    if ui
                                        .add_enabled_ui(available, |ui| {
                                            controls::toggle(ui, &mut selected, name)
                                                .on_hover_text(help)
                                        })
                                        .inner
                                        .changed()
                                    {
                                        if selected {
                                            self.rules.creative_rules.insert(rule);
                                            if rule == CreativeRule::UnlockAllTiers {
                                                self.rules.starting_tier = None;
                                            }
                                        } else {
                                            self.rules.creative_rules.remove(&rule);
                                        }
                                    }
                                    ui.label(RichText::new(help).size(12.).color(MUTED));
                                }
                            };
                            if ui.available_width() >= 620. {
                                ui.columns(2, |cols| {
                                    family(&mut cols[0], false);
                                    family(&mut cols[1], true);
                                });
                            } else {
                                family(ui, false);
                                ui.add_space(5.);
                                family(ui, true);
                            }
                            ui.add_space(5.);
                            ui.label(display("Starting tier", 15.));
                            let all = self
                                .rules
                                .creative_rules
                                .contains(&CreativeRule::UnlockAllTiers);
                            muted(
                                ui,
                                if all {
                                    "All tiers will be unlocked. Switch off Unlock all tiers to pick a starting tier."
                                } else {
                                    "Leave progression unchanged, or begin at a later milestone tier."
                                },
                            );
                            ui.add_enabled_ui(!all, |ui| fitted_choices(ui, "starting-tier", &mut self.rules.starting_tier, &[
                    (None,"Standard"), (Some(1),"1"), (Some(2),"2"), (Some(3),"3"), (Some(4),"4"),
                    (Some(5),"5"), (Some(6),"6"), (Some(7),"7"), (Some(8),"8")
                ]));

                        }
                    }

        });
        ui.add_space(4.);
        // Keep a fixed footer even when edits are absent to avoid the controls jumping.
        let can_reset = changed
            || creative
            || (!self.seed.trim().is_empty() && seed_value(&self.seed).is_err());
        if button(ui, can_reset, "Reset to standard rules") {
            self.rules = WorldCreation::default();
            self.seed.clear();
        }
    }
}

fn cost(ui: &mut Ui, title: &str, help: &str, selected: &mut u16, values: &[u16]) {
    ui.push_id(title, |ui| {
        ui.add_space(3.);
        ui.label(display(title, 15.));
        ui.horizontal(|ui| {
            let i = values
                .iter()
                .position(|v| v == selected)
                .expect("supported game preset");
            if surface(ui, "−", i > 0, false, None)
                .on_hover_text(format!("Lower {title} cost"))
                .clicked()
            {
                *selected = values[i - 1];
            }
            let (rect, r) = ui.allocate_exact_size(egui::vec2(48., 30.), egui::Sense::hover());
            let value = multiplier(*selected);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &value));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                value,
                FontId::new(17., heading_font()),
                ORANGE,
            );
            if surface(ui, "+", i + 1 < values.len(), false, None)
                .on_hover_text(format!("Raise {title} cost"))
                .clicked()
            {
                *selected = values[i + 1];
            }
        });
        muted(ui, help);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeds_and_version_gate_never_fall_back_to_unintended_defaults() {
        let mut d = Draft::default();
        assert_eq!(d.settings(None).unwrap(), WorldCreation::default());
        for bad in ["-", "oops", "2.5", "2147483648", "-1"] {
            d.seed = bad.into();
            assert!(d.settings(None).is_err());
        }
        for text in ["", "  ", "0"] {
            d.seed = text.into();
            assert_eq!(
                d.settings(Some(GAME_MODE_MIN_CL - 1)).unwrap(),
                WorldCreation::default()
            );
        }
        d.seed = "2147483647".into();
        assert!(d.settings(None).is_err());
        assert_eq!(
            d.settings(Some(GAME_MODE_MIN_CL)).unwrap().world_seed,
            Some(i32::MAX)
        );
        assert!(d.settings(Some(GAME_MODE_MIN_CL - 1)).is_err());
        assert!(d.settings(Some(GAME_MODE_MIN_CL)).is_ok());
    }
}
