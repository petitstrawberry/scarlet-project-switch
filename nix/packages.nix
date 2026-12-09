# Nix-built Switch images. The kernel is scarlet-sdk's lib.mkKernel over this
# repository's BSP and driver modules; the initramfs and root filesystem are
# lib.mkImage over the artifact manifest
# projects/aarch64-switch-l4t/artifact-aarch64, which composes Scarlet's
# artifact bundles from the pinned Scarlet flake input with this project's
# own artifacts built here.
#
# Packaging for L4T (tools/package-l4t.sh) and the Switchvisor distribution
# combine these with the locally imported Noble boot stack and stay outside
# Nix for now.
{
  pkgs,
  # The Scarlet flake: its source is the kernel, the bundles and the video
  # player, and its scarlet-artifacts-aarch64.bindings the userspace those
  # bundles compose.
  scarlet,
  scarlet-sdk,
  # scarlet-rust-nix: the Rust toolchain and its Cargo builders.
  rustNix,
  # Source of the Switchvisor repository, whose scarlet crate is swvctl.
  switchvisor-src,
}:
let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) system;
  sdk = scarlet-sdk.packages.${system}.cargo-scarlet;
  toolchain = rustNix.packages.${system}.scarlet-rust-toolchain;
  nativeRuntime = scarlet-sdk.packages.${system}.scarlet-native-runtime;
  root = ../.;
  source =
    paths:
    lib.fileset.toSource {
      inherit root;
      fileset = lib.fileset.unions (map (path: root + path) paths);
    };

  project = "aarch64-switch-l4t";
  projectDir = "/projects/${project}";
  arch = "aarch64";
  triple = "aarch64-unknown-scarlet";

  # Every Scarlet Git source in the manifests is this flake input, bound by
  # revision, so the kernel and the userspace come from one Scarlet.
  scarletGit = "https://github.com/petitstrawberry/Scarlet";
  scarletBinding = {
    "git:${scarletGit}#rev:${scarlet.rev}" = scarlet.outPath;
  };

  # The kernel and the bundles must come from the bound Scarlet.
  kernelRev = (lib.importTOML (root + "${projectDir}/scarlet.toml")).bsp.kernel.source.rev or null;
  kernel =
    assert lib.assertMsg (kernelRev == scarlet.rev)
      "${projectDir}/scarlet.toml pins the kernel at ${toString kernelRev}, but the scarlet input is ${scarlet.rev}";
    let
      # Without the project's run tools, image layers and imported firmware,
      # which the kernel does not read.
      src = lib.fileset.toSource {
        inherit root;
        fileset = lib.fileset.unions [
          (lib.fileset.difference (root + projectDir) (
            lib.fileset.unions (
              map (path: lib.fileset.maybeMissing (root + "${projectDir}/${path}")) [
                "tools"
                "rootfs"
                "initramfs-dev"
                "bootloader"
                "bundles"
                "artifact-aarch64"
                "firmware"
                "bsp/target"
              ]
            )
          ))
          (root + "/drivers")
          (root + "/shared")
          (root + "/userspace/joycon-abi")
        ];
      };
      vendor = rustNix.lib.vendorCargoDeps {
        inherit pkgs;
        name = "scarlet-kernel-${project}";
        lockFile = "${src}${projectDir}/bsp/Cargo.lock";
        hash = "sha256-iDP0r/4FSlxm09/rEsBT5JbTYCybKDP2SHxvKwYV0CA=";
      };
      # The kernel is bound to the Scarlet input by path while the drivers
      # name it by Git revision; without this Cargo would build both.
      cargoConfig = pkgs.runCommand "scarlet-kernel-${project}-cargo-config" { } ''
        cat ${vendor}/.cargo/config.toml > $out
        cat >> $out <<EOF

        [patch."https://github.com/petitstrawberry/Scarlet"]
        scarlet = { path = "${scarlet}/kernel" }
        scarlet-abi = { path = "${scarlet}/user/lib/scarlet-abi" }
        EOF
      '';
    in
    scarlet-sdk.lib.mkKernel {
      inherit pkgs sdk toolchain;
      name = "scarlet-kernel-${project}";
      project = "${src}${projectDir}";
      target = "${src}${projectDir}/bsp/targets/aarch64-switch-none-elf.json";
      inherit cargoConfig;
      cargoLock = "${src}${projectDir}/bsp/Cargo.lock";
      bindings = scarletBinding;
    };

  # What the cargo-scarlet build's project Cargo configuration
  # (userspace.toml) sets for every userspace package.
  cargoConfig = root + "${projectDir}/userspace.toml";
  # Environment the native build scripts read.
  buildEnv = {
    SCARLET_NATIVE_RUNTIME = "${nativeRuntime}";
    SCARLET_NATIVE_CC = "${pkgs.llvmPackages_21.clang-unwrapped}/bin/clang";
  };

  # This repository's userspace artifacts.
  userspaceSrc = source [
    "/userspace"
    "/shared"
    "/scripts/build-sgfx-maxwell.py"
    "/scripts/elf_audit.py"
  ];
  crate =
    dir: args:
    rustNix.lib.buildRustPackage (
      {
        inherit pkgs;
        src = userspaceSrc;
        target = triple;
        dir = "userspace/${dir}";
        lockFile = "userspace/${dir}/Cargo.lock";
        cargoConfigs = [ cargoConfig ];
        env = buildEnv;
      }
      // args
    );

  # scripts/build-sgfx-maxwell.py's build: the driver library and its
  # manifest under sgfx/, audited as that script audits them.
  sgfxMaxwell =
    let
      library = "libsgfx_scarlet_maxwell.so";
      plugin = "userspace/sgfx-backend-scarlet-maxwell-plugin";
    in
    crate "sgfx-backend-scarlet-maxwell-plugin" {
      name = "sgfx-backend-scarlet-maxwell-plugin-${arch}";
      package = "sgfx-backend-scarlet-maxwell-plugin";
      cargoHash = "sha256-Al/VRud8y0SRQIt50yazvXO9bcyLXP6B0T6/cvn9+u4=";
      libraries = [ "sgfx_scarlet_maxwell" ];
      # The packaged Scarlet std has native objects without LLVM bitcode, so
      # the driver links without cross-crate LTO.
      env = buildEnv // {
        CARGO_PROFILE_RELEASE_LTO = "false";
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "1";
      };
      rustcArgs = lib.concatMapStringsSep " " (arg: "-C link-arg=${arg}") [
        "--hash-style=both"
        "-z"
        "now"
        "-z"
        "defs"
        "--exclude-libs=ALL"
        "--entry=0"
        "-soname"
        library
      ];
      postInstall = ''
        mkdir -p $out/sgfx
        mv $out/lib/${library} $out/sgfx/
        cp ${userspaceSrc}/${plugin}/scarlet-maxwell.sgfx-driver $out/sgfx/
        python3 - ${userspaceSrc}/scripts/build-sgfx-maxwell.py $out/sgfx/${library} <<'EOF'
        import importlib.util, json, sys
        spec = importlib.util.spec_from_file_location("build_sgfx_maxwell", sys.argv[1])
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        print(json.dumps(module.audit_driver(sys.argv[2])))
        EOF
      '';
    };

  joycond = crate "joycond" {
    name = "joycond-${arch}";
    package = "joycond";
    cargoHash = "sha256-W3WwfgXPiJOQmsEqGKQetyZonOOqfZmgwKzlMshPYyA=";
    bins = [ "joycond" ];
  };

  joyconManager = crate "joycon-manager" {
    name = "joycon-manager-${arch}";
    package = "joycon-manager";
    cargoHash = "sha256-Nj1cGL4nDyedSzBRCPaNHqvpMdaopeXx2x3LPks6nPE=";
    bins = [ "joycon-manager" ];
  };

  # bundles/nvdec-player.toml: Scarlet's video player with only the
  # decoders Tegra has, built from the Scarlet input with its locked crates.
  videoPlayer =
    let
      lockFile = ".cargo/Cargo.lock";
    in
    rustNix.lib.buildRustPackage {
      inherit pkgs lockFile;
      src = scarlet;
      name = "video-player-tegra-${arch}";
      target = triple;
      dir = "user/video_player";
      package = "video_player";
      bins = [ "video-player" ];
      defaultFeatures = false;
      features = [
        "h264-stateless-hw"
        "mp4-aac"
      ];
      # Scarlet's vendored crates for that lock, as its artifacts build them.
      cargoDeps = rustNix.lib.vendorCargoDeps {
        inherit pkgs;
        name = "scarlet-.cargo";
        lockFile = "${scarlet}/${lockFile}";
        hash = (import "${scarlet}/nix/artifact-hashes.nix").locks.${lockFile};
        fixup = ''
          for ring in $vendor/source-git-*/ring-*; do touch "$ring/.git"; done
        '';
      };
      env = buildEnv;
    };

  # Switchvisor's scarlet bundle: its control CLI.
  swvctl = rustNix.lib.buildRustPackage {
    inherit pkgs;
    src = switchvisor-src;
    name = "swvctl-${arch}";
    target = triple;
    dir = "scarlet";
    lockFile = "scarlet/Cargo.lock";
    cargoHash = "sha256-nOuBMQu/kFArir3a0WzO4FhshUNiD4HAFC2iNBuFq5A=";
    package = "scarlet-switchvisor";
    features = [ "cli" ];
    bins = [ "swvctl" ];
    cargoConfigs = [ cargoConfig ];
  };

  # The radio firmware, from the Switchroot sources the Noble image packages
  # it from; each file is checked against the pin in <radio>-firmware.json.
  #
  # The Wi-Fi firmware and the Bluetooth patch are in the Switchroot kernel
  # (the 5.1.2 revision docs/input.md references) in Intel HEX, distributed
  # under Cypress's permission in its firmware/WHENCE.
  switchrootKernel = "https://raw.githubusercontent.com/CTCaer/switch-l4t-kernel-4.9/2d0059fd3167a8df756de2aa0489d4aa70a9fc15";
  ihex =
    file: hash:
    pkgs.fetchurl {
      url = "${switchrootKernel}/firmware/brcm/${file}.ihex";
      inherit hash;
    };
  radioSources = {
    "brcmfmac4356A3-pcie.bin" = {
      source = ihex "brcmfmac4356A3-pcie.bin" "sha256-2ryKm+dStvj7DqbKCNXzbK/WsaMLic2n1yFkTV7XTjw=";
      convert = "python3 ${./ihex-to-bin.py} $source $out";
    };
    "BCM4356A3.hcd" = {
      source = ihex "BCM4356A3.hcd" "sha256-OjZMO9CJOs2GTjFaWB/uJ7NvLV8H1GcfGOlqO/AeL2Y=";
      convert = "python3 ${./ihex-to-bin.py} $source $out";
    };
    # The board's NVRAM from switch-l4t-configs (Unlicense). The Noble image
    # has Broadcom's placeholder MAC in it, this file zeros; the driver
    # replaces the line with the device tree's address either way.
    "brcmfmac4356A3-pcie.txt" = {
      source = pkgs.fetchurl {
        url = "https://gitlab.com/switchroot/switch-l4t-configs/-/raw/bead5330ef2ae2e37d9f321bf6063cee8f2082f5/switch-wireless-nvram/brcmfmac4356-pcie.txt";
        hash = "sha256-4pkeNMjmQkzbAcpIOvSf4bw10xf1UqOQ6ZjTQCrsdio=";
      };
      convert = "sed 's/^macaddr=00:00:00:00:00:00$/macaddr=00:90:4c:1a:a0:01/' $source > $out";
    };
  };
  radioFirmware =
    radio:
    let
      pins = lib.importJSON (root + "${projectDir}/${radio}-firmware.json");
      # The pin is the output hash, so a file that differs from the pinned
      # one fails to build.
      files = lib.mapAttrs (
        name: pin:
        let
          spec = radioSources.${name} or (throw "no source for the pinned ${radio} firmware ${name}");
        in
        pkgs.runCommand name
          {
            inherit (spec) source;
            nativeBuildInputs = [ pkgs.python3 ];
            outputHashMode = "flat";
            outputHashAlgo = "sha256";
            outputHash = pin.sha256;
          }
          spec.convert
      ) pins.files;
    in
    # Regular files, as the image copies them.
    pkgs.runCommand "switch-${radio}-firmware" { } ''
      mkdir $out
      ${lib.concatStrings (lib.mapAttrsToList (name: file: "cp ${file} $out/${name}\n") files)}
    '';

  # scripts/prepare-gm20b-firmware.py's files from NVIDIA's linux-firmware at
  # the pinned revision, installed by that script, which verifies them again.
  gpuFirmware =
    let
      pins = lib.importJSON (root + "${projectDir}/gpu-firmware.json");
      sources = lib.mapAttrs' (
        name: pin:
        let
          path = pin.source or name;
        in
        lib.nameValuePair path (
          pkgs.fetchurl {
            url = "https://raw.githubusercontent.com/${pins.repository}/${pins.revision}/${path}";
            inherit (pin) sha256;
          }
        )
      ) pins.files;
      scripts = source [
        "/scripts/prepare-gm20b-firmware.py"
        "${projectDir}/gpu-firmware.json"
      ];
    in
    pkgs.runCommand "switch-gm20b-firmware" { nativeBuildInputs = [ pkgs.python3 ]; } ''
      cp -R ${scripts} repo
      chmod -R u+w repo
      python3 repo/scripts/prepare-gm20b-firmware.py \
        --source ${pkgs.linkFarm "linux-firmware-gm20b" sources} --install-dir $out
    '';

  bindings =
    scarlet.packages.${system}.scarlet-artifacts-aarch64.bindings
    // {
      "input:switch/sgfx-maxwell" = "${sgfxMaxwell}/sgfx";
      "input:switch/joycond" = "${joycond}/bin/joycond";
      "input:switch/joycon-manager" = "${joyconManager}/bin/joycon-manager";
      "input:switch/video-player" = "${videoPlayer}/bin/video-player";
      "input:switch/swvctl" = "${swvctl}/bin/swvctl";
      "input:switch/wifi-firmware" = radioFirmware "wifi";
      "input:switch/bluetooth-firmware" = radioFirmware "bluetooth";
      "input:switch/gpu-firmware" = gpuFirmware;
    };

  # `input:` identities and archive URLs the selected images use, following
  # bundles in this repository and in the bound Scarlet checkout, so that
  # evaluation names any artifact without a build.
  # The files the images read: the artifact manifest and the bundles and
  # copy sources it names.
  imagePaths = [
    "${projectDir}/artifact-${arch}"
    "${projectDir}/bundles"
    "${projectDir}/rootfs"
    "/userspace/joycond/stemd.toml"
    "/drivers/usb/tegra210-xusb/firmware/LICENCE.nvidia"
  ];
  imageSource = source imagePaths;
  # Whether a repository path is part of imageSource.
  inImageSource =
    path:
    lib.any (
      included:
      let
        prefix = toString (root + included);
      in
      toString path == prefix || lib.hasPrefix "${prefix}/" (toString path)
    ) imagePaths;
  manifest = root + "${projectDir}/artifact-${arch}/scarlet.toml";
  imageInputs =
    selected:
    let
      bundleFile =
        file: layer:
        if layer ? path then
          dirOf file + "/${builtins.replaceStrings [ "{arch}" ] [ arch ] layer.path}"
        else if layer.source.git or null == scarletGit && layer.source.rev or null == scarlet.rev then
          "${scarlet}/${layer.subdir or ""}/${layer.bundle or "bundle.toml"}"
        else
          throw "${toString file}: bundle source ${builtins.toJSON layer.source} is not the Scarlet flake input";
      inputsOf =
        file: layers:
        lib.concatMap (
          layer:
          if layer.kind == "copy" && lib.hasPrefix "input:" layer.source then
            [ layer.source ]
          else if
            layer.kind == "copy"
            && (
              let
                path = dirOf file + "/${layer.source}";
              in
              !builtins.pathExists path || (builtins.isPath path && !inImageSource path)
            )
          then
            throw "${toString file}: copy source ${layer.source} is not in the image source"
          else if layer.kind == "archive" && builtins.elem arch (layer.architectures or [ arch ]) then
            [ (builtins.replaceStrings [ "{arch}" ] [ arch ] layer.url) ]
          else if layer.kind == "bundle" then
            let
              path = bundleFile file layer;
            in
            inputsOf path (lib.importTOML path).layers or [ ]
          else if builtins.elem layer.kind [ "cargo" "script" "app" ] then
            throw "${toString file}: a ${layer.kind} layer has no artifact; use the artifact bundle"
          else
            [ ]
        ) layers;
      images = (lib.importTOML manifest).images;
      closure =
        names:
        let
          next = lib.unique (names ++ lib.concatMap (name: images.${name}.deps or [ ]) names);
        in
        if next == names then names else closure next;
    in
    lib.unique (lib.concatMap (name: inputsOf manifest images.${name}.layers or [ ]) (closure selected));

  image =
    { images, name }:
    let
      used = imageInputs images;
      unbound = builtins.filter (identity: !(bindings ? ${identity})) used;
    in
    if unbound != [ ] then
      throw "${name}: no artifact for ${lib.concatStringsSep ", " unbound}"
    else
      scarlet-sdk.lib.mkImage {
        inherit pkgs sdk images name;
        target = "aarch64-unknown-none-elf";
        bindings = lib.getAttrs used bindings // scarletBinding;
        project = "${imageSource}${projectDir}/artifact-${arch}";
      };
in
{
  scarlet-kernel-switch = kernel;
  sgfx-backend-scarlet-maxwell-plugin = sgfxMaxwell;
  joycond = joycond;
  joycon-manager = joyconManager;
  video-player-tegra = videoPlayer;
  swvctl = swvctl;
  switch-gm20b-firmware = gpuFirmware;
  switch-wifi-firmware = radioFirmware "wifi";
  switch-bluetooth-firmware = radioFirmware "bluetooth";

  # The initramfs tools/package-l4t.sh packages with the kernel for L4T.
  scarlet-initramfs-switch = image {
    images = [ "initramfs" ];
    name = "scarlet-initramfs-switch";
  };

  # The persistent root filesystem for the existing Scarlet partition.
  scarlet-rootfs-switch = image {
    images = [ "rootfs" ];
    name = "scarlet-rootfs-switch";
  };
}
