# Offline binary updates on a studio-owned host

Use [releases.py](../tools/releases.py) to select a local Keldryon build. The game starts directly from `current/keldryon` even if the control panel is off. The tool never fetches a build, starts a service on the configured game port, changes a database or runs a bundle-supplied install script. This procedure is for a native executable on a single trusted host. [Compose](operations.md) has its own image and volume lifecycle.

## Rehearse locally

Use Python 3.11+, a non-root Unix account, an executable scratch volume and the system OpenSSL or LibreSSL CLI at `/usr/bin/openssl`. Run from the project root.

```sh
cargo build --locked
python3 tools/releases.py --test
```

The drill creates disposable RSA keys and signs two version labels for copies of the same debug build. It tests real loopback probes, a foreign signer, modified files, unsafe permissions, overlapping installs, version replay, a broken executable and tampering before rollback. It simulates a privileged identity and a failed pointer replacement. The old binary must remain selected on failure. This does not test compatibility across different game builds or database schemas.

## Prepare an approved build

Trust the signer as much as the account running the game. Signing authorizes native code execution, including during the probe. Use a separate offline signing environment, a dedicated RSA key (2048–8192 bits) and a reviewed binary built for this host. Keep the private key off the node and out of the bundle. For a local build with remapped paths see [contributor checks](../CONTRIBUTING.md).

Choose a unique, increasing release number `X.Y.Z`. Each component has one to nine ASCII digits and no leading zeros except zero itself. This is an operator-assigned release label. Resolve it to the approved source, target, schema and build in your own release records. The tool does not read a version from the executable.

On the signing host, set `signing_key` to the private key file and `artifact` to the approved binary. Use a fresh directory outside the repository for each release. For example, prepare the first bundle as follows.

```sh
umask 077
version=1.0.0
bundle="$HOME/keldryon-$version"
mkdir "$bundle" &&
cp "$artifact" "$bundle/keldryon" &&
python3 - "$version" "$bundle" <<'PY'
import hashlib, pathlib, sys
folder = pathlib.Path(sys.argv[2])
digest = hashlib.sha256((folder / "keldryon").read_bytes()).hexdigest()
(folder / "manifest").write_bytes(f"keldryon {sys.argv[1]} {digest}\n".encode("ascii"))
PY
```

Only after success, sign that exact manifest and export the public key separately on first use.

```sh
/usr/bin/openssl dgst -sha256 -sign "$signing_key" -out "$bundle/manifest.sig" "$bundle/manifest"
/usr/bin/openssl rsa -in "$signing_key" -pubout -out "$HOME/release-public.pem"
```

The bundle has exactly three ordinary, single-link files. The binary is limited to 128 MiB. The ASCII manifest binds the literal name `keldryon`, version and lowercase SHA-256 digest, with one space between fields and a final LF. The detached signature uses RSA PKCS#1 v1.5 with SHA-256. Move the bundle offline. Independently authenticate the public key and expected release number before use. Never accept a key from the update request.

## Select a release

Use a dedicated account without administrative privileges, service credentials, container access or writable shared paths. Use a trusted local parent directory with no untrusted writers, inherited ACL grants or replaceable path components. The filesystem must support `flock`, symlinks, directory sync and atomic rename. Keep the installation and incoming bundles separate. Use a new installation directory for each game.

Assume the authenticated public key and bundles are now under the node account's home directory. Initialize once. The tool creates the directory with mode 0700 and pins the public key with mode 0400. It refuses to initialize over an existing path.

```sh
node="$HOME/keldryon-node"
python3 tools/releases.py init "$node" "$HOME/release-public.pem"
python3 tools/releases.py install "$node" "$HOME/keldryon-1.0.0" 1.0.0
python3 tools/releases.py status "$node"
"$node/current/keldryon" demo
```

Check each exit status before continuing. Status verifies the selected artifact and reports `current` and `previous`. An empty installation reports two nulls. For relay-only play, start the binary with the default [loopback settings](../README.md) and no database or administrator configuration.

```sh
"$node/current/keldryon"
```

For an upgrade, first stop writes and the old game process. Guest rooms disappear on shutdown. Back up persistent state and verify that the matching binary can restore it into a fresh database. Prepare the next signed bundle the same way. For example, to select version 1.1.0 run

```sh
python3 tools/releases.py install "$node" "$HOME/keldryon-1.1.0" 1.1.0
python3 tools/releases.py status "$node"
```

For persistent games, the operator configures the database and runs `"$node/current/keldryon" migrate` separately when appropriate. Prefer a separate restored database during cutover. Start the selected binary with the intended configuration, check `/readyz` again and verify a known game record before admitting writes. Selection alone does not restart a running game.

To revert, stop the game and writes, then request exactly the previous version shown in status.

```sh
python3 tools/releases.py rollback "$node" 1.0.0
python3 tools/releases.py status "$node"
```

Select a compatible database or restore the matching pre-upgrade snapshot before restarting. A binary rollback does not undo migrations or merge later writes. Review any data loss and reauthenticate users after a restore. See [backup and recovery](operations.md) for the separate Compose procedure. Rollback consumes the one rollback target. The next installation must exceed the highest version selected before rollback.

## Failure handling and retention

- A nonblocking exclusive lock serializes updates and status. Retry a busy command after the other operation finishes. Commands reject root and mismatched real and effective IDs. Keep other processes under the same account trusted. A local owner can change permissions, rewrite the pin or alter history. The tool provides no sandbox or protection against a compromised signer or host.
- The installer copies fixed files into a fresh private directory, checks the hash and signature, runs `demo`, starts the candidate on `127.0.0.1:0`, checks `/readyz` and requests clean shutdown. Child probes receive only the loopback host and port settings. No secret is required. The probe exercises the relay without PostgreSQL. Rollback repeats verification and probing from the retained local copy.
- The installer rechecks the candidate, syncs its files and atomically replaces `current` with a relative symlink. Failures before that replacement leave the old pointer intact. After interruption or a final sync error, run status before retrying. A failed verification calls for inspection and recovery from independently authenticated media. Never run a suspect copy or manually redirect the pointer.
- The executable has mode 0500. Metadata has mode 0400. Each successful switch keeps the binary, manifest, signature and a local `receipt` with Unix time in seconds, action, release number and prior directory name. Follow the chain from `current` to inspect committed changes. Interrupted operations can leave unreferenced directories. No automatic pruning occurs. Budget disk space for each switch, keep the current and previous copies available, and archive or remove old installations under operator control. Rotate a pin by initializing a fresh trusted installation and verifying the intended release again.

## Inspect the candidate contents

After building the [six local SDK packages](../CONTRIBUTING.md#release-sdks-on-github), keep the checkout unchanged. Use the same tools, the Ubuntu 24.04 Lua packages used in CI and a local Docker daemon. The Debian base must be present in the local image store. Replace the SDK directory with your staging directory.

```sh
docker pull debian:bookworm-slim
docker build -t keldryon:inventory .
python3 -B tools/components.py --sdk /tmp/sdk-assets --image keldryon:inventory --out /tmp/components.json --test
```

Choose a fresh report path. The JSON records file hashes for the server crate, six SDKs, guides and skills. It records the local image ID, its base and the flattened filesystem, including Debian package versions and notice paths. Temporary containers are created and removed without starting them. Build the image from this checkout immediately before inspecting it. The inventory cannot establish binary provenance.

The `unity_external` entry records the JSON dependency that Package Manager resolves. Its binaries are outside the archive. The `environment` section includes the .NET SDK version used to check the client.

Compare `dependencies` between reports for the server, Rust SDK and Rust HTTP example Cargo locks, the Go module and the optional Keycloak example’s npm lock, then compare `assets` and `server_archive`. Cargo metadata includes target-specific dependencies. These are resolved packages, not a list of linked symbols. Tool versions and Lua dependencies used by the local test appear separately under `environment`. The optional Unity source package is outside this release.

The check rebuilds the SDK files and rejects changed inputs, missing license metadata or an unexpected file. The test adds a file and replaces its checksum list, then tries a mismatched version. Keep the report for the release owner to review notices and distribution rights. No permission to publish is inferred.

## Check rights before distributing a build

The following checks are available in `main` after the 0.4.0 tag. Start in a full checkout with Python 3.11+, Cargo and curl. Use a new file for each report.

```sh
python3 -B tools/components.py --licenses-only --test
python3 -B tools/provenance.py --compare --report /tmp/provenance.json
```

The first command checks reviewed inputs and compares the server notices against the locked Cargo archives. It can run without Docker. The second downloads pinned public source archives and compares them locally. Inspect the file hashes and reference revisions in the report. A match of 40 consecutive normalized words triggers review, apart from specific generated dependency metadata. A missing reference or changed digest stops the comparison. Review flagged passages and their original terms before publishing. Short, edited or unindexed material can escape detection.

For a standalone server, supply `LICENSE`, `THIRD_PARTY_LICENSES.txt` and the Rust library notices for the toolchain that built it. Keep these alongside the distribution, outside the installer's fixed three-file bundle. The Docker image stores them under `/usr/local/share/keldryon/`. An image built from the 0.4.0 tag predates this change. Rebuild from the corrected checkout before distributing an image.
