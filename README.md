# SatisHost

**Set up and manage a Satisfactory Dedicated Server on Windows.** Start it with the power lever, manage worlds and mods, and monitor players, tick rate, CPU, RAM and live logs without opening separate consoles.

[![Download SatisHost for Windows](https://img.shields.io/badge/Download-Windows%20x64-F28C42?style=for-the-badge&logo=github)](https://github.com/DayTia/SatisHostPub/releases/latest) · [Installation](#installation) · [Troubleshooting](docs/TROUBLESHOOTING.md)

![SatisHost 0.1.9 dashboard showing an online world, connected players, CPU and RAM charts, and server logs](media/dashboard-v0.1.9.png)

*SatisHost 0.1.9 dashboard in the World Online state, shown with sample data. SatisHost is an unofficial companion to Satisfactory, not the game itself.*

## What it does

- **Quick Start:** install or find the dedicated server, choose LAN or Internet, set the admin password and create or import a world.
- **Server controls:** start, stop and restart the server. See player count, tick rate, CPU and RAM graphs, service status and live output in one place.
- **Worlds and mods:** browse all saves in each session, choose or import a starting area or save, and review which compatible server mods are enabled. Section tabs stay visible while content scrolls.
- **Updates and diagnostics:** check for and install SatisHost releases from the app, separately from dedicated server and SteamCMD updates. Track download progress in each update card, keep local server rollback snapshots, and export logs.
- **Save World:** manually save the running world from the server dashboard. The button gives separate press and release feedback.

Worlds includes Satisfactory starting-area portraits ([artwork credits](assets/worlds/CREDITS.md)). Screenshots show sample data and may differ from the current release.

## Installation

1. Open [Releases](https://github.com/DayTia/SatisHostPub/releases/latest) and download the Windows x64 Setup executable from **Assets**. GitHub's source ZIP is not the installer.
2. Run Setup and pick a folder on the drive where you want the server files. For a fresh install, allow **at least 33 GiB free** and an Internet connection. SteamCMD and the dedicated server are downloaded separately. One verified installation used about **14.7 GiB** before saves, mods and backups.
3. Optionally prepare SteamCMD and install the dedicated server during Setup. If you skip those options, open **Quick Start** in SatisHost and install the server there.
4. In **Quick Start**, select **LAN** or **Internet**. The choice saves automatically. When it is saved, click the power lever or pull it down. Set the admin password in **Secure**, then create or import a save in **World**. The admin password is separate from the player join password.

| Windows setup | Quick Start |
| --- | --- |
| ![SatisHost installer choices](media/installer.png) | ![First-run installer step in SatisHost Quick Start](media/quick-start.png) |

[See the installation progress screen](media/installer-progress.png). If you are upgrading from an older release, stop the server, exit the hub (not just to the tray), run Setup and choose **Update**. Starting with 0.1.9, use **Updates > SatisHost update > Check for updates** for future stable releases. You can download in advance, but installation requires the server to be stopped. After you confirm, SatisHost exits, Setup displays progress, and the updated app reopens. The server, worlds, mods and SteamCMD stay in place. Setup also offers **Repair** and **Remove** for managed installations. Standard removal preserves the server, settings and worlds. Keep a backup of worlds before changing installations or opting into a full removal.

## Before you start

- **Windows SmartScreen:** this build is unsigned. Verify the download against the SHA-256 file on the release page before running it.
- **Internet hosting:** Internet mode does not open router ports by itself. For compatible routers, use **Settings > Player access > Router forwarding** to check the router and explicitly request temporary UPnP rules. Test from another network before sharing your address. The usual game/API port is **7777 TCP and UDP**; check the reliable messaging port shown in the app separately.
- **Mods:** use matching game, mod loader and mod versions on server and clients. Back up a modded world before changing its mod list.

[More troubleshooting and removal instructions](docs/TROUBLESHOOTING.md) · [Report a bug](https://github.com/DayTia/SatisHostPub/issues/new/choose) · [Third-party notices](docs/THIRD_PARTY.md)

Satisfactory belongs to Coffee Stain Studios. SatisHost is not affiliated with Coffee Stain Studios or Valve.

## Build from source

The application and installer are written in Rust. This repository contains the source for the public Windows build, not the dedicated server itself.

On Windows x64, install Rust with its MSVC target, Visual Studio Build Tools with **Desktop development with C++**, and a Windows SDK. From the repository root:

~~~powershell
rustup target add x86_64-pc-windows-msvc
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --locked --target x86_64-pc-windows-msvc
cargo test --release --locked --target x86_64-pc-windows-msvc --bin satishost
~~~

To package the app, also install Python 3:

~~~powershell
.\packaging\Build-Setup.ps1 -Hub '.\target\x86_64-pc-windows-msvc\release\satishost.exe' -Output '.\SatisHostSetup.exe' -Test
~~~

For the exact public release source, use the source archive attached by GitHub to [the corresponding release](https://github.com/DayTia/SatisHostPub/releases/latest).

Source is published for inspection and compilation. Third-party components retain their [respective licenses](docs/THIRD_PARTY.md). No separate SatisHost source license has been declared here.
