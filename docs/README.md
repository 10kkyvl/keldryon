# Keldryon documentation

For C#, see [installing the Unity SDK and playing against Godot](unity.md).

For your own game, [install an SDK from GitHub](packages.md). To run the examples, use the checkout.

Start with [installation and your first room](install.md). Try the [three-client demo](install.md#build-and-play). It runs on loopback and shuts down after checking message delivery and room isolation. Use synthetic data. Remote tests require an isolated network and explicitly authorized hosts.

Use [the same save example](clients.md) in Lua, TypeScript, Go, Rust or Godot. Switch languages above the code on the website.

## Choose a starting point

| Goal | Run first | Next step |
| --- | --- | --- |
| Connect a client | [Guest tickets and WebSocket messages](protocol.md) | [TypeScript and Node](sdk.md) or [Godot scene](godot.md) |
| Run a real-time match | [Two-player race without a database](arena.md) | [Assign a dedicated server and record the result](dispatch.md) |
| Keep progress across restarts | [PostgreSQL setup and RPCs](api.md) | [Accounts, sign-in and sessions](auth.md), [profiles and saves](data.md) |
| Let players find each other | [Matchmaking and turn-based play](game.md) | [Private lobbies](lobby.md), [parties](party.md), [rewards and standings](economy.md) |
| Connect through a studio gateway | [HTTPS, WSS and routing in five SDKs](gateway.md) | [Test worker loss](failover.md) |
| Play with teams | [Finish a two-on-two match](team-game.md) | [Compile your own rules in Rust](custom-rules.md) |

## Build a client

Give a coding assistant a focused [Keldryon skill](skills.md) for setup, SDK integration or game servers.

- Choose a client for [Lua](lua.md), [Go](go.md), [Rust](rust.md), [TypeScript](sdk.md), [Godot](godot.md) or [Unity](unity.md).
- Connect [friends and groups](social.md) and handle [notification delivery](notifications.md).
- Check [v1 compatibility](compatibility.md) before changing a message or regenerating the SDKs.
- Use the [developer console](console.md) to inspect a game and manage staff access.

## Run and measure a game

- Review [architecture and limits](architecture.md) and [local Compose, backup and restore](operations.md).
- Configure [regional workers and draining](cluster.md), [capacity and spending limits](budget.md) and [isolation between games](projects.md).
- Measure [room delivery](benchmarks.md) and [match latency across two processes](multiload.md). These tests measure the local host.

## Update and recover

- Prepare [offline binary updates](releases.md) and [studio-controlled installation](byos.md). Rehearse [upgrades and rollback](upgrade.md).
- Test [match failover](failover.md) and [restoration on a fresh installation](recovery.md).

See the [changelog](../CHANGELOG.md), [security policy](../SECURITY.md), [privacy notice](../PRIVACY.md) and [contributor checks](../CONTRIBUTING.md).
