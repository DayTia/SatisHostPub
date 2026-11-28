# Creating a dedicated-server world

Use **Worlds → Create world → World settings**, or the same create step in **Quick Start**. If you leave the settings alone, SatisHost sends the normal game defaults. The dedicated server always skips the introductory tutorial; to play it, do so locally and import the save.

| Group | Options | Scope |
| --- | --- | --- |
| Starting area | The four vanilla starting locations, or a map package already installed with a server mod | This world |
| Game Modes (1.2+) | Space Elevator requirements, recipe parts and power multipliers; resource node mix, purity and world seed | Chosen at creation only. They do not disable achievements. The seed does not change the geography or stand in for matching the other options. |
| Creative Mode (formerly Advanced Game Settings) | Starting tier 1–8 or all tiers; no power, no fuel (1.1+), no unlock cost, instant alternate recipes, no stingers, unlock MAM research or AWESOME Shop | Applies to the save. Enables Creative Mode permanently and disables its achievements. Unlocking progression is one-way. |
| Player preferences | Flight, no build cost, invincibility, inventory behavior; giving an item to a specific player | Use the relevant in-game player or Creative controls; these are not blanket rules on a dedicated server. |
| Loaded world progression | Project Assembly phase | The game offers the eligible remaining phases of a loaded world. SatisHost does not guess a phase index while creating a session. |
| Hosting settings | Player access, join passwords, capacity, network limits, autosaves, shutdown and other server behavior | Use **Settings**. They are not baked into a new save. |

A connected server's reported game changelist takes precedence over the installed changelist. Custom Game Modes require a known changelist at least 480321. The app does not send invalid presets or retry a rejected world creation with different options. World import does not change the setup already in the save.

## Maintainer notes

The dedicated API uses `CreateNewGame` with two maps. The same single request carries both game modes and opted-in Creative rules; neither is applied to whichever world happens to be running afterwards. Empty Creative settings remain empty for a normal campaign. Do not infer numeric options from menu order: the mapped Resource Node Purity enum, for example, puts Mostly Pure and Mostly Impure after Random in engine order. Keep server-wide settings in their existing API path.

Evidence: [Coffee Stain's 1.2 release notes](https://store.steampowered.com/oldnews/?appgroupname=Satisfactory&appids=526870&enddate=1790838000&feed=steam_community_announcements), [Coffee Stain's 1.1 notes (developer text mirror)](https://satisfactory.wiki.gg/wiki/Patch_1.1.0.0), [distributed dedicated-server API](https://satisfactory.wiki.gg/wiki/Dedicated_servers/HTTPS_API), [SDK option identifiers](https://github.com/satisfactorymodding/SatisfactoryModLoader/blob/master/Source/FactoryGame/Public/FactoryGame.h), [SDK node presets and seed](https://github.com/satisfactorymodding/SatisfactoryModLoader/blob/master/Source/FactoryGame/Public/FGGameState.h), and [SDK game selectors](https://github.com/satisfactorymodding/SatisfactoryModLoader/tree/master/Content/FactoryGame/Settings/GameModes).

Validation: run the `api::world_creation` unit tests and the Worlds UI fixture. For live acceptance, use a disposable server and isolated game profile; create a test world with nondefault multipliers and node options, check the options in Server Manager and save/reload, then create a separate Creative world and verify its saved Creative flag and rules. Never use an existing user's save for these destructive-to-the-world-settings checks. The fixture covers request structure and UI dispatch, not upstream persistence.
