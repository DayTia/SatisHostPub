# Troubleshooting

## The download is blocked or shows an unknown publisher

SatisHost Setup is not Authenticode-signed and may trigger Windows SmartScreen. Download Setup from the official [SatisHost release page](https://github.com/DayTia/SatisHostPub/releases/latest) and compare its hash with the release's **SHA256SUMS.txt**:

~~~powershell
Get-FileHash .\SatisHost-Setup-v0.1.9-win-x64.exe -Algorithm SHA256
~~~

If the hash differs, discard the download. Do not disable Windows protections or bypass an organisation's policy.

## SteamCMD or server installation stalls

Check **Logs** for the last SteamCMD message. Leave at least **33 GiB free** on the target drive for a fresh install, and allow SteamCMD to reach Steam. Setup keeps the app, managed SteamCMD and the game depot together in its installation folder. The graphical game and original game saves are not bundled.

## Start does nothing, stops early, or reports Verifying

Wait for the server install to finish before using the power lever. In **Updates**, check that SatisHost sees a complete dedicated server. Read the last lines in **Logs**. If SatisHost reports a missing Microsoft Visual C++ runtime, use the in-app preparation action. If another process already owns the game port, stop that process intentionally or choose a different port in SatisHost.

## Quick Start asks for an existing administrator password after reinstall

Satisfactory keeps settings for each game port separately from the SatisHost installation. Reinstalling the app does not reset those settings. If Quick Start says the server already has an administrator, use that server's administrator password, not the player or Steam password.

For an independent server profile, stop the server and choose a free game/API port under **Settings > Connection** before starting again. Use a different reliable TCP port if another server uses the default. Your worlds remain on disk. Connect to the new port in Satisfactory's Server Manager.

## Players cannot join from another network

Separate local startup from remote connectivity: first check that the server is online and that a client on your LAN can join. Verify the ports shown in SatisHost, firewall/router settings and whether your Internet provider uses carrier-grade NAT. Internet mode does not open ports automatically. For a compatible router, open **Settings > Player access > Router forwarding**, use **Check router**, and confirm **Open temporary ports** if offered. A router mapping or displayed IP address is not proof that an outside client can join.

## Update, repair or uninstall

For updates after 0.1.9, use **Updates > SatisHost update > Check for updates** in an installer-managed copy. Downloads can finish while the dedicated server is running, but you must stop it before installing. To upgrade from 0.1.8.x or repair a managed copy, stop the server, fully exit SatisHost from the tray, then rerun Setup in the same folder. If Setup refuses a nonempty unmanaged folder, choose a new folder rather than deleting the contents; that folder may contain the game, saves or a portable copy. Back up important worlds first.

For removal, open **Installed apps** in Windows or run **Uninstall SatisHost** in the application folder. Review the options carefully. Full cleanup is an explicit choice and can remove the managed server and SteamCMD files in that installation, unlike ordinary removal. It does not erase games or shared-profile saves elsewhere.

## Sending a bug report

Include the SatisHost version, Windows version, whether the server was already installed, the last relevant lines from **Logs**, and steps to reproduce. Remove passwords, tokens, addresses and personal file paths before attaching anything.
