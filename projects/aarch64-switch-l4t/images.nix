# The Switch images, composed by scarlet-sdk's lib.mkImages (nix/packages.nix):
# Scarlet's bundles from the Scarlet flake input, then this project's bundles
# (bundles/*.nix) and files.
s:
{
  initramfs = {
    format = "newc";
    output = ".scarlet/images/initramfs.cpio";
    layers = [
      s.bundles.sgfx-maxwell
      s.scarlet.base
      s.scarlet.cli-utils
      s.bundles.switchvisor
      s.scarlet.wireless
      s.scarlet.bluetooth
      s.bundles.wifi-firmware
      s.bundles.bluetooth-firmware
      s.bundles.joycon
      s.bundles.gpu-firmware
      s.bundles.usb-firmware-license
    ];
  };
  # Persistent distribution for the existing Scarlet MBR partition. This is a
  # filesystem image, never a replacement partition table for the shared SD.
  rootfs = {
    console-root = true;
    format = "ext2";
    output = ".scarlet/images/rootfs-switch-full.ext2";
    layers = [
      s.bundles.sgfx-maxwell
      # The full bundle's Vellum already includes ../scarlet.toml's Vellum
      # d41d959 layer.
      s.scarlet.full
      s.bundles.switchvisor
      s.bundles.wifi-firmware
      s.bundles.bluetooth-firmware
      s.bundles.joycon
      { kind = "copy"; source = "${s.packages.joyconManager}/bin/joycon-manager"; to = "/bin/joycon-manager"; }
      s.bundles.nvdec-player
      s.bundles.gpu-firmware
      { kind = "copy"; source = s.here + "/rootfs"; to = "/"; }
      s.bundles.usb-firmware-license
    ];
  };
}
