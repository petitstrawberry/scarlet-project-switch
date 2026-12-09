# Scarlet's video player with only the decoders Tegra has, replacing the full
# bundle's.
s:
[
  { kind = "copy"; source = "${s.packages.videoPlayer}/bin/video-player"; to = "/bin/video-player"; }
]
