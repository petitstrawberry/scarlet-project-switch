# The boot fixture's initramfs (nix/packages.nix): switch-init as /init, with
# only the dynamic loader from Scarlet's base bundle.
s:
{
  initramfs = {
    format = "newc";
    output = ".scarlet/images/initramfs.cpio";
    layers = [
      (builtins.filter (layer: (layer.to or null) == "/bin/scarlet-ld") (
        builtins.concatMap (layer: if builtins.isList layer then layer else [ layer ]) s.scarlet.base
      ))
      {
        kind = "copy";
        source = "${s.packages.switchInit}/bin/switch-init";
        to = "/init";
      }
    ];
  };
}
