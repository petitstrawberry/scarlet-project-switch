{
  description = "Scarlet Nintendo Switch T210 BSP and L4T bring-up tools";

  nixConfig = {
    extra-substituters = [ "https://scarlet-rust-toolchain.cachix.org" ];
    extra-trusted-public-keys = [ "scarlet-rust-toolchain.cachix.org-1:p+coBExi0nNTIvWF/oM9H9/1/GhwFtqGZ2Vs+4pYl6o=" ];
  };

  inputs = {
    # The Scarlet revision the kernel and userspace come from; it must match
    # the revision projects/aarch64-switch-l4t pins. The SDK, toolchain and
    # package set are Scarlet's own, so its cached builds are reused.
    scarlet.url = "github:petitstrawberry/Scarlet/776a60176c6d16e31b62858ae24f54eec24b2e74";
    nixpkgs.follows = "scarlet/nixpkgs";
    scarlet-rust-toolchain.follows = "scarlet/scarlet-rust-toolchain";
    scarlet-sdk.follows = "scarlet/scarlet-sdk";
    vulkan-headers-src = {
      url = "github:KhronosGroup/Vulkan-Headers/c46850864f4661461b0f6cb9922c058ffea4915e";
      flake = false;
    };
    llvm-libc-src.follows = "scarlet-sdk/llvm-src";
    rust-overlay.follows = "scarlet-rust-toolchain/rust-overlay";
    switchvisor-src = {
      url = "github:petitstrawberry/switchvisor/a8bb4a27a2b65bdc6c1691d027a736a7e72990e8";
      flake = false;
    };
  };

  outputs = { self, nixpkgs, scarlet, scarlet-rust-toolchain, scarlet-sdk, rust-overlay, switchvisor-src, vulkan-headers-src, llvm-libc-src, ... }:
    let
      systems = [ "aarch64-darwin" "aarch64-linux" "x86_64-linux" ];
      eachSystem = nixpkgs.lib.genAttrs systems;
      pkgsFor = system: import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      mkNxboot = pkgs: pkgs.runCommand "nxboot-0.3.2" { } ''
        mkdir -p "$out/bin"
        cp ${pkgs.fetchurl {
          url = "https://github.com/mologie/nxboot/releases/download/v0.3.2/nxboot";
          hash = "sha256-29uszEZDZ6vv9uzTeSuQRCsM8XsI4WkLv6kJC01ZVg4=";
        }} "$out/bin/nxboot"
        chmod +x "$out/bin/nxboot"
      '';
    in {
      packages = eachSystem (system:
        let
          pkgs = pkgsFor system;
          switchvisorRust = pkgs.rust-bin.stable.latest.minimal.override {
            targets = [ "aarch64-unknown-none-softfloat" ];
          };
          rustPlatform = pkgs.makeRustPlatform {
            cargo = switchvisorRust;
            rustc = switchvisorRust;
          };
          switchvisor = rustPlatform.buildRustPackage {
            pname = "switchvisor";
            version = "0.1.0-${builtins.substring 0 7 (switchvisor-src.rev or "local")}";
            src = switchvisor-src;
            cargoLock.lockFile = "${switchvisor-src}/Cargo.lock";
            cargoBuildFlags = [ "-p" "switchvisorctl" "-p" "switchvisor-tool" ];
            cargoTestFlags = [ "--workspace" ];
            RUSTDOC = "${switchvisorRust}/bin/rustdoc";
            nativeBuildInputs = [ pkgs.llvmPackages.llvm pkgs.dtc pkgs.python3 ];
            # cargo-auditable adds host-linker flags that rust-lld cannot use for EL2.
            auditable = false;
            postBuild = ''
              env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS \
                cargo build --offline --locked -p switchvisor --bin switchvisor \
                --features baremetal --target aarch64-unknown-none-softfloat --release
              llvm-objcopy -O binary target/aarch64-unknown-none-softfloat/release/switchvisor bootstrap.raw
              for profile in uart control net; do
                dtc -@ -I dts -O dtb -o usb-$profile.dtbo config/tegra210-usb-$profile.dts
              done
              dtc -@ -I dts -O dtb -o switchvisor-control.dtbo scarlet/switchvisor-control.dts
            '';
            postCheck = ''
              python3 scripts/check-el2-isa.py target/aarch64-unknown-none-softfloat/release/switchvisor
            '';
            postInstall = ''
              mkdir -p "$out/share/switchvisor"
              install -m644 bootstrap.raw usb-*.dtbo switchvisor-control.dtbo "$out/share/switchvisor/"
              cp ${pkgs.writeText "switchvisor-source.json" (builtins.toJSON {
                git = "https://github.com/petitstrawberry/switchvisor";
                rev = switchvisor-src.rev or null;
              })} "$out/share/switchvisor/source.json"
            '';
            meta = {
              description = "Switchvisor EL2 monitor, USB control CLI and image tools";
              homepage = "https://github.com/petitstrawberry/switchvisor";
              license = pkgs.lib.licenses.gpl2Only;
              platforms = systems;
              mainProgram = "switchvisorctl";
            };
          };
        in {
          inherit switchvisor;
          switchvisorctl = switchvisor;
          switchvisor-tool = switchvisor;
        } // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin { nxboot = mkNxboot pkgs; }
        // import ./nix/packages.nix {
          inherit pkgs scarlet scarlet-sdk switchvisor-src switchvisor;
          rustNix = scarlet-rust-toolchain;
        });
      # Installs the console and Switchvisor packages on the SD's FAT32
      # volume (scripts/install-sd.py; a dry run unless given --write).
      apps = eachSystem (system:
        let
          pkgs = pkgsFor system;
          packages = self.packages.${system};
        in {
          install-sd = {
            type = "app";
            program = "${pkgs.writeShellScript "install-sd" ''
              exec ${pkgs.python3}/bin/python3 ${./scripts/install-sd.py} \
                --console-package ${packages.scarlet-l4t-switch} \
                --switchvisor-package ${packages.scarlet-switchvisor-switch} "$@"
            ''}";
            meta.description = "Install the Scarlet boot files on the Switch's SD";
          };
        });
      devShells = eachSystem (system:
        let
          pkgs = pkgsFor system;
          rust = scarlet-rust-toolchain.packages.${system}.scarlet-rust-toolchain;
          switchvisor = self.packages.${system}.switchvisor;
          sdk = pkgs.rustPlatform.buildRustPackage {
            pname = "cargo-scarlet";
            version = "1.0.0";
            src = scarlet-sdk;
            buildAndTestSubdir = "cargo-scarlet";
            cargoLock.lockFile = "${scarlet-sdk}/Cargo.lock";
            nativeBuildInputs = [ pkgs.curl ];
            nativeCheckInputs = [ pkgs.git ];
          };
        in {
          default = pkgs.mkShell {
            packages = [
              rust sdk switchvisor pkgs.python3 pkgs.ripgrep pkgs.git pkgs.gh pkgs.curl
              pkgs.llvmPackages.llvm pkgs.llvmPackages.lld pkgs.dtc pkgs.cpio pkgs.qemu
              pkgs.cmake pkgs.ninja pkgs.meson pkgs.pkg-config pkgs.e2fsprogs pkgs.minicom
              pkgs.gnumake pkgs.autoconf pkgs.automake pkgs.libtool pkgs.texinfo
              pkgs.perl pkgs.ruby pkgs.gperf pkgs.bison pkgs.flex pkgs.unifdef pkgs.tcl
              pkgs.gawk pkgs.gnused pkgs.gnugrep pkgs.findutils pkgs.diffutils pkgs.patch
              pkgs.gnutar pkgs.gzip pkgs.bzip2 pkgs.xz pkgs.unzip pkgs.coreutils pkgs.file
              pkgs.pkgsCross.aarch64-multiplatform.buildPackages.gcc
            ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ (mkNxboot pkgs) ];
            hardeningDisable = [ "zerocallusedregs" ];
            SWITCHVISOR_DATA = "${switchvisor}/share/switchvisor";
            SCARLET_NATIVE_RUNTIME = "${scarlet-sdk.packages.${system}.scarlet-native-runtime}";
            SCARLET_NATIVE_CC = "${pkgs.llvmPackages.clang-unwrapped}/bin/clang";
            SCARLET_NATIVE_CXX = "${pkgs.llvmPackages.clang-unwrapped}/bin/clang++";
            SCARLET_NATIVE_AR = "${pkgs.llvmPackages.llvm}/bin/llvm-ar";
            SCARLET_NATIVE_RANLIB = "${pkgs.llvmPackages.llvm}/bin/llvm-ranlib";
            SCARLET_NATIVE_NM = "${pkgs.llvmPackages.llvm}/bin/llvm-nm";
            LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
            VULKAN_HEADERS_SOURCE_DIR = "${vulkan-headers-src}";
            SCARLET_LLVM_LIBC_SOURCE_DIR = "${llvm-libc-src}/libc";
            shellHook = ''
              export PATH="${rust}/bin:$PWD/scripts:$PATH"
              export SCARLET_RUST_ACTIVE_BIN="${rust}/bin"
              export SCARLET_RUST_TOOLCHAIN="${rust}"
              export SCARLET_PROBE_CC=${pkgs.llvmPackages.clang-unwrapped}/bin/clang
              # Match Scarlet's cross-C default. Per-application CC_<target>
              # settings can still choose a Linux sysroot when needed (yt).
              # Plain Clang also supplies the target flag to CMake builds.
              export TARGET_CC=${pkgs.llvmPackages.clang-unwrapped}/bin/clang
            '';
          };
          # Host protocol tests and kernel compilation do not use the USB
          # monitor or its SD payload. Keep that hardware tool in the default
          # shell without rebuilding it for every source-only CI check.
          ci = self.devShells.${system}.default.overrideAttrs (previous: {
            nativeBuildInputs = builtins.filter
              (input: input.outPath != switchvisor.outPath)
              previous.nativeBuildInputs;
            buildInputs = builtins.filter
              (input: input.outPath != switchvisor.outPath)
              (previous.buildInputs or []);
            SWITCHVISOR_DATA = "";
          });
        });
    };
}
