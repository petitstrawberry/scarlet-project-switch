"""The Nix-built outputs of this repository that the scripts and tests read."""
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def build(attribute):
    """Build a package of this repository's flake and return its store path."""
    result = subprocess.run(
        ["nix", "build", "--no-link", "--print-out-paths", f"{ROOT}#{attribute}"],
        check=True, stdout=subprocess.PIPE, text=True,
    )
    return Path(result.stdout.split()[-1])


def console_boot():
    """The L4T console package's switchroot/scarlet-console directory."""
    return build("scarlet-l4t-switch") / "switchroot/scarlet-console"


def rootfs():
    """The production root filesystem image."""
    return build("scarlet-rootfs-switch") / ".scarlet/images/rootfs-switch-full.ext2"


def switchvisor():
    """The Switchvisor package: its SD entries and the USB bundle.json."""
    return build("scarlet-switchvisor-switch")


def usb_uart_overlay():
    """The Switchvisor package's USB UART device-tree overlay."""
    return switchvisor() / "switchroot/scarlet-switchvisor/usb-uart.dtbo"
