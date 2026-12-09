# Input and RTC

The console project links the SoC, RTC, touchscreen and Joy-Con modules. The common kernel
provides native input metadata, I2C registration and timekeeping. SWS and
ScarletUI use board-independent gamepad events and optional menu navigation.
The image remains the normal console distribution and service stack.
PIO transports explicitly manage their own CAR resets and omit automatic
DMA/IOMMU resolution through the common `PlatformProbeOptions` API. The
firmware properties remain intact; existing drivers keep every dependency hook.

| Module | Device or provider | Current implementation |
| --- | --- | --- |
| `scarlet-driver-tegra210` | CAR, pinmux, GPIO, PMC, I2C controllers, UARTB/C/D | Declared FDT resources/phandles, bounded polling and bus recovery |
| `scarlet-driver-max77620` | PMIC on I2C5, RTC at address 0x68 | RTC read latch and wall-clock seed; LDO6 touch supply |
| `scarlet-driver-stm-ftm4` | STM FTM4 on I2C3 at 0x49 | Ten-contact type-B `/dev/touchscreenN` stream and boot-time `SW_TABLET_MODE` on `/dev/switchN` |
| `scarlet-driver-joycon` | Official attached left/right Joy-Con rails | Combined native `/dev/gamepadN`, buttons, both sticks and hat |
| `scarlet-driver-bcm-bluetooth` | BCM4356A3 on UARTD | H4 transport, controller patch and board Bluetooth address for Scarlet's Classic Bluetooth stack |
| `scarlet-driver-switch-buttons` | GPIO PX7/PX6, active low | Debounced volume down/up on `/dev/buttonsN` |

## Controls and scope

The Joy-Con worker queues normal 15 ms input requests into the UART FIFO
without polling the transmit shift register to completion. Initialization and
baud changes retain synchronous transmission. FIFO-full waits still have a
100 ms deadline and sleep when scheduling is available.

UART RX notifications occur on an empty-to-ready queue transition; the worker
checks that queue before sleeping, so fragmented reports cannot lose a wake.
Line errors and software overflow mask the UART interrupt source immediately
in the top half. Failed links keep RX masked throughout the one-second retry
backoff and rearm it only after resetting the UART for a new handshake. This
prevents a continuously faulty rail from repeatedly waking the worker and
postponing recovery. Host tests exercise persistent errors, bounded continuous
RX, overflow, fragmented reports, and the backoff/rearm sequence.

On 2026-10-25, board commit `e3edd8f` passed 59 Tegra210 transport tests and
7 Joy-Con protocol tests, the release kernel build, and the Cortex-A57 ISA
audit. Kernel ELF SHA256 was
`c2a47cfb9253e24c5e61bfd798435a187c176278745871ea97da1024bf215902`.
Both console images and Switchvisor SD boot files were installed through the
user-provided UMS connection and every packaged file passed SD readback.
The installed rootfs already contained the latest normal desktop/tablet runtime.

Hardware ran that kernel through the Switchvisor USB bundle, using the SD
rootfs. Across a 180-second capture, 17 valid `top` samples showed Joy-Con at
1.8–3.5% of one CPU, versus earlier ordinary samples of 5.3–5.4%. The capture
had no UART error or CPU-watchdog reports; the user confirmed normal buttons
and sticks on both controllers. The earlier 100.1% sample was not reproduced,
so its exact triggering condition remains unidentified. Fault/backoff behavior
is covered by host tests, rather than a physical fault-injection claim.

The body volume buttons emit standard `KEY_VOLUMEDOWN`/`KEY_VOLUMEUP` events.
The driver validates the ODIN `gpio-keys` wiring and debounce interval,
samples every 8 ms using a sleeping worker, and leaves repeat to SWS. The
buttons are a separate input class and do not advertise a typing keyboard.
SWS reserves these keys for Scarlet Shell in both Console and Desktop;
the shell adjusts SAS volume by 5%, supports hold-to-repeat, and shows a
passive OSD for 1.5 seconds after the last adjustment. The OSD preserves app
focus and passes pointer/touch input through. Power-button handling is not
included. Both the kernel and rootfs must be updated together.

The Switch configuration selects East (Nintendo A) to confirm, South
(Nintendo B) to cancel, left stick or directional buttons to navigate, and
HOME to invoke the existing shell home action. Input is not translated into
keyboard events by the Joy-Con driver. SWS owns optional menu conversion;
applications can also consume native buttons and normalized axes.
See the [SWS input contract](https://github.com/petitstrawberry/Scarlet/blob/e027956300006bd8a41c42691c6925c63039fd43/docs/graphics/gamepad-input.md)
and [ScarletUI API](https://github.com/petitstrawberry/scarlet-ui/blob/6ef3e3c4da42898e8077b3698f08a95f9f718b8c/docs/GAMEPAD_INPUT.md).

Touch coordinates use the FDT's landscape logical range and the ordinary SWS
touch path; no Switch-specific UI or extra rotation is introduced. All slots
are reported in each active frame so a consumer can recover after input loss.
FIFO drains preserve every contact press and release, including a complete
tap queued during a delayed poll. Motion is coalesced within the drain, with
the last position published before release. Each complete snapshot uses one
queue publication and reader wake; unchanged state generates no report.
The ScarletUI revision declared in the upstream Cargo and bundle manifests
subscribes to SWS native touch frames and routes finger drags to `ScrollView`,
including momentum after release. The older mouse
compatibility path supports taps but does not provide touch scrolling. This
requires rebuilding the userspace applications in the rootfs, not just the kernel.
Controller reset, I2C failure and Joy-Con detach/stale input release state.
All configuration, FIFO and connection waits have finite deadlines. Input
workers run after normal device probing and failures do not park kernel boot.

The desktop uses tablet posture by default; shell presentation remains desktop.
ScarletUI's per-editor `automatic_software_keyboard(false)` setting suppresses
automatic panel display without disabling physical keyboard or text editing.
The calculator uses it for its expression field because it provides a keypad.
Applications need rebuilding with the pinned ScarletUI to receive the shared
button fix: a held touch can still activate on release inside a button, while
scroll takeover or leaving the button cancels activation.

On 2026-10-24, physical Switch testing confirmed improvement in both missing
calculator digits and unwanted automatic keyboard display with Scarlet
`4fcc8a07b98f6bbe6a88d335179623fa926dfe2b` and ScarletUI
`775e42f502f4e150bb614bbe2c1ed76d46530484`. The server, shell, keyboard,
calculator, Notepad and Maxwell library were installed on the SD rootfs over
USB networking with staged-file readback verification and atomic rename.
The earlier FTM4 FIFO fix alone had not resolved the calculator symptom.
Drawer presentation delay remains a separate unresolved issue; this input
confirmation does not establish animation smoothness or general UI latency.

RTC initialization requests only the read latch; it does not write calendar
fields, alarm state or reboot reason. The raw hardware calendar is interpreted
as UTC. Horizon's separate user-time offset is not available here, so the raw
RTC may differ from the time displayed by Horizon. This is a wall-clock seed;
the kernel's monotonic timer and resume behavior remain the existing timer path.

Joy-Con runtime RX drains a bounded interrupt-fed UART ring. Its worker waits
for input or the next protocol deadline and publishes each HID transition.
The ISR performs no packet parsing, allocation or inter-byte waiting.

The rail driver targets Erista/ODIN SKU 0 and official attached Joy-Con. Sticks
use nominal 12-bit range/center rather than factory/user calibration.
Rumble, Joy-Con battery reporting, Hori controllers,
Switch Lite and Tegra USB input are outside this implementation.

## Bluetooth on ODIN

The `brcm,bcm43438-bt` child of `serial@70006300` describes the Bluetooth
side of the BCM4356A3. UARTD carries H4 at 115200 baud, non-inverted 8N1
with RTS/CTS. PH4 enables the radio and PH3 holds device wake active low.
UARTB/C continue to serve the attached Joy-Con rails. [ODIN device tree](https://github.com/CTCaer/switch-l4t-platform-t210-nx/blob/cf785c4c176499b301170d79fe57b77f365b73cd/kernel-dts/nx-platforms/tegra210-odin-common.dtsi#L479-L492)

On 2026-11-27, a physical ODIN Switch brought `/dev/bluetooth0` to HCI
ready. Read Local Version reported ROM build 0 at
step 2. After Launch RAM, UARTD discarded one byte and recorded BREAK
(`0x10`) before rearming RX. At step 198 the controller reported patch build
112, Broadcom manufacturer `0x000f` and LMP subversion `0x2409`. HCI
reported an ACL MTU of 1021 bytes and eight transmit buffers. From a root
session through the broker, `btctl status` reported `ready=true`.

The same Switch discovered a genuine right Joy-Con by name. The
`btctl pair` request saved the bond. The peer then reported
`connected=true encrypted=true profile-ready=true last-error=0`. The
wireless Joy-Con appeared as `/dev/gamepad1` alongside `/dev/gamepad0`
for the attached rails. The tester confirmed that the UI responded to
input from the wireless right Joy-Con.

The Bluetooth bundle installs `btctl` and the Switch Joy-Con bundle installs
`joycond` in the initramfs and full rootfs. Pair each detached half with `btctl pair <MAC>` and use
`btctl devices` to see both links. Each half initially works upright. For
a single horizontal controller, hold SL and SR on that half. For a combined
controller, hold L on the left half and R on the right half together.
On the Switch desktop, open **Joy-Con** from the app list to see the player
assigned to each wireless controller, change its orientation, combine two halves,
or use them separately. The app follows changes made with the physical buttons.
`joycond` publishes the selected grip as a native gamepad. The rail
controller continues to provide input when the Joy-Con are attached.

Scarlet's Bluetooth host discovers the Classic HID service and its report
descriptor through SDP and registers the device with the common HID bus.
The Switch builds the `scarlet-driver-joycon-bt` kernel module to bind the
Nintendo product IDs and handle initialization, input reports and player
lights. The module exposes one decoded input stream per wireless half.
`joycond` uses those streams to select layouts and publish gamepads.

### Bluetooth firmware

Use the local Switchroot **Ubuntu Unity Noble 5.1.2** archive named in the
firmware manifest, or its extracted rootfs. From the repository root, choose
the command that matches your source. Archive extraction requires a `tar`
that reads 7z archives and `debugfs`. [Pinned filename and SHA-256 hashes](../projects/aarch64-switch-l4t/bluetooth-firmware.json)

```sh
# Extracted rootfs
python3 scripts/import-wifi-firmware.py --radio bluetooth \
  --directory /path/to/extracted-rootfs/lib/firmware/brcm

# Original local archive
python3 scripts/import-wifi-firmware.py --radio bluetooth \
  --archive /path/to/theofficialgman-ubuntu-unity-noble-5.1.2-2026-05-13.7z
```

The importer verifies the 39,008-byte `BCM4356A3.hcd` and stores it under
`projects/aarch64-switch-l4t/firmware/bluetooth/`, which Git ignores; the
wireless QA scripts read it there. The images fetch the same pinned file from
the Switchroot kernel sources and install it at
`/lib/firmware/brcm/BCM4356A3.hcd`. At startup
the worker checks the file digest, identifies the ROM by manufacturer and
LMP subversion, then downloads the patch. Each Write RAM requires a matching
Command Complete. At the final Launch RAM, the driver parses any complete
reply queued before a reboot BREAK. It waits 250 ms for the controller to
restart, waits for quiet RX and asserted CTS, then issues Reset and reads
the version again. A changed, nonzero build on the same controller permits
the driver to program and read back the address supplied by U-Boot in
`/chosen/nvidia,bluetooth-mac`. [Switchroot PatchRAM sequence](https://github.com/CTCaer/switch-l4t-kernel-4.9/blob/2d0059fd3167a8df756de2aa0489d4aa70a9fc15/drivers/bluetooth/btbcm.c#L115-L175)

## Checks

See [development checks](testing.md#console-and-input) for transport, packet
parser and synthetic SWS/ScarletUI input tests.

On the Switch, check both Joy-Con halves, directional/A/B/HOME operation,
detach/reconnect, touch selection and the Clock app. Transport errors should
release input state while allowing the normal shell to remain usable.

## Reference priority

Use the Switchroot L4T Linux drivers as the primary reference for device
initialization, power sequencing and live input handling. The installed
Kubuntu Noble release is L4T 5.1.2; pin source comparisons to that release
where available. Hekate remains a supplementary reference for the firmware
state inherited at boot, board pin wiring and the bootstrap protocol.
Keep source-derived expectations separate from observed Scarlet hardware
results.

## Source provenance

The primary device reference is Switchroot's Linux 5.1.2 release, pinned to `CTCaer/switch-l4t-kernel-4.9` commit
`2d0059fd3167a8df756de2aa0489d4aa70a9fc15`:

- [Linux attached Joy-Con](https://github.com/CTCaer/switch-l4t-kernel-4.9/blob/2d0059fd3167a8df756de2aa0489d4aa70a9fc15/drivers/input/joystick/joycon-serdev.c)
- [Linux STM FTM4 touchscreen](https://github.com/CTCaer/switch-l4t-kernel-4.9/blob/2d0059fd3167a8df756de2aa0489d4aa70a9fc15/drivers/input/touchscreen/stm/ftm4_ts.c)
- [Linux Tegra I2C](https://github.com/CTCaer/switch-l4t-kernel-4.9/blob/2d0059fd3167a8df756de2aa0489d4aa70a9fc15/drivers/i2c/busses/i2c-tegra.c)
- [Linux Tegra UART](https://github.com/CTCaer/switch-l4t-kernel-4.9/blob/2d0059fd3167a8df756de2aa0489d4aa70a9fc15/drivers/tty/serial/serial-tegra.c)
- [Linux MAX77620 RTC](https://github.com/CTCaer/switch-l4t-kernel-4.9/blob/2d0059fd3167a8df756de2aa0489d4aa70a9fc15/drivers/rtc/rtc-max77686.c)

Register sequences and wire commands were checked against Hekate v6.5.3,
commit `e487de8fdd6ca9c3f608d1d18c097a86355912b9`, by naehrwert and CTCaer.
The external driver crates retain **GPL-2.0-only** licensing for the adapted
sequences and protocol data. Boot firmware comes from the pinned Noble bootstack. The Bluetooth patch comes
from the Noble root filesystem as described above.

- [Hekate Tegra I2C](https://github.com/CTCaer/hekate/blob/e487de8fdd6ca9c3f608d1d18c097a86355912b9/bdk/soc/i2c.c)
- [Hekate attached Joy-Con](https://github.com/CTCaer/hekate/blob/e487de8fdd6ca9c3f608d1d18c097a86355912b9/bdk/input/joycon.c)
- [Hekate touchscreen](https://github.com/CTCaer/hekate/blob/e487de8fdd6ca9c3f608d1d18c097a86355912b9/bdk/input/touch.c)
- [Hekate RTC](https://github.com/CTCaer/hekate/blob/e487de8fdd6ca9c3f608d1d18c097a86355912b9/bdk/power/max77620-rtc.c)
- [Hekate body buttons](https://github.com/CTCaer/hekate/blob/e487de8fdd6ca9c3f608d1d18c097a86355912b9/bdk/utils/btn.c)
- [Hekate shared 5 V rail](https://github.com/CTCaer/hekate/blob/e487de8fdd6ca9c3f608d1d18c097a86355912b9/bdk/power/regulator_5v.c)
- [Linux Tegra bus-clear status/STOP definition](https://github.com/torvalds/linux/blob/2779759c090ea0e78109a0cad0a81d869adfb459/drivers/i2c/busses/i2c-tegra.c)

The actual ODIN DTB and Noble U-Boot sources used for address, phandle,
polarity and pin-range verification are described in the [boot contract](boot-architecture.md).


## Software keyboard

The rootfs starts `soft-keyboard` as an SWS input-panel provider. Focusing a text
editor on a touch device opens it; **Hide** dismisses it and touching an editor
opens it again. Terminal requests the same panel when its terminal view is
touched. The landscape layout follows the iPad key grid: Tab/Delete flank the
Q row, Ctrl/Return flank the A row, Shift flanks the Z row, and the bottom row
uses language, layer, Alt, Space, layer, and Hide keys. It also provides numbers,
one-shot Shift, fast double-tap Shift lock, cursor keys, and the **あ / A** IME toggle.
Mozc/SKK remain the selected conversion engine. The panel keeps keyboard focus
in the editor; focused and maximized windows resize above it. Touch capture
keeps small finger motion and the visual inter-key gaps inside the nearest key.

The SWS/TextInput extension and ScarletUI touch activation are carried by the
upstream revisions declared in Cargo and bundle manifests, so published builds
do not require sibling checkouts. Rebuild the rootfs to update the server, clients, keyboard, and service
configuration together. `tests/test-input.py --panel` exercises the installed
keyboard's touch-to-key path and editor focus in QEMU.
