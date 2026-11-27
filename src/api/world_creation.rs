//! Values accepted by the vanilla dedicated server when it creates a session.
//!
//! Coffee Stain's 1.2 release notes give the user-facing choices. FactoryGame.h
//! and FGGameState.h (as shipped in the Satisfactory Modding SDK) give the
//! GameMode setting identifiers, engine enum discriminants and signed seed type.
//! The US_* selector assets give the Creative setting identifiers and tier values.

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// First changelist with the documented world-creation Game Modes (1.2.0 EXP).
pub const GAME_MODE_MIN_CL: u32 = 480_321;
/// Coffee Stain's 1.1.0 Experimental notes explicitly introduce No Fuel.
pub const NO_FUEL_MIN_CL: u32 = 403_662;
pub const SPACE_ELEVATOR_COSTS: &[u16] = &[25, 50, 75, 100, 200, 500, 1000, 2500, 5000, 10000];
pub const RECIPE_COSTS: &[u16] = &[25, 50, 75, 100, 125, 150, 175, 200];
pub const POWER_COSTS: &[u16] = &[25, 50, 75, 100, 200, 500];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum NodeRandomization {
    #[default]
    Default = 0,
    Random = 1,
    BasicRich = 2,
    AdvancedRich = 3,
    FossilRich = 4,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum NodePurity {
    #[default]
    Default = 0,
    AllPure = 1,
    MostlyPure = 5,
    Average = 2,
    MostlyImpure = 6,
    AllImpure = 3,
    Random = 4,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CreativeRule {
    NoPower,
    NoUnlockCost,
    InstantAltRecipes,
    DisableArachnids,
    NoFuel,
    UnlockAllTiers,
    UnlockMam,
    UnlockShop,
}

pub const CREATIVE_RULES: &[(CreativeRule, &str, &str)] = &[
    (
        CreativeRule::NoPower,
        "No power",
        "Buildings run without a power connection.",
    ),
    (
        CreativeRule::NoFuel,
        "No fuel",
        "Vehicles and supported transport operate without fuel.",
    ),
    (
        CreativeRule::NoUnlockCost,
        "No unlock cost",
        "Progression unlocks do not require materials.",
    ),
    (
        CreativeRule::InstantAltRecipes,
        "Instant alternate recipes",
        "Unlock eligible alternate recipes without scanning hard drives.",
    ),
    (
        CreativeRule::DisableArachnids,
        "Disable arachnid creatures",
        "Stingers do not spawn; they cannot be farmed for remains.",
    ),
    (
        CreativeRule::UnlockAllTiers,
        "Unlock all tiers",
        "Permanently grants all HUB milestones. Do not combine with a starting tier.",
    ),
    (
        CreativeRule::UnlockMam,
        "Unlock all MAM research",
        "Permanently grants the MAM research unlocks.",
    ),
    (
        CreativeRule::UnlockShop,
        "Unlock the AWESOME Shop",
        "Permanently grants its building and customization unlocks.",
    ),
];

impl CreativeRule {
    fn wire_key(self) -> &'static str {
        match self {
            Self::NoPower => "FG.GameRules.NoPower",
            Self::NoUnlockCost => "FG.GameRules.NoUnlockCost",
            Self::InstantAltRecipes => "FG.GameRules.UnlockInstantAltRecipes",
            Self::DisableArachnids => "FG.GameRules.DisableArachnidCreatures",
            Self::NoFuel => "FG.GameRules.NoFuelCost",
            Self::UnlockAllTiers => "FG.GameRules.GiveAllTiers",
            Self::UnlockMam => "FG.GameRules.UnlockAllResearchSchematics",
            Self::UnlockShop => "FG.GameRules.UnlockAllResourceSinkSchematics",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorldCreation {
    /// Multipliers are fixed point in hundredths. 100 means the game default.
    pub space_elevator_cost: u16,
    pub recipe_cost: u16,
    pub power_cost: u16,
    pub node_randomization: NodeRandomization,
    pub node_purity: NodePurity,
    pub world_seed: Option<i32>,
    pub creative_rules: BTreeSet<CreativeRule>,
    pub starting_tier: Option<u8>,
}

impl Default for WorldCreation {
    fn default() -> Self {
        Self {
            space_elevator_cost: 100,
            recipe_cost: 100,
            power_cost: 100,
            node_randomization: NodeRandomization::Default,
            node_purity: NodePurity::Default,
            world_seed: None,
            creative_rules: BTreeSet::new(),
            starting_tier: None,
        }
    }
}

impl WorldCreation {
    pub fn has_game_modes(&self) -> bool {
        self.space_elevator_cost != 100
            || self.recipe_cost != 100
            || self.power_cost != 100
            || self.node_randomization != NodeRandomization::Default
            || self.node_purity != NodePurity::Default
            || self.world_seed.is_some()
    }

    pub fn has_creative_rules(&self) -> bool {
        self.starting_tier.is_some() || !self.creative_rules.is_empty()
    }

    /// Require a known game build for version-gated settings. Never risk an
    /// older server creating the world while ignoring finalized user choices.
    pub fn validate(&self, changelist: Option<u32>) -> Result<()> {
        ensure!(
            SPACE_ELEVATOR_COSTS.contains(&self.space_elevator_cost)
                && RECIPE_COSTS.contains(&self.recipe_cost)
                && POWER_COSTS.contains(&self.power_cost),
            "Choose one of the game's published cost multipliers."
        );
        ensure!(
            !self.has_game_modes() || changelist.is_some_and(|cl| cl >= GAME_MODE_MIN_CL),
            "Customized Game Modes require a verified Satisfactory 1.2 or newer server."
        );
        ensure!(
            self.world_seed.is_none_or(|seed| seed >= 0),
            "Enter a World Seed between 0 and 2147483647."
        );
        ensure!(
            self.starting_tier
                .is_none_or(|tier| (1..=8).contains(&tier)),
            "Choose a starting tier from 1 to 8."
        );
        ensure!(
            self.starting_tier.is_none()
                || !self.creative_rules.contains(&CreativeRule::UnlockAllTiers),
            "Choose a starting tier or Unlock all tiers, not both."
        );
        ensure!(
            !self.creative_rules.contains(&CreativeRule::NoFuel)
                || changelist.is_some_and(|cl| cl >= NO_FUEL_MIN_CL),
            "No fuel requires a verified Satisfactory 1.1 or newer server."
        );
        Ok(())
    }

    pub fn new_game_request(
        &self,
        name: &str,
        region: &str,
        map: &str,
        changelist: Option<u32>,
    ) -> Result<Value> {
        self.validate(changelist)?;
        let mut modes = BTreeMap::new();
        if self.has_game_modes() {
            for (key, value) in [
                (
                    "FG.GameMode.SpacePartsCostMultiplier",
                    self.space_elevator_cost,
                ),
                ("FG.GameMode.PartsCostMultiplier", self.recipe_cost),
                ("FG.GameMode.EnergyCostMultiplier", self.power_cost),
            ] {
                if value != 100 {
                    modes.insert(key, format!("{}.{:02}", value / 100, value % 100));
                }
            }
            if self.node_randomization != NodeRandomization::Default {
                modes.insert(
                    "FG.GameMode.NodeRandomization",
                    (self.node_randomization as u8).to_string(),
                );
            }
            if self.node_purity != NodePurity::Default {
                modes.insert(
                    "FG.GameMode.NodePuritySettings",
                    (self.node_purity as u8).to_string(),
                );
            }
            if let Some(seed) = self.world_seed {
                modes.insert("FG.GameMode.NodeRandomizationSeed", seed.to_string());
            }
        }
        let mut creative = BTreeMap::new();
        if self.has_creative_rules() {
            creative.extend(
                self.creative_rules
                    .iter()
                    .map(|rule| (rule.wire_key(), "True".to_owned())),
            );
            if let Some(tier) = self.starting_tier {
                creative.insert("FG.GameRules.StartingTier", tier.to_string());
            }
        }
        Ok(json!({
            "NewGameData": {
                "SessionName": name,
                "StartingLocation": region,
                "MapName": map,
                // Dedicated servers already skip the introductory onboarding.
                "bSkipOnboarding": true,
                "GameModeSettings": modes,
                "AdvancedGameSettings": creative,
                "CustomOptionsOnlyForModding": {}
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_request_does_not_enable_creative_mode_or_change_generation() {
        let request = WorldCreation::default()
            .new_game_request("Factory", "Grass Fields", "", Some(415_558))
            .unwrap();
        assert_eq!(
            request,
            json!({
                "NewGameData": {
                    "SessionName": "Factory", "StartingLocation": "Grass Fields", "MapName": "",
                    "bSkipOnboarding": true, "GameModeSettings": {}, "AdvancedGameSettings": {},
                    "CustomOptionsOnlyForModding": {}
                }
            })
        );
    }

    #[test]
    fn game_modes_encode_real_preset_values_and_do_not_mark_creative() {
        let settings = WorldCreation {
            space_elevator_cost: 2500,
            recipe_cost: 175,
            power_cost: 25,
            node_randomization: NodeRandomization::FossilRich,
            node_purity: NodePurity::MostlyPure,
            world_seed: Some(42),
            ..WorldCreation::default()
        };
        let data = settings
            .new_game_request("Factory", "Rocky Desert", "", Some(GAME_MODE_MIN_CL))
            .unwrap();
        assert_eq!(
            data["NewGameData"]["GameModeSettings"],
            json!({
                "FG.GameMode.SpacePartsCostMultiplier": "25.00",
                "FG.GameMode.PartsCostMultiplier": "1.75",
                "FG.GameMode.EnergyCostMultiplier": "0.25",
                "FG.GameMode.NodeRandomization": "4",
                "FG.GameMode.NodePuritySettings": "5",
                "FG.GameMode.NodeRandomizationSeed": "42"
            })
        );
        assert_eq!(data["NewGameData"]["AdvancedGameSettings"], json!({}));
        assert!(settings.validate(Some(GAME_MODE_MIN_CL - 1)).is_err());
        assert!(settings.validate(None).is_err());
    }

    #[test]
    fn custom_modes_and_creative_are_separate_and_validation_prevents_conflicts() {
        let mut settings = WorldCreation {
            starting_tier: Some(7),
            creative_rules: BTreeSet::from([CreativeRule::NoPower, CreativeRule::DisableArachnids]),
            ..WorldCreation::default()
        };
        let data = settings
            .new_game_request("Factory", "Northern Forest", "", None)
            .unwrap();
        assert_eq!(
            data["NewGameData"]["AdvancedGameSettings"],
            json!({
                "FG.GameRules.StartingTier": "7",
                "FG.GameRules.NoPower": "True",
                "FG.GameRules.DisableArachnidCreatures": "True"
            })
        );
        assert_eq!(data["NewGameData"]["GameModeSettings"], json!({}));
        settings.creative_rules.insert(CreativeRule::UnlockAllTiers);
        assert!(settings.validate(None).is_err());
        assert!(
            WorldCreation {
                world_seed: Some(-1),
                ..WorldCreation::default()
            }
            .validate(None)
            .is_err()
        );
        assert!(
            WorldCreation {
                power_cost: 175,
                ..WorldCreation::default()
            }
            .validate(None)
            .is_err()
        );
        assert_eq!(NodePurity::MostlyImpure as u8, 6);
    }

    #[test]
    fn fuel_and_tier_follow_the_game_selectors() {
        let configured = WorldCreation {
            creative_rules: BTreeSet::from([CreativeRule::NoFuel]),
            starting_tier: Some(8),
            ..WorldCreation::default()
        };
        assert!(configured.validate(Some(NO_FUEL_MIN_CL - 1)).is_err());
        assert!(configured.validate(Some(NO_FUEL_MIN_CL)).is_ok());
        assert!(
            WorldCreation {
                starting_tier: Some(9),
                ..configured
            }
            .validate(None)
            .is_err()
        );
    }

    #[test]
    fn explicit_zero_and_max_seeds_are_sent_without_conversion_loss() {
        for seed in [0, i32::MAX] {
            let settings = WorldCreation {
                world_seed: Some(seed),
                ..WorldCreation::default()
            };
            let data = settings
                .new_game_request("Factory", "Grass Fields", "", Some(GAME_MODE_MIN_CL))
                .unwrap();
            assert_eq!(
                data["NewGameData"]["GameModeSettings"]["FG.GameMode.NodeRandomizationSeed"],
                seed.to_string()
            );
        }
    }
}
