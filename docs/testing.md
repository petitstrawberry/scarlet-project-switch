# Development checks

Run commands from the repository root inside `nix develop`.
Tests that consume a packaged Image, initramfs or root filesystem build the
flake output they need (`scripts/nix_outputs.py`). Host tests that inspect
Scarlet and ScarletUI sources take explicitly selected checkouts via
`SCARLET_SOURCE` and `SCARLET_UI_SOURCE`; they do not fetch or patch sources.

## Diagnostic image

```sh
nix build .#switch-boot-probe
python3 tests/qemu-smoke.py --kernel
python3 tests/host-tools.py
python3 tests/project-sources.py
python3 tests/switchvisor-package.py
python3 tests/start-switchvisor.py
python3 tests/isa-audit.py
python3 tests/check-isa.py
```

The QEMU suite loads the packaged Image on Cortex-A57.
It covers EL1/EL2 entry, framebuffer and UART output, invalid FDT/framebuffer
rejection, generic PCI host selection, diagnostic `/init` arrival and
measured timer sleeps. The entry fixture initializes the secure GIC priority
mask before handing control to Scarlet.

The host-tools tests use temporary directories to check package copying,
readback and preservation of recovery files. The ISA check rejects LSE in the
kernel and unguarded LSE in userspace, and
checks native ELF OSABI. Recognized Rust outline-atomic helpers may contain an
LSE alternative behind a runtime-flag check with an LL/SC fallback. The A57
QEMU boot checks remain necessary to validate runtime feature selection.
The Switchvisor package tests cover the paired SD/development distributions,
fallback policy, UART/network profile changes, source metadata and rejection
of invalid inputs. They execute generated script control flow with stubbed
firmware commands to check SD versus USB image selection, overlay application
and failure paths; they do not emulate U-Boot or validate DTB contents. The SD
installer tests also check both entries and their installed-console dependencies.

The test-only `tests/boot-probe` project shares the production BSP entry,
framebuffer parser and packaging helpers. `nix build .#switch-boot-probe`
builds it without firmware or SD menu entries: the kernel, an initramfs of
`switch-init` and the dynamic loader (`tests/boot-probe/images.nix`), and the
packaged `Image`, `uImage` and `initramfs`. The QEMU fixture selects probe or kernel mode in its FDT.
The probe prints its entry state and the kernel's virtual and physical base,
and parks CPU0. The kernel's `/init` prints:

```text
SCARLET SWITCH USERSPACE REACHED
SCARLET SWITCH TIMER WAKE REACHED
```

Six measured `TIMER_CHECK` sleeps must succeed before the final marker.
This diagnostic image contains no desktop or interactive shell and is not
an SD installation target.

## Console and input

```sh
nix build .#scarlet-l4t-switch .#scarlet-rootfs-switch
sh tests/test-console.sh
sh tests/test-input-host.sh
python3 tests/test-input.py
```

The console checks exercise SWS rendering, catalog/filesystem access and
timer wakeups at EL1/EL2, including a screen-only case. They boot the
production initramfs with a copy of the full ext2 rootfs on QEMU virtio block.
Observation services are inserted into that copy; guest writes use a
temporary QEMU snapshot. To check an expanded image with preserved user data
before writing the SD, pass `--rootfs /path/to/prepared-rootfs.ext2` to
`tests/qemu-console.py`.
Input host tests cover transport deadlines, packet parsing, RTC conversion
and input state handling. The input fixture runs a separate test kernel and
observes the normal EventDevice → SWS → ScarletUI path; it is not linked
into the production image. In addition to gamepad delivery, it injects the
touchscreen's ten-slot type-B reports and checks native touch delivery,
`ScrollView` movement, momentum, interruption by a new touch and cancellation.

QEMU uses virtual PL011/GIC devices. These tests do not emulate Tegra
peripherals or verify Hekate, panel scanout, GPU execution, physical input
or sustained four-core operation.

## Driver and device checks

- [System power](system-power.md): shutdown/reboot commands, PMIC sequence,
  SMC/HVC integration checks and physical validation limits.
- [Audio QA](../tests/audio-qa/README.md): manually launched stereo,
  resampling and reopen checks.
- [NVDEC QA](../tests/nvdec-qa/README.md): encoded fixtures and independent
  software decode references.
- `cargo test --manifest-path tests/gpu-depth-qa/Cargo.toml`: depth QA
  host checks; physical execution is a separate device run.
- `python3 scripts/verify-maxwell-shaders.py`: checked-in shader provenance
  and hash validation.

The dynamic Maxwell and programmable graphics checks are:

```sh
python3 tests/sgfx-maxwell-build.py
cargo test --manifest-path shared/sgfx-nak/Cargo.toml --workspace
cargo test --manifest-path shared/maxwell-program-wire/Cargo.toml
cargo test --manifest-path shared/maxwell-image-layout/Cargo.toml
cargo test --manifest-path userspace/sgfx-shader-maxwell/Cargo.toml
cargo test --manifest-path userspace/sgfx-codegen-maxwell/Cargo.toml
python3 scripts/build-sgfx-maxwell.py
python3 tests/sgfx-maxwell-dynamic-smoke.py --scarlet-source /path/to/Scarlet --sgfx-source /path/to/sgfx
```

The shader tests compile actual WGSL/SPIR-V into SASS and validate the resulting
packages with the same verifier used by the kernel. They also compare generated
headers, reject unauthorized instructions and exercise image layout bounds.
The build writes an ELF audit beside the driver in `.scarlet/sgfx-maxwell/`.
Check native client dependency trees for the SGFX loader and absence of the
static Maxwell implementation.

Userspace packages build with plain Cargo for `aarch64-unknown-scarlet`. The
Scarlet toolchain keeps `/bin/scarlet-ld`'s `dlopen`, `dlsym`, `dlclose`,
`dlerror` and `environ` as dynamic imports and fails the link on any other
unresolved symbol. Applications neither link the Maxwell driver nor suppress
unresolved symbols. `projects/aarch64-switch-l4t/userspace.toml` holds only
compile-time flags; pass it with `--config` to build a package outside an image
exactly as the image does. The kernel's startup probes perform physical
draw/readback checks; those require a GM20B hardware run.
The dynamic smoke test boots a native client on QEMU Cortex-A57, loads the
actual audited driver through `scarlet-ld`, negotiates its ABI tables and
checks native std calls and rejection boundaries. It does not emulate GM20B.

For hardware runs, use [Switchvisor](switchvisor-usb-debug.md) to collect
UART logs and query the ordinary `gpu-info`, `cpufreqctl`, `power-info`,
`/dev/devfreq` and `/dev/thermal` interfaces as appropriate.
Confirm visible output and input behavior separately from device registration.

## Local output

QEMU artifacts go under `.cache/qa/`, `.cache/console-qa/` and
`.cache/input-qa-project/`. Build manifests are in the Nix outputs;
installation receipts go to `.scarlet/`.

Keep per-run logs, photos, hashes and measurements in ignored local output
directories. A successful build, file readback, device registration and
observed hardware behavior establish different things; report which was
actually checked in the relevant issue or pull request.
