# The Wi-Fi firmware wifi-firmware.json pins, fetched from Switchroot's sources.
s:
[
  { kind = "copy"; source = s.packages.wifiFirmware; to = "/lib/firmware/brcm"; }
]
