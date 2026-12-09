# Scarlet on Nintendo Switch

Board integration and host tools for running
[Scarlet](https://github.com/petitstrawberry/Scarlet) on an **Erista / Tegra210
Nintendo Switch (ODIN SKU 0)** through Hekate and the Switchroot Noble L4T
boot stack.

The console project starts Scarlet Desktop in tablet mode, with
attached Joy-Con and touchscreen input, GM20B graphics, H.264 video decoding
and speaker playback. It boots an ext2 root filesystem from the SD card.
The upstream `full` bundle includes Debian trixie userspace for Linux ABI
applications, including the shared graphics runtime used by OpenTTD.
Switchvisor provides an optional USB console, guest-image upload and network
connection.

This is an experimental board port. It requires an existing Hekate/L4T
setup. Source dependencies are fetched at fixed public revisions. The SD
installers are specific to the inspected 128 GB, four-partition card layout; they do not prepare a
new card.

## Build

The Nix environment supports Apple Silicon macOS, AArch64 Linux and x86-64
Linux. It includes `switchvisorctl`, `switchvisor-tool`, the Switchvisor EL2
monitor and `minicom`, with Switchvisor pinned in `flake.lock`.
The flake builds the kernel, the images and the SD boot packages. The kernel
is scarlet-sdk's `lib.mkKernel` over this BSP and its driver modules; the
initramfs and root filesystem are `lib.mkImages` over
`projects/aarch64-switch-l4t/images.nix`, which layers Scarlet's bundles with
this project's (`projects/aarch64-switch-l4t/bundles/*.nix`) and files. The
`scarlet` flake input supplies both the kernel source and those bundles (its
`bundles` output), so the kernel and the userspace come from one Scarlet: the
kernel revision `projects/aarch64-switch-l4t/scarlet.toml` names is bound to
that input, and the drivers' Git dependencies on it are patched to it.

The SD boot packages add the Noble boot stack (BL31, U-Boot and the device
tree image), which is not redistributable. Import it into the Nix store once
from the Switchroot Ubuntu Noble 5.1.2 boot directory; the import checks each
file against `bootstack.json`:

```sh
python3 scripts/prepare-bootstack.py \
  --source "/Volumes/SWITCH SD/switchroot/ubuntu-noble"

nix build .#scarlet-kernel-switch      # kernel.elf
nix build .#scarlet-initramfs-switch   # .scarlet/images/initramfs.cpio
nix build .#scarlet-rootfs-switch      # .scarlet/images/rootfs-switch-full.ext2
nix build .#scarlet-l4t-switch         # the console package
nix build .#scarlet-switchvisor-switch # the Switchvisor package and USB bundle
```

The console package (`tools/package_l4t.py`) holds
`switchroot/scarlet-console/` and `bootloader/ini/L4T-scarlet-console.ini` as
they go on the SD. The Switchvisor package (`scripts/package-switchvisor.py`)
adds the Switchvisor SD and USB development entries, with the USB network
bridge, and `bundle.json` for `switchvisorctl deploy`.

The ODIN BCM4356 uses PCIe for Wi-Fi and UARTD for Bluetooth. The images
include the firmware for both radios, fetched from the Switchroot sources the
Noble image packages it from: the Wi-Fi firmware and Bluetooth patch in Intel
HEX from the Switchroot kernel (distributed under Cypress's permission in its
`firmware/WHENCE`), and the board NVRAM from `switch-l4t-configs`. Each file
must match the pin in `wifi-firmware.json` or `bluetooth-firmware.json`. The
GM20B firmware is fetched from NVIDIA's pinned linux-firmware revision. The
wireless QA scripts still read the firmware imported locally with
`scripts/import-wifi-firmware.py`. [Bluetooth firmware instructions](docs/input.md#bluetooth-firmware)

No Nix-built image has been booted on hardware yet.

Settings → Network and `wifictl` control Wi-Fi connections. On a physical
ODIN Switch, the Bluetooth controller loaded patch build 112 and
`btctl status` reported `ready=true` for `/dev/bluetooth0`. A genuine
right Joy-Con paired over Bluetooth, established an encrypted connection,
and appeared as `/dev/gamepad1` alongside the attached rails. The UI
responded to input from the wireless controller. [Bluetooth bring-up](docs/input.md#bluetooth-on-odin)

## Install and boot

Prepare the [SD root filesystem](docs/storage.md#root-filesystem) before
booting the console. On macOS, install the boot files to the mounted FAT32
partition, checking the dry-run output before writing:

```sh
nix run .#install-sd -- --console --mount "/Volumes/SWITCH SD"
nix run .#install-sd -- --console --mount "/Volumes/SWITCH SD" --write
diskutil eject "/Volumes/SWITCH SD"
```

In Hekate, select **More Configs → scarlet** (`SCR-NXC`).
See the [console guide](docs/console.md) for the full build and launch
instructions, or [Switchvisor USB setup](docs/switchvisor-usb-debug.md)
for USB boot, logs and networking.

## Documentation

- [Console setup and controls](docs/console.md)
- [SD storage and rootfs installation](docs/storage.md)
- [Hekate menu and combined installation](docs/boot-menu.md)
- [Switchvisor USB setup](docs/switchvisor-usb-debug.md)
- [Architecture and driver references](docs/README.md)
- [Development checks](docs/testing.md)
- [Third-party sources and licenses](ATTRIBUTION.md)

## Repository layout

```text
projects/aarch64-switch-l4t/   desktop console, initramfs and ext2 image
drivers/                              Switch and Tegra210 drivers
userspace/                            diagnostic test init and SGFX Maxwell backend
shared/                               Maxwell wire format and shader pack
scripts/                              build, firmware import and installation tools
tests/                                host, QEMU and manual device checks
docs/                                 usage guides and design references
```

Local logs and QA outputs live under ignored `.scarlet/`, `.cache/` and
`target/` directories.

## Linux-ABI Vulkan ICD

Native Scarlet applications and Linux Vulkan applications use separate runtime
libraries. Build the Linux ICD and matching Linux Maxwell/VirGL plugins from
explicit compatible source checkouts; the existing native Maxwell DSO is not a
Linux plugin:

```sh
python3 scripts/build-linux-vulkan.py --scarlet-source ../Scarlet --sgfx-source ../sgfx
# Add the validated directory as a copy layer in scarlet.local.toml
```

The command builds in Docker and validates the staged artifact checksums and
Linux ELF ABI. Include its reported rootfs directory with a standard copy layer
to `/systems/linux-aarch64` in `scarlet.local.toml`. It does not flash or boot
hardware. Select compatible checkouts containing the Linux dynamic ICD.

Linux driver manifests live at `/usr/lib/sgfx` within the Linux root. The GPU
service backend ID selects `scarlet-maxwell` for `nvidia-gm20b` or `scarlet-virgl`
for `virtio-gpu`; `SGFX_BACKEND` and `SGFX_DRIVER_PATH` provide explicit overrides.
A successful build/ABI probe does not prove Vulkan rendering on the Switch;
queue submission, image presentation and real application behavior still need
hardware validation. The Linux root also needs the runtime dependencies recorded
in the ELF build report.
