{
  pkgs ? import <nixpkgs> { },
}:
let
  inherit (pkgs) lib;
  manifest = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package;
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
in
pkgs.rustPlatform.buildRustPackage {
  pname = manifest.name;
  inherit (manifest) version;

  # Never send local credentials or the Cargo build directory to the Nix store.
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./build.rs
      ./src
      ./tests
      ./assets/logos
      ./packaging/AppIcon.svg
      ./packaging/linux/app.glosser.desktop.desktop
    ];
  };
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
}
