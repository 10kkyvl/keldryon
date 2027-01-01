---
name: keldryon-unity
description: Install the Keldryon C# SDK with Unity Package Manager and check a local Sparks match against Godot.
license: Apache-2.0
---

# Play a Unity match against Godot

Use the [Unity guide](https://10kkyvl.github.io/keldryon/docs/unity/) and the server from the same Keldryon checkout. Limit the client to public and player RPCs on loopback. Use synthetic accounts and temporary PostgreSQL 16. Never log tokens or import privileged credentials into the game.

1. Check the [GitHub release](https://github.com/10kkyvl/keldryon/releases) for `vX.Y.Z`. If `SHA256SUMS` lists `keldryon-unity.tgz`, compare its SHA-256 digest before installing the tarball in Unity Package Manager. Stop on mismatch. Verify `dev.keldryon.client` and the matching version. For v0.4.0 or a source build select `sdk/unity/package.json` from disk. Let Unity resolve the JSON dependency.
2. In a current checkout run `python3 -B sdk/generate.py --check` and `cargo build --locked`. Use .NET SDK 10 and Godot 4.8 for `python3 -B tools/unity.py --engine godot`. Check the final match version, one reward and a cancelled move that committed once. This exercises C# outside Unity.
3. Use separate projects in Unity 6.7 LTS and 2022.3 LTS. Import Sparks, attach `SparksScene` and keep port 8031 free. Run `python3 -B tools/unity.py --scene --engine godot`. Enter Play mode when Godot queues. Expect `Sparks v6 won` and a successful database check. Repeat with a desktop build and a new server run.
4. Unload the scene during a pending move in a separate game. Check for late callbacks, errors and duplicate writes. Read the match before retrying when the result is unknown.

Report the package source, editor versions and outcomes separately for .NET, Play mode and the desktop build. State which checks could not run.
