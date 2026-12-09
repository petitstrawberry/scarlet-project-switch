# The Bluetooth firmware bluetooth-firmware.json pins, fetched from
# Switchroot's sources.
s:
[
  { kind = "copy"; source = s.packages.bluetoothFirmware; to = "/lib/firmware/brcm"; }
]
