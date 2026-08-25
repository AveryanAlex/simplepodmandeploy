{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.services.reploy;

  inherit (lib)
    concatMapStringsSep
    concatStringsSep
    escapeShellArg
    literalExpression
    mkEnableOption
    mkIf
    mkOption
    optional
    optionalAttrs
    optionalString
    types
    ;

  serveArgs = concatStringsSep " " (
    [
      "serve"
      "--backend ${escapeShellArg cfg.backend}"
      "--docker-compose-policy ${escapeShellArg cfg.dockerComposePolicy}"
      "--http-addr ${escapeShellArg cfg.httpAddr}"
      "--socket-path ${escapeShellArg cfg.socketPath}"
    ]
    ++ optional (!cfg.enableHttp) "--disable-http"
    ++ optional (!cfg.enableSocket) "--disable-socket"
  );

  triggerImageArgs = concatMapStringsSep " " (
    image: "--image ${escapeShellArg image}"
  ) cfg.trigger.images;

  jwtSecretConfigured = cfg.jwtSecretFile != null || cfg.environmentFile != null;

  exportJwtSecret = optionalString (cfg.enableHttp && cfg.jwtSecretFile != null) ''
    export REPLOY_JWT_SECRET="$(<${escapeShellArg (toString cfg.jwtSecretFile)})"
  '';
in
{
  options.services.reploy = {
    enable = mkEnableOption "Reploy container webhook deployer";

    package = mkOption {
      type = types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.reploy;
      defaultText = literalExpression "reploy.packages.${pkgs.stdenv.hostPlatform.system}.reploy";
      description = "Package providing the reploy binary.";
    };

    backend = mkOption {
      type = types.enum [
        "podman"
        "docker-compose"
      ];
      default = "podman";
      description = "Container deployment backend used by Reploy.";
    };

    dockerComposePolicy = mkOption {
      type = types.enum [
        "opt-in"
        "opt-out"
      ];
      default = "opt-in";
      description = ''
        Docker Compose service selection policy. In opt-in mode, services require
        io.reploy.autoupdate=registry. In opt-out mode, all Compose services are
        eligible except those with io.reploy.autoupdate=off.
      '';
    };

    httpAddr = mkOption {
      type = types.str;
      default = "127.0.0.1:8080";
      description = "HTTP bind address for JWT-protected webhook requests.";
    };

    socketPath = mkOption {
      type = types.str;
      default = "/run/reploy.sock";
      description = "Unix socket path for trusted local trigger requests.";
    };

    enableHttp = mkOption {
      type = types.bool;
      default = true;
      description = "Whether to enable the HTTP webhook listener.";
    };

    enableSocket = mkOption {
      type = types.bool;
      default = true;
      description = "Whether to enable the local Unix socket listener.";
    };

    jwtSecretFile = mkOption {
      type = types.nullOr types.path;
      default = null;
      example = "/run/secrets/reploy-jwt-secret";
      description = ''
        Runtime file containing the JWT signing secret used by the HTTP listener.
        The file path is referenced by the systemd unit, and the file contents are
        exported as REPLOY_JWT_SECRET immediately before starting the service.
        This is not required when enableHttp is false.
      '';
    };

    environmentFile = mkOption {
      type = types.nullOr types.path;
      default = null;
      example = "/etc/reploy.env";
      description = ''
        Optional systemd EnvironmentFile applied to the Reploy server. It may
        provide REPLOY_JWT_SECRET for HTTP compatibility and registry settings
        such as REGISTRY_AUTH_FILE for all server-side Podman pulls. Prefer
        jwtSecretFile for JWT secrets managed by NixOS secret managers.
      '';
    };

    extraEnvironment = mkOption {
      type = types.attrsOf types.str;
      default = { };
      example = literalExpression ''{ RUST_LOG = "info"; }'';
      description = "Additional non-secret environment variables for the service.";
    };

    trigger = {
      enable = mkEnableOption "a periodic Reploy trigger timer";

      images = mkOption {
        type = types.listOf types.str;
        default = [ "*" ];
        description = "Image patterns passed to `reploy trigger --image`.";
      };

      dates = mkOption {
        type = types.str;
        default = "04:00";
        example = "weekly";
        description = ''
          Calendar expression for the trigger timer. This is passed to systemd's
          OnCalendar setting and uses the same format as nix.gc.dates.
        '';
      };

      randomizedDelaySec = mkOption {
        type = types.str;
        default = "0";
        description = "Maximum randomized delay added to each scheduled trigger run.";
      };

      persistent = mkOption {
        type = types.bool;
        default = true;
        description = "Whether missed timer runs should be triggered after boot.";
      };
    };
  };

  config = mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.enableHttp || cfg.enableSocket;
        message = "services.reploy requires at least one listener: enableHttp or enableSocket.";
      }
      {
        assertion = !cfg.enableHttp || jwtSecretConfigured;
        message = "services.reploy HTTP requires REPLOY_JWT_SECRET via jwtSecretFile or environmentFile.";
      }
      {
        assertion = !(cfg.extraEnvironment ? REPLOY_JWT_SECRET);
        message = "services.reploy.extraEnvironment must not contain REPLOY_JWT_SECRET because Nix store data is not secret; use jwtSecretFile or environmentFile.";
      }
      {
        assertion = !cfg.trigger.enable || cfg.trigger.images != [ ];
        message = "services.reploy.trigger.images must contain at least one image pattern.";
      }
      {
        assertion = !cfg.trigger.enable || cfg.enableSocket;
        message = "services.reploy.trigger requires services.reploy.enableSocket because timer triggers use socket mode.";
      }
    ];

    environment.systemPackages = [ cfg.package ];

    systemd.services.reploy = {
      description = "Reploy container webhook deployer";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ] ++ optional (cfg.backend == "docker-compose") "docker.service";
      wants = [ "network-online.target" ] ++ optional (cfg.backend == "docker-compose") "docker.service";

      path = [
        pkgs.systemd
      ]
      ++ optional (cfg.backend == "podman") config.virtualisation.podman.package
      ++ optional (cfg.backend == "docker-compose") pkgs.docker;

      environment = {
        REPLOY_BACKEND = cfg.backend;
        REPLOY_DOCKER_COMPOSE_POLICY = cfg.dockerComposePolicy;
        REPLOY_HTTP_ADDR = cfg.httpAddr;
        REPLOY_SOCKET_PATH = cfg.socketPath;
      }
      // cfg.extraEnvironment;

      script = ''
        ${exportJwtSecret}
        exec ${lib.getExe cfg.package} ${serveArgs}
      '';

      serviceConfig = {
        Type = "simple";
        Restart = "on-failure";
        RestartSec = "5s";
        UMask = "0077";
      }
      // optionalAttrs (cfg.environmentFile != null) {
        EnvironmentFile = cfg.environmentFile;
      };
    };

    systemd.services.reploy-trigger = mkIf cfg.trigger.enable {
      description = "Trigger a Reploy update";
      requires = [ "reploy.service" ];
      after = [ "reploy.service" ];

      serviceConfig.Type = "oneshot";

      script = ''
        exec ${lib.getExe cfg.package} trigger --mode socket --socket-path ${escapeShellArg cfg.socketPath} ${triggerImageArgs}
      '';
    };

    systemd.timers.reploy-trigger = mkIf cfg.trigger.enable {
      description = "Periodic Reploy update";
      wantedBy = [ "timers.target" ];
      timerConfig = {
        OnCalendar = cfg.trigger.dates;
        RandomizedDelaySec = cfg.trigger.randomizedDelaySec;
        Persistent = cfg.trigger.persistent;
      };
    };
  };
}
