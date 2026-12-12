{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = with pkgs; [
    cargo
    cargo-audit
    rustc
    rustfmt
    clippy
    git
    actionlint
    shellcheck
    jq
    python3
  ];
}
