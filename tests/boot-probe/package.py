#!/usr/bin/env python3
"""Package the boot fixture for QEMU without firmware or an SD menu entry.

nix build .#switch-boot-probe runs it on the fixture's kernel and initramfs.
"""
import argparse
import gzip
import importlib.util
from pathlib import Path
import subprocess

PROJECT = Path(__file__).resolve().parent
ROOT = PROJECT.parents[1]
spec = importlib.util.spec_from_file_location(
    "package_l4t",
    ROOT / "projects/aarch64-switch-l4t/tools/package_l4t.py",
)
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, required=True, help="the fixture's kernel ELF")
    parser.add_argument("--initramfs", type=Path, required=True, help="the fixture's newc initramfs")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    elf = args.kernel
    initrd = args.initramfs.read_bytes()
    if not initrd.startswith(b"070701"):
        raise ValueError("boot fixture must contain an uncompressed newc initramfs")
    output = args.output
    output.mkdir(parents=True, exist_ok=True)
    subprocess.run([
        "llvm-objcopy", "--remove-section=.ksym", "-O", "binary",
        str(elf), str(output / "Image"),
    ], check=True)
    image = (output / "Image").read_bytes()
    package.validate_image(image, elf.read_bytes())
    (output / "uImage").write_bytes(package.legacy_image(
        gzip.compress(image, mtime=0), 2, "Scarlet boot test",
        package.LOAD, package.LOAD, 1,
    ))
    (output / "initramfs").write_bytes(package.legacy_image(
        initrd, 3, "Scarlet test initramfs",
    ))
    print(f"QEMU boot fixture packaged: {output}")


if __name__ == "__main__":
    main()
