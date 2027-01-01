# Unity and C#

Create a desktop project in **Unity 6.7 LTS** (`6000.7`). We use **Unity 2022.3 LTS** for backward compatibility. The `unity` field in `sdk/unity/package.json` keeps that minimum. Use separate projects for the two editors so opening the new version cannot upgrade the older project.

Play Twelve Sparks against Godot on the same computer. The **Sparks** sample takes the second seat, sends moves and checks the final state with the server.

The SDK supports public and player RPCs on `127.0.0.1`. It keeps the access token in memory. Use disposable accounts. HTTPS, WebSocket rooms and Arena races are not yet available in Unity.

## Install the package

1. Find the [GitHub release](https://github.com/10kkyvl/keldryon/releases) matching your server. If `SHA256SUMS` lists `keldryon-unity.tgz`, download it outside `Assets` and [verify the SHA-256 digest](packages.md). Keep the archive on disk.
2. Open Unity **Package Manager**, click **+** and choose **Install package from tarball** (**Add package from tarball** in 2022.3). Select the archive without unpacking it. Check that `dev.keldryon.client` has the release version without the leading `v`. Unity resolves `com.unity.nuget.newtonsoft-json` 3.2.1.
3. Under **Samples**, import **Sparks**. Save any local sample edits before importing again.

**The v0.4.0 release predates the Unity archive.** For that release, install from disk in Package Manager and select `sdk/unity/package.json` in the tagged checkout. That manifest reads `0.1.0-preview.1`. For development on `main`, select the same file in your working copy and build the server from that copy. Install only one copy of the package.

## Read a match

In `Sparks.cs`, `PublicClient.AuthRegisterAsync` creates a temporary player. Pass the returned token to `PlayerClient`. Once both players are ready, read the match by ID. Pass the scene's cancellation token as `lifetime`.

```csharp
var player = new PlayerClient(port, account.Token);
var game = await player.MatchGetAsync(new MatchGetInput(id), lifetime);
```

The following checks require a Keldryon checkout. The compiler checks and shared generation commands refer to the current branch.

## Run the C# checks

From the repository root, use Python 3.11+, .NET SDK 10 with its bundled Newtonsoft.Json, [PostgreSQL 16 tools](clients.md) and Godot 4.8. Set `GODOT_BIN` to the Godot executable.

```sh
cargo build --locked
python3 -B tools/unity.py --engine "$GODOT_BIN"
```

Expect `.NET + Godot OK`. Both players read version 6 and the second player's win. The script verifies one reward in PostgreSQL. In a separate game it cancels a C# call after the server commits a move, then checks one RPC and one version change. The temporary database is removed on exit. Use `python3 -B tools/unity.py --types` for offline C# fixtures and a simulated delayed response alone. Neither command runs the Unity Editor.

## Play in Unity

1. Check that Unity Hub shows an active license. Add `SparksScene` to an active object in an empty scene and keep port 8031 free.
2. After building the server, run `python3 -B tools/unity.py --scene --engine "$GODOT_BIN"`. When the terminal says `Godot queued`, enter Play mode within 60 seconds. Look for `Sparks v6 won` in Unity and a successful database check in the terminal. For a player build, save the scene, include it in the desktop build and launch it on the same machine at that prompt. Restart the drill for each attempt.
3. To check cancellation, repeat the drill and unload the scene while an RPC is pending. The object must receive no late update or exception. Stopping early interrupts the game, so the peer will time out. The scene captures `destroyCancellationToken` before the first await and checks cancellation before changing the object. A cancelled write can still commit. On return, read `match.get` using the saved match ID before deciding on another move.

## Check both Unity versions on macOS

From the repository root, set `UNITY_APP` to the 6.7 `Unity.app` bundle and `UNITY_COMPAT_APP` to the 2022.3 bundle. Set `UNITY_JSON` to the unpacked `com.unity.nuget.newtonsoft-json` 3.2.1 directory containing `package.json` and `Runtime/`. Look under `Library/PackageCache/` in the project that imported Sparks.

```sh
python3 -B tools/unity.py --compile "$UNITY_APP" --compat "$UNITY_COMPAT_APP" --newtonsoft "$UNITY_JSON"
```

With only 6.7 installed, omit `--compat "$UNITY_COMPAT_APP"`. Expect `Editor references OK` and `Player references OK` for each version. The bundled compiler may report `CS1701` because Newtonsoft.Json targets .NET Standard 2.0 and Unity supplies 2.1. Check runtime behavior separately by playing the match in Play mode and in a desktop build on each version.

## Update or roll back

Change the package and server together. To roll back, select the previous release archive or matching source checkout and reimport the sample. After editing `api/*.json` run `python3 -B sdk/generate.py`, then `python3 -B sdk/generate.py --check` and repeat the checks. The generator owns `Runtime/Operations.cs`.
