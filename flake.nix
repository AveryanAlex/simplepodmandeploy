{
  description = "Webhook and CLI deployer for root-owned Podman containers";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      lib = nixpkgs.lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = lib.genAttrs systems;
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          simplepodmandeploy = pkgs.rustPlatform.buildRustPackage {
            pname = "simplepodmandeploy";
            version = "0.1.0";

            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./src
                ./tests
              ];
            };

            cargoLock.lockFile = ./Cargo.lock;

            meta = {
              description = "Webhook and CLI deployer for root-owned Podman containers";
              homepage = "https://github.com/AveryanAlex/simplepodmandeploy";
              mainProgram = "simplepodmandeploy";
              platforms = lib.platforms.linux;
            };
          };
        in
        {
          inherit simplepodmandeploy;
          default = simplepodmandeploy;
        }
      );

      apps = forAllSystems (system: {
        simplepodmandeploy = {
          type = "app";
          program = lib.getExe self.packages.${system}.simplepodmandeploy;
          meta.description = "Run simplepodmandeploy";
        };
        default = self.apps.${system}.simplepodmandeploy;
      });

      checks = forAllSystems (system: {
        inherit (self.packages.${system}) simplepodmandeploy;
        default = self.packages.${system}.simplepodmandeploy;
      });

      overlays.default = final: prev: {
        simplepodmandeploy = self.packages.${prev.stdenv.hostPlatform.system}.simplepodmandeploy;
      };

      nixosModules.simplepodmandeploy = import ./nix/module.nix { inherit self; };
      nixosModules.default = self.nixosModules.simplepodmandeploy;
    };
}
