#!/usr/bin/env python3
"""Install only Scarlet FAT32 boot files on the SD described by the handoff.

Run it as `nix run .#install-sd -- --mount <volume>`, which supplies the Nix-built
console and Switchvisor packages. Defaults to a console dry run. Validates the current disk layout via diskutil; never
opens a raw device or formats a filesystem. --l4t installs the three current
entries and removes the named obsolete L4T menu files, retaining their data.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import subprocess
import tempfile

EXPECTED_BYTES = 123773911040
EXPECTED_PARTITIONS = {1: 105054208 * 512, 2: 32 * 1024**3,
                       3: 61143040 * 512, 4: 4 * 1024**3}
PROTECTED = ["bootloader/hekate_ipl.ini", "bootloader/ini/L4T-noble.ini",
             "bootloader/sys/l4t", "switchroot/ubuntu-noble",
             "emuMMC/emummc.ini", "emuMMC/RAW2/raw_based", "atmosphere"]
OBSOLETE_L4T_ENTRIES = ["bootloader/ini/L4T-noble.ini",
                        "bootloader/ini/L4T-scarlet.ini",
                        "bootloader/ini/L4T-switchvisor.ini"]

def diskutil(*args):
    return plistlib.loads(subprocess.check_output(["/usr/sbin/diskutil", *args]))

def validate_mount(mount):
    if os.uname().sysname != "Darwin":
        raise ValueError("this disk-layout validation uses macOS diskutil")
    info = diskutil("info", "-plist", str(mount))
    if info.get("MountPoint") != str(mount) or info.get("FilesystemType") != "msdos":
        raise ValueError("target must be the mounted FAT32 SD volume itself")
    device = info["DeviceIdentifier"]
    whole = info["ParentWholeDisk"]
    if device != whole + "s1":
        raise ValueError("target must be MBR partition #1")
    disks = diskutil("list", "-plist", whole)["AllDisksAndPartitions"]
    disk = next(item for item in disks if item["DeviceIdentifier"] == whole)
    if disk.get("Content") != "FDisk_partition_scheme" or disk["Size"] != EXPECTED_BYTES:
        raise ValueError("SD capacity/MBR scheme does not match the handoff")
    partitions = {item["DeviceIdentifier"]: item for item in disk["Partitions"]}
    for number, size in EXPECTED_PARTITIONS.items():
        part = partitions.get(f"{whole}s{number}")
        if part is None or part["Size"] != size:
            raise ValueError(f"MBR partition #{number} size does not match the handoff")
    # diskutil reports physical SD partitions as Windows_FAT_32 and some disk
    # images as DOS_FAT_32. Check the actual filesystem, not that partition tag.
    if info.get("FilesystemName") != "MS-DOS FAT32":
        raise ValueError(f"target filesystem is not FAT32: {info.get('FilesystemName', '<unknown>')}")
    return device

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def protected_hashes(mount, paths=None):
    result = {}
    for relative in PROTECTED if paths is None else paths:
        path = mount / relative
        if not path.exists(): raise ValueError(f"missing recovery/configuration path: {path}")
        files = sorted(path.rglob("*")) if path.is_dir() else [path]
        for file in files:
            if file.is_file(): result[str(file.relative_to(mount))] = digest(file)
    return result

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mount", type=Path, required=True, help='e.g. "/Volumes/SWITCH SD"; rediscover the current SD')
    parser.add_argument("--write", action="store_true", help="copy the verified files (default: dry run)")
    parser.add_argument("--console-package", type=Path, required=True,
                        help="the L4T console package (the scarlet-l4t-switch output)")
    parser.add_argument("--switchvisor-package", type=Path,
                        help="the Switchvisor package (the scarlet-switchvisor-switch output)")
    parser.add_argument("--receipt", type=Path, default=Path(".scarlet/sd-installation.json"),
                        help="where a written installation records its hashes")
    profile = parser.add_mutually_exclusive_group()
    profile.add_argument("--console", action="store_true", help="install the SWS console entry (default)")
    profile.add_argument("--switchvisor", action="store_true", help="install the Switchvisor SD and USB development entries")
    profile.add_argument("--l4t", action="store_true",
                         help="install switchvisor + switchvisor-dev + scarlet and remove obsolete L4T menu entries")
    args = parser.parse_args()
    CONSOLE_PACKAGE = args.console_package
    SWITCHVISOR_PACKAGE = args.switchvisor_package
    if (args.switchvisor or args.l4t) and SWITCHVISOR_PACKAGE is None:
        parser.error("--switchvisor and --l4t need --switchvisor-package")
    mount = args.mount.resolve(strict=True)
    device = validate_mount(mount)
    if args.l4t:
        package = CONSOLE_PACKAGE
        boot_directory = "scarlet-console"
        entry_file = "L4T-scarlet-console.ini"
        protected = [p for p in PROTECTED if p not in OBSOLETE_L4T_ENTRIES]
    elif args.switchvisor:
        package = SWITCHVISOR_PACKAGE
        boot_directory = "scarlet-switchvisor"
        entry_file = "L4T-scarlet-switchvisor.ini"
        protected = PROTECTED + [p for p in (
            "bootloader/ini/L4T-scarlet.ini", "switchroot/scarlet",
            "bootloader/ini/L4T-scarlet-console.ini", "switchroot/scarlet-console",
            "switchroot/scarlet-console-logs",
        ) if (mount / p).exists()]
    else:
        package = CONSOLE_PACKAGE
        boot_directory = "scarlet-console"
        entry_file = "L4T-scarlet-console.ini"
        protected = PROTECTED + [p for p in (
            "bootloader/ini/L4T-scarlet.ini", "switchroot/scarlet",
            "bootloader/ini/L4T-scarlet-switchvisor.ini", "switchroot/scarlet-switchvisor",
            "bootloader/ini/L4T-scarlet-switchvisor-dev.ini", "switchroot/scarlet-switchvisor-dev",
        ) if (mount / p).exists()]
    manifest = json.loads((package / "manifest.json").read_text())
    packages = [(package, manifest, boot_directory, entry_file)]
    if args.l4t:
        second = json.loads((SWITCHVISOR_PACKAGE / "manifest.json").read_text())
        packages.append((SWITCHVISOR_PACKAGE, second, "scarlet-switchvisor", "L4T-scarlet-switchvisor.ini"))
    files = []
    installed_hashes = {}
    for package, manifest, boot_directory, entry_file in packages:
        boot_directories = [boot_directory]
        entry_files = [entry_file]
        if boot_directory == "scarlet-switchvisor":
            boot_directories.append("scarlet-switchvisor-dev")
            entry_files.append("L4T-scarlet-switchvisor-dev.ini")
        for relative, expected in manifest["sha256"].items():
            if (relative not in [f"bootloader/ini/{entry}" for entry in entry_files]
                    and not any(relative.startswith(f"switchroot/{directory}/") for directory in boot_directories)):
                raise ValueError(f"unexpected package destination: {relative}")
            path = Path(relative)
            if path.is_absolute() or ".." in path.parts: raise ValueError("invalid destination path")
            source, target = package / path, mount / path
            if not target.resolve().is_relative_to(mount): raise ValueError("destination escapes the volume")
            if digest(source) != expected: raise ValueError(f"package SHA256 mismatch: {source}")
            files.append((source, target, expected))
            installed_hashes[relative] = expected
    # Normal Switchvisor boot reads the installed console images. A combined
    # install supplies them; a Switchvisor-only update must find matching files
    # already on SD. Check before writing either entry or removing menu files.
    for _, manifest, _, _ in packages:
        for relative, expected in manifest.get("sd_boot_dependencies", {}).items():
            if relative not in ("switchroot/scarlet-console/uImage", "switchroot/scarlet-console/initramfs"):
                raise ValueError(f"unexpected SD boot dependency: {relative}")
            target = mount / relative
            if not target.resolve().is_relative_to(mount):
                raise ValueError("SD boot dependency escapes the volume")
            if relative in installed_hashes:
                valid = installed_hashes[relative] == expected
            else:
                valid = target.is_file() and digest(target) == expected
            if not valid:
                raise ValueError(f"missing or mismatched SD boot dependency: {relative}; install the matching console package with --l4t")
    obsolete = [mount / name for name in OBSOLETE_L4T_ENTRIES] if args.l4t else []
    for target in obsolete:
        if target.exists() and (not target.is_file() or target.is_symlink()):
            raise ValueError(f"obsolete menu path is not a regular file: {target}")
    protected = [p for p in protected
                 if p not in OBSOLETE_L4T_ENTRIES or (mount / p).exists()]
    before = protected_hashes(mount, protected)
    print(f"Validated {device}; {len(files)} Scarlet files, {len(before)} protected files")
    for source, target, _ in files: print(f"{source.name} -> {target.relative_to(mount)}")
    for target in obsolete:
        if target.exists(): print(f"Remove menu entry: {target.relative_to(mount)}")
    if not args.write:
        print("Dry run complete. Add --write to install these FAT32 files.")
        return
    for source, target, expected in files:
        target.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=target.parent, prefix=".scarlet-", delete=False) as staged:
            temp = Path(staged.name)
            try:
                staged.write(source.read_bytes())
                staged.flush()
                os.fsync(staged.fileno())
            except BaseException:
                temp.unlink(missing_ok=True)
                raise
        try:
            if digest(temp) != expected: raise ValueError(f"SD staged-file SHA256 mismatch: {target}")
            temp.replace(target)
        finally:
            temp.unlink(missing_ok=True)
        if digest(target) != expected: raise ValueError(f"SD readback SHA256 mismatch: {target}")
    for target in obsolete:
        target.unlink(missing_ok=True)
    after = protected_hashes(mount, protected)
    if after != before: raise ValueError("protected file content changed during installation")
    receipt = {"device": device, "mount": str(mount), "sha256": installed_hashes,
               "removed_menu_entries": [str(p.relative_to(mount)) for p in obsolete],
               "protected_files_verified": len(before), "raw_device_accessed": False,
               "hardware_boot_validated": False}
    args.receipt.parent.mkdir(parents=True, exist_ok=True)
    args.receipt.write_text(json.dumps(receipt, indent=2) + "\n")
    print("SD file readback and recovery/configuration hashes match. Eject the SD before unplugging.")

if __name__ == "__main__":
    try: main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error
