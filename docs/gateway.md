# Connect players over HTTPS and WSS

Use one HTTPS origin for a game API, for example `https://play.example.org:8443`. Keep PostgreSQL, the console and each plain HTTP listener on the private side. A studio-controlled NGINX instance terminates TLS. The normal local server and numeric SDK ports still work without a proxy.

## Try it on an isolated network

Install the [development tools](../CONTRIBUTING.md), OpenSSL 3 and Docker. Use Node 26, Godot 4.8, Lua 5.4 with LuaSec 1.2 or later, Go and Rust with a C toolchain. Run in the checkout.

```sh
docker pull nginx:1.30.7-alpine
docker pull python:3.12-alpine
cargo build --locked
python3 -B tools/edge.py --engine godot
```

Replace `godot` with the path to your engine. The test creates its own CA, two API processes and a disposable PostgreSQL cluster. A client in a separate container signs in, saves a profile, opens a guest room and races through a second gateway. On Docker Desktop the client joins a private bridge. On Linux the disposable containers share host networking and use loopback.

The five SDK tests let the first worker's lease expire between ready checks. Each client signs in, reads its profile, creates a room and refuses both an invalid certificate and an unknown owner. A test proxy drops the second worker's reply after a real commit. Expect one write and a snapshot at version 1. The drill also checks certificate rotation and a single race award. To verify locally installed release archives, pass `--edge` to [the SDK packaging check](../CONTRIBUTING.md#release-sdks-on-github).

## Set up a studio gateway

1. Back up the database, migrate a copy to [schema 25](upgrade.md) and start Keldryon on `127.0.0.1:7350`. Keep that port accessible only to trusted processes. Use the same host for NGINX and Keldryon.
2. Put the certificate chain and private key for your game hostname in a private directory as `fullchain.pem` and `privkey.pem`. Give only the NGINX service access to the key. The game client receives the trust anchor when you run a private CA.
3. Render the configuration below into a dedicated directory owned by the service. Replace the bind address with the interface on your isolated test network. The PID path uses the listen port. Give the service permission to create that file in /run or choose a private writable directory. Review the generated routes on each API update.

```sh
python3 -B tools/gateway.py --bind 127.0.0.1 --listen 8443 --port 7350 \
  --certs /run/keldryon > "$PWD/game.conf"
nginx -t -c "$PWD/game.conf"
nginx -c "$PWD/game.conf"
```

Only the listed game POSTs and WebSocket upgrades at `/v1/ws`, `/v2/ws`, `/lobby` and `/arena` pass. Queries, other methods, diagnostics, the console, admin and server RPCs receive 404. The template disables access and error logs, caps bodies at 16 KiB, limits each source to 32 simultaneous connections and 60 requests/s with a burst of 32, and replaces the forwarding header. Set `KELDRYON_RATE_LIMITS=1` and `KELDRYON_TRUSTED_PROXY=127.0.0.1` only when that exact proxy is the sole path for clients. Keep [operator metrics](operations.md) private. Check any additional logging layers for sensitive fields.

Use a different origin for each [standalone worker](dispatch.md). Render with `--standalone --port PORT` for the assigned loopback port, a separate listen port and a distinct PID file. Only `GET /arena` passes. Prepare routing before issuing tickets. A studio dispatcher manages the worker lifetime and trusted address book.

Replace the certificate pair together. Validate with `nginx -t -c "$PWD/game.conf"`, then run `nginx -s reload -c "$PWD/game.conf"` and check the new serial over a fresh connection. Mount a certificate directory so replacements are visible. Keep the old pair until validation succeeds. To roll back, remove this origin from the game configuration, drain sessions, run `nginx -s quit -c "$PWD/game.conf"` and check the original loopback demo. Remove the trusted proxy setting before direct connections.

## Configure the clients

Use an origin without a path, query, credentials or fragment. The SDK derives WSS. Supply the node ID to origin map from a trusted studio configuration. Update it when a worker restarts. A server reply can select a key but cannot provide a new destination. Use a separate map of logical names from `arena.ticket` for standalone races.

| Client | Trusted origin | Versioned duel move |
| --- | --- | --- |
| TypeScript, Node 26 | Pass the HTTPS string to `publicClient`, `playerClient` or `openGuest`. For a private CA set `NODE_EXTRA_CA_CERTS` before startup. | `routedMove` |
| Go | `keldryon.NewHTTPS(origin, caPEM)`. Pass nil for system roots. | `RoutedMoveHTTPS` |
| Rust | `Https::new(origin, ca_pem)?`. Use `None` for Mozilla roots. | `routed_move_https` |
| Lua | `k.https(origin, ca_file)` with the path to a PEM bundle. | `k.routed_move_https` |
| Native Godot | `Client.https(origin, ca)` accepts an optional X509Certificate. | `await player.routed_move(...)` |

Select a language below for the complete drill. An unknown ID stops routing. On a lost reply the client reads `match.get`. A changed version proves that the game advanced. It cannot identify who made the move. For `outcome_unknown`, read the latest state and ask the player before another action. For [team games](team-game.md), read `team.get` before sending a new command. The SDK leaves TLS failures visible to the application. Keep the proxy, API and database close together and rehearse [worker loss](failover.md) before a pilot.
