# Reploy

`reploy` is a small root-owned Podman deployer. It accepts JWT-protected HTTP webhooks or trusted local Unix socket requests, finds running Podman containers marked with `io.containers.autoupdate=registry`, pulls matching images, and restarts affected systemd units in one batch.

It is designed for the case where `podman auto-update` is close but not enough: you want webhook-triggered updates, request-scoped image patterns, merged concurrent requests, and one systemd restart operation after all relevant pulls complete.

## Quick start with GitHub Actions

On the Reploy host, issue a token restricted to the image that the repository
may deploy:

```bash
export REPLOY_JWT_SECRET='your-server-secret'
reploy token --image 'ghcr.io/averyanalex/my-app:*'
```

Add `REPLOY_URL` and `REPLOY_TOKEN` as GitHub repository secrets. `REPLOY_URL`
must be the full deploy endpoint, for example
`https://reploy.example.com/deploy`. Then add this copy-paste-ready step after
the workflow pushes its container image:

```yaml
- name: Deploy with Reploy
  uses: AveryanAlex/reploy-action@v1
  with:
    url: ${{ secrets.REPLOY_URL }}
    token: ${{ secrets.REPLOY_TOKEN }}
    images: ghcr.io/averyanalex/my-app:${{ github.sha }}
```

The Action waits for deployment to complete and fails the workflow if Reploy
rejects the request or reports a deployment failure. See
[`reploy-action`](https://github.com/AveryanAlex/reploy-action) for multiple
images, timeout configuration, and outputs.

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
reploy serve
reploy trigger --image 'ghcr.io/averyanalex/*'
reploy token --image 'ghcr.io/averyanalex/*' --expires-in 365d
```

## Environment

```bash
REPLOY_JWT_SECRET='replace-with-a-long-random-secret'
REPLOY_HTTP_ADDR='127.0.0.1:8080'
REPLOY_SOCKET_PATH='/run/reploy.sock'
```

`REPLOY_JWT_SECRET` is required by `serve` and `token`.

## Issue a webhook token

Tokens default to one year when `--expires-in` is omitted.

```bash
export REPLOY_JWT_SECRET='replace-with-a-long-random-secret'
reploy token --image 'ghcr.io/averyanalex/*'
```

The token claim contains allowed image patterns. A webhook request is accepted only when every requested image pattern is allowed by the token.

## Run the server

```bash
sudo REPLOY_JWT_SECRET='replace-with-a-long-random-secret' reploy serve \
  --http-addr 0.0.0.0:8080 \
  --socket-path /run/reploy.sock
```

## Trigger by webhook

```bash
curl -X POST 'http://127.0.0.1:8080/deploy' \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"images":["ghcr.io/averyanalex/*"]}'
```

The endpoint returns HTTP 200 when deployment completes and HTTP 500 with a
structured deployment response when pulling images or restarting units fails.

## Trigger locally

The local trigger first tries the Unix socket so manual runs and systemd timers merge with an already-running server. If the socket is unavailable, `--mode auto` falls back to direct standalone execution.

```bash
sudo reploy trigger --image 'ghcr.io/averyanalex/*'
sudo reploy trigger --mode socket --image 'ghcr.io/averyanalex/*'
sudo reploy trigger --mode direct --image 'ghcr.io/averyanalex/*'
```

Use `--no-wait` with socket mode to enqueue and return immediately:

```bash
sudo reploy trigger --no-wait --image 'ghcr.io/averyanalex/*'
```

## Merge behavior

Only one deploy worker runs at a time. If a request arrives while another request is processing, it is queued and merged into the next deploy cycle. Requests that arrive before the restart phase are pulled before the final restart, avoiding repeated systemd restarts for closely spaced image updates.

## Restart policy

`reploy` restarts only systemd units whose matching image pull reports a new image. If `podman pull` reports the image is already current, the unit is not restarted.

## systemd examples

Example units are in `contrib/`:

- `reploy.service` runs the webhook/socket server.
- `reploy-trigger.service` triggers an update through the local socket.
- `reploy.timer` runs the trigger service periodically.

## Nix

Build or run the package from the flake:

```bash
nix build .#reploy
nix run .# -- --help
```

The flake also exports a NixOS module:

```nix
{
  inputs.reploy.url = "github:AveryanAlex/reploy";

  outputs = { nixpkgs, reploy, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        reploy.nixosModules.default
        ({ ... }: {
          services.reploy = {
            enable = true;
            jwtSecretFile = "/run/secrets/reploy-jwt-secret";
            httpAddr = "127.0.0.1:8080";
            socketPath = "/run/reploy.sock";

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
