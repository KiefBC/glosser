{
  pkgs ? import <nixpkgs> { },
}:
let
  glosser = import ./default.nix { inherit pkgs; };
in
pkgs.mkShell {
  inputsFrom = [ glosser ];
  packages = with pkgs; [
    gnumake
    rustfmt
    clippy
    procps
    xdg-utils
  ];
  LD_LIBRARY_PATH = glosser.runtimeLibraryPath;
}
