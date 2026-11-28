# SatisHost for Windows • Setup

**One download for an end user:** `SatisHostSetup.exe`. Setup itself is a small
native Rust/Win32 application with a purpose-built graphite/amber interface,
Segoe UI, a DPI-scaled borderless window, shared industrial status artwork,
keyboard-accessible native controls, animated button feedback, and installation
work off the UI thread. The installer does not require a browser, Steam, Python,
a pre-installed VC++ runtime, a Windows service, or administrator access.

## Installation

1. Open the installer and select **Install SatisHost**. The default is a
   per-user application under Local AppData → Programs → SatisHost. **Change**
   selects a different empty app directory. Never select an existing game folder.
2. Desktop and Start menu shortcuts are selected by default and can be
   changed independently. You can also select SteamCMD or the dedicated server.
   Both download choices default to off. Server setup uses SteamCMD as needed,
   shows download and verification stages inside Setup, and never starts the game.
   You can install either later in SatisHost. The Steam desktop client is not installed.
3. Open SatisHost from the completion screen or Start. Server downloads, mods,
   worlds, and settings live outside the installer's own file list.

For an updated app build, run its new Setup. It verifies the existing receipt,
stages replacements on the same volume, and refuses to overwrite a nonempty
unmanaged folder. Close the hub before a repair/update. Uninstall from
**Settings → Apps → Installed apps → SatisHost**, or open the installed
**Uninstall SatisHost.exe**. The same custom UI asks for confirmation; only
receipt-verified binaries, our two shortcuts (if they target this app), and the
per-user Apps entry are removed. Saves, mods, SteamCMD and unknown user files
are never recursively deleted. Uninstall runs a small copy of its maintenance
tool in Windows Temp so the installed binary can be removed.

To additionally clean up SatisHost-managed components, select the optional
cleanup control before confirming removal. It reviews owned server payloads,
SteamCMD copies and the SatisHost cache/state. It cannot remove a server whose
installation predates the ownership record, a manually linked installation,
the Steam client, worlds, backups, or other untracked files. If a relevant
process is running, close it before retrying. Existing files are not removed
merely because their paths resemble an install directory.

## Produce the distributable

Build from Windows x64 with stable Rust MSVC, Windows SDK, and Python 3.
These are **build** requirements, not install requirements. Pass the final hub
built with a static Microsoft CRT for clean-PC compatibility:

~~~powershell
.\packaging\Build-Setup.ps1 -Hub 'D:\build\SatisHost.exe' -Output 'D:\release\SatisHostSetup.exe' -Test
~~~

The Rust crates are pinned in `setup/Cargo.lock`. The build script compiles
separate installer and installed-uninstaller executables with asInvoker UAC
manifests, their own product metadata and multiresolution icons. The hub uses a
third icon in the Windows executable, title bar and notification area. The
Python packer adds the separately built uninstaller PE and compresses the hub
with **XZ / LZMA2 preset 9 extreme and an x86 BCJ filter**. Setup verifies the
original bytes of each executable before atomically writing them and recording
their independent SHA-256 values. It never patches an executable's resources
during installation. These checks catch corruption:
**they are not Authenticode publisher identification**. This development
package isn't signed; Windows SmartScreen may show an unknown publisher.

To repack a new hub with both previously compiled stubs:

~~~powershell
python packaging/make_setup.py 'D:\build\SatisHost.exe' 'D:\build\satishost-setup.exe' 'D:\release\SatisHostSetup.exe' --uninstaller 'D:\build\Uninstall SatisHost.exe'
~~~

`-Test` exercises actual files and Windows .lnk files inside a new temporary
folder: install, both payload hashes, rejection of incorrect uninstaller length
or contents, shortcut target, reinstall, uninstall,
preservation of unrelated data, and refusal to take over a nonempty folder. It
does not register a real installation, contact Steam, or launch the game.
With Python/Pillow on the build machine, `python packaging/qa_setup.py
<setup.exe> <output-dir>` takes screen captures of Setup's own HWND, verifies
the opt-in state, and drives its real primary button in a separate throwaway
install. It also checks that the primary PE icon in all three files is distinct.
It does not send input to other applications.

Package V2 byte layout: setup PE, maintenance PE, compressed hub, then a
104-byte little-endian footer `<16sQQQ32s32s>`.
The footer stores `SatisHostSetupV2`, compressed and original hub byte counts,
maintenance byte count, hub SHA-256 and maintenance SHA-256. The compressed
and original hub are each bounded to 256 MiB; the maintenance PE to 16 MiB.
The V1 decoder still reads the previous 64-byte footer and extracts the
original setup prefix as the old uninstaller for previous-build tests.
No existing receipt format or ownership checks changed.

The exact icon files live in `setup/resources/{app,setup,uninstall}.ico`;
`setup/resources/generate_product_icons.py` rebuilds all 11 sizes from 16 to
256 px using the approved dashboard images. This script is for asset editing
only and is not required to compile or install the product.

An unsigned developer build and isolated Windows QA are not a clean-VM/reboot
certification. For distribution sign the final self-extracting package only
after implementing/tests for the PE certificate-table trailer used by your
signing pipeline (the current packer/decoder requires its footer at EOF).

Installed hub layout: `SatisHost.exe`, `Uninstall SatisHost.exe`,
`server` and `state` are in the chosen directory. SteamCMD, caches,
the onboarding preference and SatisHost logs live under `state`. The updater
stages beside `server`, still inside the installation directory.
The official Satisfactory Windows save path under FactoryGame is not relocated
or removed by the hub. Shortcuts and the Windows Installed Apps listing are
normal Windows integrations, not application payload.

The separate cleanup tool checks the receipt and executable digests for the
two previously distributed previews. If the app and its Windows registration
are already gone, it can run in leftovers-only mode.

Full cleanup is unchecked. Review each exact folder, then confirm permanent
deletion. The chosen app directory (including bundled server, tools and
data), legacy SatisHost data, recognized legacy default server, and the
legacy default's staging/rollback directory are included when found. Worlds
stored inside these folders are deleted. Shared FactoryGame saves, the
Steam client and unrelated manual installations are not erased.


### Update or repair an existing SatisHost installation

Open Setup again. It checks the registered installation (or the default
SatisHost application folder when there is no registration) and displays the
installed and packaged versions. **Update** applies a different compatible build
to an intact installation; an older release is not installed over a newer one.
**Repair** restores missing or changed app files from the matching build only.
If an existing binary has been changed, Repair copies it to a
`SatisHost repair backup ...` folder first. Do not use an older package to
repair a newer installation.

Close the hub and other setup windows before continuing. Both actions leave
server files, SteamCMD, worlds, settings, mods, and existing shortcuts alone.
They do not download or start a server. The completion screen lets you open the
hub yourself.

To preview the maintenance screen against a disposable install, run the
packaged Setup with `--qa-maintain-ui` for the same build,
`--qa-maintain-ui --qa-update-fixture` for a different build, or
`--qa-maintain-ui --qa-damaged-fixture` for a missing app file. Close the preview
after checking the UI; no registry entries or production shortcuts are touched
by the fixture. `Build-Setup.ps1 -Test` exercises the update and repair paths in
a separate temporary directory.
