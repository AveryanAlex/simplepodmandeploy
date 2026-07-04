# simplepodmandeploy

`simplepodmandeploy` is a small root-owned Podman deployer. It accepts JWT-protected HTTP webhooks or trusted local Unix socket requests, finds running Podman containers marked with `io.containers.autoupdate=registry`, pulls matching images, and restarts affected systemd units in one batch.

It is designed for the case where `podman auto-update` is close but not enough: you want webhook-triggered updates, request-scoped image patterns, merged concurrent requests, and one systemd restart operation after all relevant pulls complete.

## Requirements

- Linux with systemd
- Root-owned Podman containers
- Containers generated/started by systemd so `PODMAN_SYSTEMD_UNIT=<unit>.service` is present in container environment
- Containers opt in with the podman auto-update label:

```bash
--label io.containers.autoupdate=registry
```

## Commands

```bash
simplepodmandeploy serve
simplepodmandeploy trigger --image 'ghcr.io/averyanalex/*'
simplepodmandeploy token --image 'ghcr.io/averyanalex/*' --expires-in 365d
```

## Environment

```bash
SPD_JWT_SECRET='replace-with-a-long-random-secret'
SPD_HTTP_ADDR='127.0.0.1:8080'
SPD_SOCKET_PATH='/run/simplepodmandeploy.sock'
```

`SPD_JWT_SECRET` is required by `serve` and `token`.

## Issue a webhook token

Tokens default to one year when `--expires-in` is omitted.

```bash
export SPD_JWT_SECRET='replace-with-a-long-random-secret'
simplepodmandeploy token --image 'ghcr.io/averyanalex/*'
```

The token claim contains allowed image patterns. A webhook request is accepted only when every requested image pattern is allowed by the token.

## Run the server

```bash
sudo SPD_JWT_SECRET='replace-with-a-long-random-secret' simplepodmandeploy serve \
  --http-addr 0.0.0.0:8080 \
  --socket-path /run/simplepodmandeploy.sock
```

## Trigger by webhook

```bash
curl -X POST 'http://127.0.0.1:8080/deploy' \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"images":["ghcr.io/averyanalex/*"]}'
```

## Trigger locally

The local trigger first tries the Unix socket so manual runs and systemd timers merge with an already-running server. If the socket is unavailable, `--mode auto` falls back to direct standalone execution.

```bash
sudo simplepodmandeploy trigger --image 'ghcr.io/averyanalex/*'
sudo simplepodmandeploy trigger --mode socket --image 'ghcr.io/averyanalex/*'
sudo simplepodmandeploy trigger --mode direct --image 'ghcr.io/averyanalex/*'
```

Use `--no-wait` with socket mode to enqueue and return immediately:

```bash
sudo simplepodmandeploy trigger --no-wait --image 'ghcr.io/averyanalex/*'
```

## Merge behavior

Only one deploy worker runs at a time. If a request arrives while another request is processing, it is queued and merged into the next deploy cycle. Requests that arrive before the restart phase are pulled before the final restart, avoiding repeated systemd restarts for closely spaced image updates.

## Restart policy

`simplepodmandeploy` restarts only systemd units whose matching image pull reports a new image. If `podman pull` reports the image is already current, the unit is not restarted.

## systemd examples

Example units are in `contrib/`:

- `simplepodmandeploy.service` runs the webhook/socket server.
- `simplepodmandeploy-trigger.service` triggers an update through the local socket.
- `simplepodmandeploy.timer` runs the trigger service periodically.

## Nix

Build or run the package from the flake:

```bash
nix build .#simplepodmandeploy
nix run .# -- --help
```

The flake also exports a NixOS module:

```nix
{
  inputs.simplepodmandeploy.url = "github:AveryanAlex/simplepodmandeploy";

  outputs = { nixpkgs, simplepodmandeploy, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        simplepodmandeploy.nixosModules.default
        ({ ... }: {
          services.simplepodmandeploy = {
            enable = true;
            jwtSecretFile = "/run/secrets/simplepodmandeploy-jwt-secret";
            httpAddr = "127.0.0.1:8080";
            socketPath = "/run/simplepodmandeploy.sock";

            trigger = {
              enable = true;
              images = [ "*" ];

              # Same systemd calendar syntax used by nix.gc.dates.
              # This runs every day at 04:00.
              dates = "04:00";
              persistent = true;
            };
          };
        })
      ];
    };
  };
}
```

`jwtSecretFile` should point at a runtime secret file managed outside the Nix
store, for example by `sops-nix` or another NixOS secret manager. The module runs
the server as root and adds `podman` and `systemctl` to the service `PATH`, which
matches the app's requirement to manage root-owned Podman containers and restart
their systemd units.

The trigger timer uses systemd calendar expressions, matching the format of
`nix.gc.dates`. For example, `dates = "04:00";` runs every day at 04:00,
`dates = "weekly";` runs weekly, and `dates = "*-*-* 04:00:00";` is the
explicit calendar form for every day at 04:00.
