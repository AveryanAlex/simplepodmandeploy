{
  self,
  nixpkgs,
  system,
}:

let
  lib = nixpkgs.lib;
  pkgs = nixpkgs.legacyPackages.${system};

  assertionType = lib.types.submodule {
    options = {
      assertion = lib.mkOption { type = lib.types.bool; };
      message = lib.mkOption { type = lib.types.str; };
    };
  };

  baseModule = {
    options = {
      assertions = lib.mkOption {
        type = lib.types.listOf assertionType;
        default = [ ];
      };
      environment.systemPackages = lib.mkOption {
        type = lib.types.listOf lib.types.package;
        default = [ ];
      };
      systemd.services = lib.mkOption {
        type = lib.types.attrsOf lib.types.anything;
        default = { };
      };
      systemd.timers = lib.mkOption {
        type = lib.types.attrsOf lib.types.anything;
        default = { };
      };
      virtualisation.podman.package = lib.mkOption {
        type = lib.types.package;
        default = pkgs.podman;
      };
    };
  };

  evaluateWith =
    {
      podmanPackage ? pkgs.podman,
      reploy ? { },
    }:
    (lib.evalModules {
      specialArgs = { inherit pkgs; };
      modules = [
        baseModule
        self.nixosModules.default
        {
          services.reploy = {
            enable = true;
            package = self.packages.${system}.reploy;
          }
          // reploy;
          virtualisation.podman.package = podmanPackage;
        }
      ];
    }).config;

  evaluate = reploy: evaluateWith { inherit reploy; };

  configuredPodman = pkgs.writeShellScriptBin "podman" "exit 0";
  podmanWithConfiguredPackage = evaluateWith {
    podmanPackage = configuredPodman;
    reploy.enableHttp = false;
  };
  dockerComposeWithConfiguredPodman = evaluateWith {
    podmanPackage = configuredPodman;
    reploy = {
      backend = "docker-compose";
      enableHttp = false;
    };
  };

  socketOnly = evaluate {
    enableHttp = false;
    trigger.enable = true;
    extraEnvironment.REGISTRY_AUTH_FILE = "/run/secrets/podman/auth.json";
  };
  socketWithJwtFile = evaluate {
    enableHttp = false;
    jwtSecretFile = "/run/secrets/reploy-jwt-secret";
  };
  socketWithEnvironmentFile = evaluate {
    enableHttp = false;
    environmentFile = "/run/secrets/reploy.env";
  };
  httpWithoutSecret = evaluate { };
  httpWithSecret = evaluate {
    jwtSecretFile = "/run/secrets/reploy-jwt-secret";
  };
  httpWithInsecureInlineSecret = evaluate {
    extraEnvironment.REPLOY_JWT_SECRET = "not-allowed";
  };
  triggerWithoutSocket = evaluate {
    enableSocket = false;
    jwtSecretFile = "/run/secrets/reploy-jwt-secret";
    trigger.enable = true;
  };

  triggerService = socketOnly.systemd.services.reploy-trigger;
  serverService = socketOnly.systemd.services.reploy;

  assertionFor =
    needle: assertions:
    lib.findFirst (
      item: lib.hasInfix needle item.message
    ) (throw "missing Reploy assertion containing ${builtins.toJSON needle}") assertions;
in

assert lib.all (item: item.assertion) socketOnly.assertions;
assert !(assertionFor "HTTP requires" httpWithoutSecret.assertions).assertion;
assert lib.all (item: item.assertion) httpWithSecret.assertions;
assert !(assertionFor "must not contain" httpWithInsecureInlineSecret.assertions).assertion;
assert !(assertionFor "trigger requires" triggerWithoutSocket.assertions).assertion;
assert triggerService.requires == [ "reploy.service" ];
assert triggerService.after == [ "reploy.service" ];
assert lib.hasInfix "trigger --mode socket" triggerService.script;
assert !lib.hasInfix "--mode auto" triggerService.script;
assert serverService.serviceConfig.UMask == "0077";
assert !lib.hasInfix "REPLOY_JWT_SECRET" serverService.script;
assert !lib.hasInfix "REPLOY_JWT_SECRET" socketWithJwtFile.systemd.services.reploy.script;
assert serverService.environment.REGISTRY_AUTH_FILE == "/run/secrets/podman/auth.json";
assert
  socketWithEnvironmentFile.systemd.services.reploy.serviceConfig.EnvironmentFile
  == "/run/secrets/reploy.env";
assert
  podmanWithConfiguredPackage.systemd.services.reploy.path == [
    pkgs.systemd
    configuredPodman
  ];
assert
  dockerComposeWithConfiguredPodman.systemd.services.reploy.path == [
    pkgs.systemd
    pkgs.docker
  ];
assert
  dockerComposeWithConfiguredPodman.systemd.services.reploy.after == [
    "network-online.target"
    "docker.service"
  ];
assert
  dockerComposeWithConfiguredPodman.systemd.services.reploy.wants == [
    "network-online.target"
    "docker.service"
  ];

pkgs.runCommand "reploy-module-test" { } ''
  touch "$out"
''
