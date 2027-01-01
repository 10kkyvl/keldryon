# Install an SDK from GitHub

Choose the [Keldryon release](https://github.com/10kkyvl/keldryon/releases) matching your server. This guide targets `vX.Y.Z`. In the source Markdown, substitute your tag for `vX.Y.Z` and use the exact Lua filename from the release.

**Check for `SHA256SUMS` first.** It appears after all packages in that release pass installation checks. If the tag or this file is missing, use the [checkout examples](clients.md) until the release is ready. Run just the section for your game. None of the packages starts a server. Use a trusted local server with synthetic data.

## TypeScript

From your Node 26 project, install the ESM package with its type declarations.

```sh
npm install https://github.com/10kkyvl/keldryon/releases/download/vX.Y.Z/keldryon-sdk.tgz
```

```ts
import { publicClient } from "@keldryon/sdk";
import { openGuest } from "@keldryon/sdk/guest";
```

The [TypeScript examples](sdk.md) use relative paths inside the repository. In your game use the package imports above. Keep the lockfile.

## Go

From a Go 1.26 project with a `go.mod`, run

```sh
go get github.com/10kkyvl/keldryon/sdk/go@vX.Y.Z
```

Import `github.com/10kkyvl/keldryon/sdk/go` as in the [Go example](go.md). Remove any local replacement for this module before checking the installed version. The tag in Git is `sdk/go/vX.Y.Z`.

## Rust

From a Cargo project using a toolchain that supports the 2024 edition, run

```sh
cargo add keldryon-sdk --git https://github.com/10kkyvl/keldryon.git --tag vX.Y.Z
```

Run `cargo check`. The [Rust example](rust.md) imports `keldryon_sdk`. The client makes blocking calls. For a local source dependency, unpack `keldryon-rust.zip`. The corresponding Go source is in `keldryon-go.zip`.

## Lua

Use Lua 5.4 with LuaRocks for the same interpreter. Building native dependencies may need a C compiler, Lua headers and OpenSSL headers.

```sh
luarocks --lua-version=5.4 install https://github.com/10kkyvl/keldryon/releases/download/vX.Y.Z/keldryon-X.Y.Z-1.src.rock
```

Run `lua -e 'require("keldryon")'` with Lua 5.4. A successful import prints nothing. If a module is missing, check [the Lua search paths](lua.md). LuaRocks uses a dot before a prerelease suffix in the filename.

## Godot

Download `keldryon-godot.zip` from the release. Unpack it beside `project.godot`. Alternatively, add the following dependency to your project's `addons.json` for [GodotEnv](https://github.com/chickensoft-games/GodotEnv). Preserve your other add-ons.

```json
{
  "addons": {
    "keldryon": {
      "url": "https://github.com/10kkyvl/keldryon.git",
      "checkout": "vX.Y.Z",
      "subfolder": "addons/keldryon"
    }
  }
}
```

```sh
godotenv addons install
```

With either method, load the client in a script on Godot 4.8 or 4.7.2.

```gdscript
const Client = preload("res://addons/keldryon/operations.gd")
```

Godot provides `preload()`. The SDK ships `operations.gd` next to `client.gd`. You do not need to create either file.

Start with [two local players](godot.md). The add-on needs no editor plugin.

## Unity

For local C# RPCs, install `keldryon-unity.tgz` through Unity Package Manager. The `v0.4.0` release provides Unity only in source form. The [Unity guide](unity.md) covers both installation paths and the match against Godot.

## Verify or roll back

Compare the SHA-256 of each downloaded file with the matching row in `SHA256SUMS`. For example, on macOS run `shasum -a 256 keldryon-godot.zip`. On Linux use `sha256sum keldryon-godot.zip`. Stop if the hashes differ.

Use `docs-en.md` and `skills-en.zip` from that same release for the matching guides and [AI skills](skills.md). For a rollback, restore the previous tag, dependency locks and add-on together. Check [server compatibility](compatibility.md) before switching versions.
