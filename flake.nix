{
  description = "CrabbyFiles — cross-platform file explorer in pure Rust with its own UI engine";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      pkgsFor = system: nixpkgs.legacyPackages.${system};
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          crabbyfiles = pkgs.callPackage ./packaging/nix/package.nix { };
        in
        {
          inherit crabbyfiles;
          default = crabbyfiles;
        }
      );

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/crabbyfiles";
          meta.description = "Run CrabbyFiles";
        };
      });

      checks = forAllSystems (system: {
        crabbyfiles = self.packages.${system}.crabbyfiles;
      });

      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              pkg-config
              libx11
            ];
          };
        }
      );
    };
}
