{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.services.simplepodmandeploy;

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
      "--http-addr ${escapeShellArg cfg.httpAddr}"
      "--socket-path ${escapeShellArg cfg.socketPath}"
    ]
    ++ optional (!cfg.enableHttp) "--disable-http"
    ++ optional (!cfg.enableSocket) "--disable-socket"
  );

  triggerImageArgs = concatMapStringsSep " " (
    image: "--image ${escapeShellArg image}"
  ) cfg.trigger.images;

  exportJwtSecret = optionalString (cfg.jwtSecretFile != null) ''
    export SPD_JWT_SECRET="$(<${escapeShellArg (toString cfg.jwtSecretFile)})"
  '';
in
{
  options.services.simplepodmandeploy = {
    enable = mkEnableOption "simplepodmandeploy, a root-owned Podman webhook deployer";

    package = mkOption {
      type = types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.simplepodmandeploy;
      defaultText = literalExpression "simplepodmandeploy.packages.${pkgs.stdenv.hostPlatform.system}.simplepodmandeploy";
      description = "Package providing the simplepodmandeploy binary.";
    };

    httpAddr = mkOption {
      type = types.str;
      default = "127.0.0.1:8080";
      description = "HTTP bind address for JWT-protected webhook requests.";
    };

    socketPath = mkOption {
      type = types.str;
      default = "/run/simplepodmandeploy.sock";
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
      example = "/run/secrets/simplepodmandeploy-jwt-secret";
      description = ''
        Runtime file containing the JWT signing secret. The file path is referenced
        by the systemd unit, and the file contents are exported as SPD_JWT_SECRET
        immediately before starting the service.
      '';
    };

    environmentFile = mkOption {
      type = types.nullOr types.path;
      default = null;
      example = "/etc/simplepodmandeploy.env";
      description = ''
        Optional systemd EnvironmentFile. Use this for compatibility with the
        upstream example environment file; prefer jwtSecretFile for secrets
        managed by NixOS secret managers.
      '';
    };

    extraEnvironment = mkOption {
      type = types.attrsOf types.str;
      default = { };
      example = literalExpression ''{ RUST_LOG = "info"; }'';
      description = "Additional non-secret environment variables for the service.";
    };

    trigger = {
      enable = mkEnableOption "a periodic simplepodmandeploy trigger timer";

      images = mkOption {
        type = types.listOf types.str;
        default = [ "*" ];
        description = "Image patterns passed to `simplepodmandeploy trigger --image`.";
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
        message = "services.simplepodmandeploy requires at least one listener: enableHttp or enableSocket.";
      }
      {
        assertion = cfg.jwtSecretFile != null || cfg.environmentFile != null;
        message = "services.simplepodmandeploy requires jwtSecretFile or environmentFile containing SPD_JWT_SECRET.";
      }
      {
        assertion = !cfg.trigger.enable || cfg.trigger.images != [ ];
        message = "services.simplepodmandeploy.trigger.images must contain at least one image pattern.";
      }
    ];

    environment.systemPackages = [ cfg.package ];

    systemd.services.simplepodmandeploy = {
      description = "Simple Podman webhook deployer";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ];
      wants = [ "network-online.target" ];

      path = [
        pkgs.podman
        pkgs.systemd
      ];

      environment = {
        SPD_HTTP_ADDR = cfg.httpAddr;
        SPD_SOCKET_PATH = cfg.socketPath;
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
      }
      // optionalAttrs (cfg.environmentFile != null) {
        EnvironmentFile = cfg.environmentFile;
      };
    };

    systemd.services.simplepodmandeploy-trigger = mkIf cfg.trigger.enable {
      description = "Trigger Simple Podman deployer update";

      path = [
        pkgs.podman
        pkgs.systemd
      ];

      serviceConfig.Type = "oneshot";

      script = ''
        exec ${lib.getExe cfg.package} trigger --mode auto --socket-path ${escapeShellArg cfg.socketPath} ${triggerImageArgs}
      '';
    };

    systemd.timers.simplepodmandeploy-trigger = mkIf cfg.trigger.enable {
      description = "Periodic Simple Podman deployer update";
      wantedBy = [ "timers.target" ];
      timerConfig = {
        OnCalendar = cfg.trigger.dates;
        RandomizedDelaySec = cfg.trigger.randomizedDelaySec;
        Persistent = cfg.trigger.persistent;
      };
    };
  };
}
