"""Pack length-bounded, SHA-256 checked Windows program files into native setup."""
import argparse
import hashlib
import json
import lzma
import os
import pathlib
import struct
import tempfile
import time

MAGIC = b"SatisHostSetupV1"
MAGIC_V2 = b"SatisHostSetupV2"
MAX_HUB = 256 << 20
MAX_UNINSTALLER = 16 << 20


def read_pe(path, limit):
    size = path.stat().st_size
    if not 1024 <= size <= limit:
        raise ValueError(f"{path.name}: invalid Windows executable size")
    data = path.read_bytes()
    pe = int.from_bytes(data[0x3C:0x40], "little")
    if data[:2] != b"MZ" or pe < 0x40 or data[pe:pe + 4] != b"PE\0\0":
        raise ValueError(f"{path.name}: expected a Windows PE executable")
    return data


def stub_is_packed(data):
    return data[-64:-48] == MAGIC or data[-104:-88] == MAGIC_V2


def pack(app, stub, output, uninstaller=None):
    inputs = [app, stub]
    if uninstaller is not None:
        inputs.append(uninstaller)
    if output.resolve() in {p.resolve() for p in inputs} or len(set(p.resolve() for p in inputs)) != len(inputs):
        raise ValueError("Use distinct input and output files")
    data = read_pe(app, MAX_HUB)
    boot = read_pe(stub, MAX_UNINSTALLER)
    maintenance = read_pe(uninstaller, MAX_UNINSTALLER) if uninstaller else None
    if stub_is_packed(boot) or (maintenance is not None and (maintenance == boot or stub_is_packed(maintenance))):
        raise ValueError("Expected separate unpacked installer and uninstaller builds")
    if maintenance is not None:
        # VERSIONINFO comes from the native resource build. Catch mixups where
        # an ordinary setup or the restricted legacy remover is passed by hand.
        for image, role in [(boot, "SatisHostSetup.exe"), (maintenance, "Uninstall SatisHost.exe")]:
            if (role + "\0").encode("utf-16le") not in image:
                raise ValueError(f"Unexpected PE build: expected {role}")

    start = time.monotonic()
    packed = lzma.compress(data, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64,
            filters=[{"id": lzma.FILTER_X86}, {"id": lzma.FILTER_LZMA2, "preset": 9 | lzma.PRESET_EXTREME}])
    if lzma.decompress(packed) != data:
        raise ValueError("Round-trip failed")
    sha = hashlib.sha256(data).digest()
    maintenance_sha = hashlib.sha256(maintenance).digest() if maintenance is not None else None
    footer = (
        struct.pack("<16sQQQ32s32s", MAGIC_V2, len(packed), len(data), len(maintenance), sha, maintenance_sha)
        if maintenance is not None
        else struct.pack("<16sQQ32s", MAGIC, len(packed), len(data), sha)
    )
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False, suffix=".tmp") as f:
        tmp = pathlib.Path(f.name)
        f.write(boot)
        if maintenance is not None:
            f.write(maintenance)
        f.write(packed)
        f.write(footer)
        f.flush()
    os.replace(tmp, output)
    print(json.dumps({
        "format": 2 if maintenance is not None else 1,
        "codec": "XZ/LZMA2 preset 9 extreme, x86 BCJ",
        "raw": len(data),
        "packed": len(packed),
        "stub": len(boot),
        "uninstaller_bytes": len(maintenance) if maintenance is not None else len(boot),
        "uninstaller_sha256": maintenance_sha.hex() if maintenance_sha else hashlib.sha256(boot).hexdigest(),
        "setup": output.stat().st_size,
        "savings_pct": round(100 * (1 - len(packed) / len(data)), 1),
        "payload_sha256": sha.hex(),
        "setup_sha256": hashlib.sha256(output.read_bytes()).hexdigest(),
        "seconds": round(time.monotonic() - start, 2),
    }))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for argument in ["app", "stub", "output"]:
        parser.add_argument(argument, type=pathlib.Path)
    parser.add_argument("--uninstaller", type=pathlib.Path, help="Separate installed uninstaller PE for a V2 release package")
    opts = parser.parse_args()
    pack(opts.app, opts.stub, opts.output, opts.uninstaller)
