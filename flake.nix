{
  description = "Webhook and CLI deployer for Podman/systemd and Docker Compose workloads";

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
          reploy = pkgs.rustPlatform.buildRustPackage {
            pname = "reploy";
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
              description = "Webhook and CLI deployer for Podman/systemd and Docker Compose workloads";
              homepage = "https://github.com/AveryanAlex/reploy";
              mainProgram = "reploy";
              platforms = lib.platforms.linux;
            };
          };
        in
        {
          inherit reploy;
          default = reploy;
        }
      );

      apps = forAllSystems (system: {
        reploy = {
          type = "app";
          program = lib.getExe self.packages.${system}.reploy;
          meta.description = "Run reploy";
        };
        default = self.apps.${system}.reploy;
      });

      checks = forAllSystems (system: {
        inherit (self.packages.${system}) reploy;
        module = import ./nix/module-test.nix {
          inherit self nixpkgs system;
        };
        default = self.packages.${system}.reploy;
      });

      overlays.default = final: prev: {
        reploy = self.packages.${prev.stdenv.hostPlatform.system}.reploy;
      };

      nixosModules.reploy = import ./nix/module.nix { inherit self; };
      nixosModules.default = self.nixosModules.reploy;
    };
}
