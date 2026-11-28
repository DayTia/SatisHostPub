# Dedicated server network tuning

For an installed Windows dedicated server, open **Settings → Performance → Tick rate and network limits**. Choose **Read configured limits** first. An empty input leaves that limit alone.

| Setting | Meaning |
| --- | --- |
| **Tick cap** | Maximum requested dedicated-server tick rate, in ticks per second. SatisHost allows 1–120; this is the hub's input range, not a guarantee that the server can sustain those rates. Compare it with the measured TPS in the Server dashboard. |
| **Internet ceiling per player** | The configured upper limit for a player's Internet connection, in decimal kB/s (1 kB = 1,000 bytes). It is not a minimum or a measured transfer speed. |
| **General / LAN ceiling per player** | The engine's general per-connection ceiling, shown separately so different current caps are not accidentally flattened. The WAN-specific ceiling is independently configurable. |

Use **Review network limits** while the server is stopped. SatisHost makes a byte-exact backup of an existing file beside **<server>/FactoryGame/Saved/Config/WindowsServer/Engine.ini**, and logs its path. Changes take effect on next start. The hub only changes the selected driver scalars, checks for edits or a running server again before writing, and leaves unrelated sections, comments and encoding in place. To undo, stop the server and restore the logged Engine.ini backup. If no Engine.ini previously existed, no backup is created and the file is first written only after approval.

**Network Quality** in Live options still offers the four choices supplied by the game: Low, Medium, High and Ultra. There is no verified fifth live Custom value. The game can rewrite network values when its quality preset changes; if you use custom limits, read them again after a preset change. SatisHost does not claim that adjusting a cap fixes ping, ISP upload limits or latency spikes. The GameNetworkManager listen-server bandwidth settings, player client configuration, firewall, and router are out of scope.

## Implementation and evidence

SatisHost writes **NetServerMaxTickRate** and **LanServerMaxTickRate** for the dedicated, IP and Epic drivers, and **NetClientTicksPerSecond** in the Engine section. SteamSockets and EOS are only updated if their sections already exist. Per-player limits still use **MaxInternetClientRate** and **MaxClientRate**. The hub leaves **Engine.Player** configured-client speeds and **Game.ini** alone.

Read-only examination of a Windows Satisfactory 1.2.5.1 install (dedicated server game changelist 520140) found a requested 90 ticks/s and 300 kB/s on both per-connection ceilings. These were saved settings, not performance measurements. The repository verifies preservation and recovery backup by changing a disposable copy, not the real server settings.

Sources: [Satisfactory dedicated-server configuration](https://satisfactory.wiki.gg/wiki/Dedicated_servers/Configuration_files), [Satisfactory in-game settings](https://satisfactory.wiki.gg/wiki/Settings), [Unreal NetDriver settings](https://dev.epicgames.com/documentation/unreal-engine/API/Runtime/Engine/Engine/UNetDriver?application_version=5.5), [Unreal network-testing configuration](https://dev.epicgames.com/documentation/unreal-engine/testing-and-debugging-networked-games-in-unreal-engine), Steam-distributed **CommunityResources/Headers.zip** (FGDSIpNetDriver.h, FGGameUserSettings.h, and FGGameEngine.h).


## Observed game behavior

In a disposable local FactoryServer CL 520140 installation, writing a 20 TPS
network tick cap to the two supported driver sections and starting with the
normal configuration path produced `max tick rate 20` in engine output.
Authenticated `QueryServerState` measured approximately 20.11 ticks/sec in the
entry world before auto-pause. This confirms the cap reached the real engine in
that run. No real player joined, so actual data throughput and enforcement of
the per-player bandwidth ceilings were not measured.

On the disposable Windows depot, the 0.1.2 three-section tick configuration was separately verified against the native game at 60 ticks/s: the dedicated entry-world log reported "max tick rate 60". This is a requested cap, not a claim about sustained TPS under load or an Internet play test. The original test config was restored and all 45 pre-existing save hashes matched.


### Offline settings by category

- **Performance:** tick cap, WAN/LAN bandwidth ceilings, initial and active connection timeout, maximum players. Apply while stopped. The selected player limit is a SatisHost launch argument (the game's documented MaxPlayers override), so no game process or first claim is needed to save it. Four is the normal default and the game is tuned for it.
- **Save files:** the Windows server's Engine.ini stores rotating autosave count independently of the live autosave interval. SatisHost sets 1-20, does not delete existing files directly, and keeps configuration backups. The game reads this at startup.
- **Game rules:** game-supplied options and their pending state. Values that only exist behind the authenticated API never cause SatisHost to start the server. Passwords and game save settings are not edited as binary files.
- **Maintenance:** SatisHost's own restart and Steam update preferences, separate from the game's restart slot.
