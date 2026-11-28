# Server settings reference

SatisHost separates Windows startup settings, live game options, and hub policies. Startup settings do not require a first server run; install the dedicated server, edit while stopped, and start normally.

See [settings coverage](SETTINGS_COVERAGE.md) for versioned options, current gaps, and the checks required before adding controls. Creation-only choices are described in [World creation](WORLD_CREATION.md).

| Where | What you can configure | When it takes effect |
| --- | --- | --- |
| **Performance** | Server tick rate; LAN and Internet bandwidth per player; handshake and active connection timeouts; player capacity | Next start. Config writes are backed up. Player capacity defaults to the game's configuration; four is the stock tuned value. |
| **Save files** | Number of rotating auto-saves per world (default three) | Next start. The option does not remove saves directly. The separate interval lives in Game rules. |
| **Game rules** | Auto-pause with no players; save on disconnect; auto-save interval; seasonal events; network quality; restart time; developer crash and game telemetry choices when supported | In the running game's API. After one secure setup, save an offline queue for that same server instead of starting it just to edit. The game may mark changes as restart-pending. |
| **Player access** | Local network or Internet, with an advanced same-PC option; address and ports; Reliable Messaging; optional temporary same-router forwarding | Network startup settings on next start. A router address never proves outside access; no firewall changes are made. |
| **Connection / Passwords** | Management TLS trust, admin application credentials, game server name, admin and player passwords | Authenticated, verified game instance only. Passwords are not offline-queued. |
| **Paths & launch** | Dedicated server and save locations, SteamCMD location, optional packet-router override | On the next relevant install, startup or backup workflow. Changing paths does not move existing world saves. |
| **Maintenance** | Crash recovery restart and optional eligible vanilla Steam updates | SatisHost controls these; both are independent of the game's live restart schedule. Updates use the Updates page; no arbitrary executable or console args fields. |
| **Worlds / Mods** | Startup world, create/import/manage saves, compatible server mod toggles | World actions with an authenticated server; mod changes stage safely and take effect on the next start. |

## Server-version differences

The current Windows depot reports up to 60 TPS with the tested config (changelist 520140). Logs confirmed 45 and 60; requested 61, 90, 100, 120 and 240 all reported 60. The app offers 30/45/60 and manual 1-60. Measured TPS on the dashboard reflects actual load, not the configured ceiling.

Weather and other game-supplied options without confirmed writable types are display-only. Higher player counts are not a performance promise. Creative Mode and 1.2 alternate game modes are world-specific, not server-wide. The hub does not hand-edit the binary settings save with passwords, cryptographic identity and server name. It does not expose arbitrary Unreal CVars or alter the operating system's firewall. The reliable-port fallback ranges are game-controlled when no fixed port is set; configure a fixed supported reliable port before depending on a mapped public port.

Sources: [Satisfactory dedicated server configuration](https://satisfactory.wiki.gg/wiki/Dedicated_servers/Configuration_files), [Coffee Stain's distributed HTTPS API reference](https://satisfactory.wiki.gg/wiki/Dedicated_servers/HTTPS_API), [dedicated server startup and networking](https://satisfactory.wiki.gg/wiki/Dedicated_servers).
