{
  description = "Glosser desktop app and development shell for Linux";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      forEachSystem = lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
      ];
      manifest = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package;

      # Exclude local data and avoid rebuilding Rust for changes to the docs or demo media.
      src = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./src
          ./tests
          ./assets/logos
          ./packaging/AppIcon.svg
          ./packaging/linux/app.glosser.desktop.desktop
          ./packaging/windows/build.rs
        ];
      };
    in
    {
      packages = forEachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          # GPUI loads the graphics and display libraries at runtime.
          runtimeLibraryPath = lib.makeLibraryPath (
            with pkgs;
            [
              vulkan-loader
              wayland
              libxkbcommon
              libX11
              libxcb
              libGL
            ]
          );
          glosser = pkgs.rustPlatform.buildRustPackage {
            pname = manifest.name;
            inherit (manifest) version;
            inherit src;
            cargoLock.lockFile = ./Cargo.lock;
            buildFeatures = [ "gpui-ui" ];
            cargoBuildFlags = [
              "--bin"
              "glosser"
            ];
            nativeBuildInputs = with pkgs; [
              pkg-config
              makeWrapper
              desktop-file-utils
            ];
            nativeCheckInputs = [ pkgs.procps ];
            buildInputs = with pkgs; [
              openssl
              fontconfig
              freetype
              libxkbcommon
              libX11
              libxcb
              wayland
            ];

            postInstall = ''
              id=app.glosser.desktop
              install -Dm644 "packaging/linux/$id.desktop" "$out/share/applications/$id.desktop"
              install -Dm644 packaging/AppIcon.svg "$out/share/icons/hicolor/scalable/apps/$id.svg"
              desktop-file-validate "$out/share/applications/$id.desktop"
              wrapProgram "$out/bin/glosser" \
                --prefix LD_LIBRARY_PATH : "${runtimeLibraryPath}" \
                --prefix PATH : "${lib.makeBinPath [ pkgs.xdg-utils ]}"
            '';

            passthru = { inherit runtimeLibraryPath; };
            meta = {
              inherit (manifest) description;
              mainProgram = "glosser";
              platforms = lib.platforms.linux;
              license = lib.licenses.mit;
            };
          };
        in
        {
          inherit glosser;
          default = glosser;
        }
      );

      checks = forEachSystem (system: {
        inherit (self.packages.${system}) glosser;
      });

      devShells = forEachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          inherit (self.packages.${system}) glosser;
        in
        {
          default = pkgs.mkShell {
            inputsFrom = [ glosser ];
            packages = with pkgs; [
              gnumake
              rustfmt
              clippy
              procps
              xdg-utils
            ];
            LD_LIBRARY_PATH = glosser.runtimeLibraryPath;
          };
        }
      );
    };
}
