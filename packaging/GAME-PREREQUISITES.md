# Game prerequisite on a new Windows PC

The standalone Setup and static-CRT hub do not need a separate VC++ setup.
The genuine FactoryServer shipping executable has a different dependency:
it imports `VCRUNTIME140.dll` and `VCRUNTIME140_1.dll`. The tested Satisfactory
depot (build 26728027) bundles the Microsoft Visual C++ x64 redistributable,
version **14.42.34438.0**, at `Engine/Extras/Redist/en-us/vc_redist.x64.exe`.
Its Authenticode signature was valid (Microsoft Corporation), and its exact
SHA-256 is embedded in the SatisHost prerequisite verifier.

Detection reads the x64 installed-version registry and version metadata of the
three pertinent Windows system DLLs. It does not load code. Windows lab observed
14.51.36247.0, newer than the packaged floor: the explicit Prepare operation
returned without changing registry entries, downloading anything, or elevating.

When integrated into the hub, the component is optional only in the sense that
it is unnecessary when already present. On a clean PC the game needs it.
Only an explicit user action and normal Windows UAC approval can install it.
SatisHost never forces a reboot. It stages and verifies the known depot bundle;
an unrecognized package fails closed. For a later depot or user-managed fallback,
use [Microsoft's official x64 runtime download list](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/).
No UAC path is executed in automated local QA.
