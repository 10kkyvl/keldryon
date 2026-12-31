"""Offline, single-user installation of signed Keldryon binaries on Unix."""

import argparse
import fcntl
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import select
import shutil
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager

PART = r"(?:0|[1-9][0-9]{0,8})"
VERSION = rf"{PART}\.{PART}\.{PART}"
SLOT = rf"slot-({VERSION})-[0-9a-f]{{16}}"
FILES = {"keldryon": 128 << 20, "manifest": 128, "manifest.sig": 1024}
HOST = "127.0.0.1"
PROBE_ENV = {"KELDRYON_HOST": HOST, "KELDRYON_PORT": "0"}


class ReleaseError(Exception):
    """Only fixed error messages may reach the operator."""


def require(condition, reason):
    if not condition:
        raise ReleaseError(reason)


def number(version):
    require(
        isinstance(version, str) and re.fullmatch(VERSION, version), "invalid version"
    )
    return tuple(map(int, version.split(".")))


def private(info, mode):
    require(
        info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == mode,
        "unsafe ownership or permissions",
    )


def user():
    require(
        os.getuid() == os.geteuid() != 0 and os.getgid() == os.getegid(),
        "use an unprivileged account",
    )


@contextmanager
def locked(root):
    user()
    fd = os.open(root, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        private(os.fstat(fd), 0o700)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ReleaseError("installation busy") from None
        yield fd
    finally:
        os.close(fd)


def read(path, limit, mode=None):
    with os.fdopen(
        os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb"
    ) as f:
        info = os.fstat(f.fileno())
        require(
            stat.S_ISREG(info.st_mode)
            and info.st_nlink == 1
            and 0 < info.st_size <= limit,
            "invalid release file",
        )
        if mode is not None:
            private(info, mode)
        data = f.read(info.st_size + 1)
        require(len(data) == info.st_size, "release file changed")
        return data


def write(path, data, mode=0o400):
    with path.open("xb") as f:
        os.fchmod(f.fileno(), mode)
        f.write(data)
        f.flush()
        os.fsync(f.fileno())


def openssl(*args, data=b""):
    try:
        return subprocess.run(
            ["/usr/bin/openssl", *args],
            input=data,
            capture_output=True,
            env={},
            timeout=15,
            check=True,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        raise ReleaseError("OpenSSL verification or key operation failed") from None


def signature_size(key):
    description = openssl("rsa", "-pubin", "-noout", "-text", data=key)
    bits = re.search(rb"Public-Key: \(([0-9]+) bit\)", description)
    require(
        bits and 2048 <= int(bits[1]) <= 8192,
        "expected RSA public key (2048–8192 bits)",
    )
    return (int(bits[1]) + 7) // 8


def init(root, public_key):
    user()
    key = read(public_key, 8192)
    signature_size(key)
    public = openssl("rsa", "-pubin", "-pubout", data=key)
    root.mkdir(mode=0o700)
    with locked(root) as fd:
        write(root / "public.pem", public)
        os.fsync(fd)
    return {"current": None, "previous": None}


def manifest(version, binary):
    return f"keldryon {version} {hashlib.sha256(binary).hexdigest()}\n".encode("ascii")


def verify(root, slot, version):
    info = slot.lstat()
    require(stat.S_ISDIR(info.st_mode), "invalid slot")
    private(info, 0o700)
    binary = read(slot / "keldryon", FILES["keldryon"], 0o500)
    expected = manifest(version, binary)
    require(
        read(slot / "manifest", FILES["manifest"], 0o400) == expected,
        "artifact, version or digest mismatch",
    )
    # Some dgst implementations ignore bytes beyond the RSA signature.
    signature = read(slot / "manifest.sig", FILES["manifest.sig"], 0o400)
    size = signature_size(read(root / "public.pem", 8192, 0o400))
    require(len(signature) == size, "invalid signature size")
    openssl(
        "dgst",
        "-sha256",
        "-verify",
        root / "public.pem",
        "-signature",
        slot / "manifest.sig",
        data=expected,
    )


def slot_version(name):
    match = re.fullmatch(SLOT, name)
    require(match, "invalid slot name")
    return match[1]


def active(root):
    read(root / "public.pem", 8192, 0o400)
    try:
        name = os.readlink(root / "current")
    except FileNotFoundError:
        return None, None, None
    version = slot_version(name)
    slot = root / name
    verify(root, slot, version)
    # The receipt and the binary become visible through the same symlink swap.
    receipt = read(slot / "receipt", 192, 0o400)
    match = re.fullmatch(
        rb"[0-9]+ (install|rollback) ([0-9.]+) ([a-z0-9.-]+)\n", receipt
    )
    require(match and match[2].decode() == version, "invalid receipt")
    origin = match[3].decode()
    if match[1] == b"rollback":
        high = slot_version(origin)
        require(number(high) > number(version), "invalid rollback receipt")
        return name, None, high
    if origin != "-":
        require(
            number(slot_version(origin)) < number(version), "invalid install receipt"
        )
    return name, None if origin == "-" else origin, version


def summary(name, previous):
    return {
        "current": name and slot_version(name),
        "previous": previous and slot_version(previous),
    }


def status(root):
    with locked(root):
        return summary(*active(root)[:2])


def probe(binary):
    run = dict(
        env=PROBE_ENV,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        cwd=binary.parent,
    )
    try:
        demo = subprocess.run([binary, "demo"], timeout=12, check=True, **run)
        require(
            demo.stdout.startswith(b"OK guests=3 rooms=2 ")
            and demo.stdout.endswith(b"remaining_tasks=0 remaining_rooms=0\n"),
            "demo failed",
        )
        with subprocess.Popen([binary], **run) as child:
            try:
                require(select.select([child.stdout], [], [], 5)[0], "startup timeout")
                event = os.read(child.stdout.fileno(), 128)
                ready = re.fullmatch(rb'{"event":"ready","port":([0-9]{1,5})}\n', event)
                require(ready and 0 < int(ready[1]) <= 65535, "invalid startup event")
                conn = http.client.HTTPConnection(HOST, int(ready[1]), timeout=3)
                try:
                    conn.request("GET", "/readyz")
                    reply = conn.getresponse()
                    require(
                        reply.status == 200 and reply.read(4) == b"ok\n", "not ready"
                    )
                finally:
                    conn.close()
                require(child.poll() is None, "candidate exited early")
                child.terminate()
                require(child.wait(timeout=5) == 0, "shutdown failed")
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
    except (OSError, subprocess.SubprocessError, http.client.HTTPException):
        raise ReleaseError("candidate probe failed") from None


def activate(root, bundle, version):
    wanted = number(version)
    root = root.absolute()
    with locked(root) as fd:
        current, previous, high = active(root)
        if bundle is None:
            action = "rollback"
            require(
                previous and version == slot_version(previous), "no matching rollback"
            )
            bundle = root / previous
            verify(root, bundle, version)
        else:
            action = "install"
            require(high is None or wanted > number(high), "version must increase")
            require(stat.S_ISDIR(bundle.lstat().st_mode), "invalid bundle")
            with os.scandir(bundle) as files:
                for entry in files:
                    require(entry.name in FILES, "unexpected bundle file")

        slot = root / f"slot-{version}-{secrets.token_hex(8)}"
        link = root / (slot.name + ".next")
        slot.mkdir(mode=0o700)
        try:
            for name, limit in FILES.items():
                write(
                    slot / name,
                    read(bundle / name, limit),
                    0o500 if name == "keldryon" else 0o400,
                )
            verify(root, slot, version)
            probe(slot / "keldryon")
            verify(root, slot, version)
            receipt = f"{int(time.time())} {action} {version} {current or '-'}\n"
            write(slot / "receipt", receipt.encode("ascii"))
            with locked(slot) as slot_fd:
                os.fsync(slot_fd)
            link.symlink_to(slot.name)
            os.fsync(fd)
            os.replace(link, root / "current")
        except Exception:
            # Never remove the target of an already committed pointer.
            if (
                not (root / "current").is_symlink()
                or os.readlink(root / "current") != slot.name
            ):
                link.unlink(missing_ok=True)
                shutil.rmtree(slot)
            raise
        try:
            os.fsync(fd)
        except OSError:
            raise ReleaseError("switched, durability uncertain, check status") from None
        return summary(slot.name, current if action == "install" else None)


def install(root, bundle, version):
    require(isinstance(bundle, Path), "expected local bundle")
    return activate(root, bundle, version)


def rollback(root, version):
    return activate(root, None, version)


def test_bundle(directory, binary, version):
    """Sign only synthetic builds in a private disposable test directory."""
    number(version)
    directory = directory.absolute()
    private(directory.lstat(), 0o700)
    key = directory / "private.pem"
    if not key.exists():
        write(key, openssl("genrsa", "2048"))
        write(directory / "public.pem", openssl("rsa", "-in", key, "-pubout"))
    bundle = directory / version
    bundle.mkdir(mode=0o700)
    data = binary.read_bytes()
    write(bundle / "keldryon", data, 0o600)
    info = manifest(version, data)
    write(bundle / "manifest", info, 0o600)
    write(
        bundle / "manifest.sig",
        openssl("dgst", "-sha256", "-sign", key, data=info),
        0o600,
    )
    return bundle


def test():
    from unittest.mock import patch

    require(__debug__, "run tests without Python optimization")
    user()
    binary = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug" / "keldryon"
    with tempfile.TemporaryDirectory(prefix="offline test ") as temp:
        directory = Path(temp)
        root = directory / "node"
        old, new = "1.0.0", "1.1.0"
        first = test_bundle(directory, binary, old)
        second = test_bundle(directory, binary, new)
        init(root, directory / "public.pem")
        assert status(root) == {"current": None, "previous": None}
        with patch.dict(
            os.environ,
            {"KELDRYON_DATABASE_URL": "synthetic", "KELDRYON_ADMIN_TOKEN": "synthetic"},
        ):
            assert install(root, first, old) == {"current": old, "previous": None}
        pointer = root / "current"
        first_slot = root / pointer.readlink()
        assert stat.S_IMODE((pointer / "keldryon").stat().st_mode) == 0o500

        def rejected(fn, *args):
            before = pointer.readlink()
            try:
                fn(*args)
            except (ReleaseError, OSError):
                assert pointer.readlink() == before
                return
            raise AssertionError("operation unexpectedly succeeded")

        rejected(init, root, directory / "public.pem")
        rejected(rollback, root, old)
        rejected(install, root, first, old)
        rejected(install, root, second, "1.2.0")
        rejected(install, root, second, "../1.1.0")
        with locked(root):
            rejected(install, root, second, new)
        with patch.object(os, "geteuid", return_value=0):
            rejected(install, root, second, new)
        for path, mode in [(root, 0o700), (root / "public.pem", 0o400)]:
            path.chmod(mode | 0o020)
            rejected(install, root, second, new)
            path.chmod(mode)

        extra = second / "extra"
        extra.touch()
        rejected(install, root, second, new)
        extra.unlink()
        artifact = second / "keldryon"
        artifact.unlink()
        artifact.symlink_to(binary.absolute())
        rejected(install, root, second, new)
        artifact.unlink()
        artifact.write_bytes(b"altered")
        rejected(install, root, second, new)
        shutil.copyfile(binary, artifact)
        signature = second / "manifest.sig"
        valid = signature.read_bytes()
        signature.write_bytes((first / "manifest.sig").read_bytes())
        rejected(install, root, second, new)
        signature.write_bytes(valid + b"x")
        rejected(install, root, second, new)
        signature.write_bytes(valid)
        foreign = directory / "foreign"
        foreign.mkdir(mode=0o700)
        rejected(install, root, test_bundle(foreign, binary, new), new)
        broken = test_bundle(directory, directory / "public.pem", "1.2.0")
        rejected(install, root, broken, "1.2.0")
        with patch.object(os, "replace", side_effect=OSError) as swap:
            rejected(install, root, second, new)
            swap.assert_called_once()
        assert list(root.glob("slot-*")) == [first_slot]
        assert install(root, second, new) == {"current": new, "previous": old}
        rejected(rollback, root, "0.9.0")
        saved = first_slot / "manifest.sig"
        saved.chmod(0o600)
        saved.write_bytes(valid)
        saved.chmod(0o400)
        rejected(rollback, root, old)
        saved.chmod(0o600)
        saved.write_bytes((first / "manifest.sig").read_bytes())
        saved.chmod(0o400)
        assert rollback(root, old) == {"current": old, "previous": None}
        rejected(install, root, second, new)
        assert status(root) == {"current": old, "previous": None}
        assert b" rollback 1.0.0 slot-1.1.0-" in (pointer / "receipt").read_bytes()
        probe(pointer / "keldryon")
    print("Offline signatures, permissions, probes, interrupted update and rollback OK")


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ReleaseError("invalid command, see --help")


def main():
    if sys.argv[1:] == ["--test"]:
        test()
        return
    parser = Parser(
        description=__doc__, epilog="Run --test for a disposable rehearsal."
    )
    commands = parser.add_subparsers(required=True)
    for fn, fields in [
        (init, ["public_key"]),
        (install, ["bundle", "version"]),
        (rollback, ["version"]),
        (status, []),
    ]:
        command = commands.add_parser(fn.__name__)
        command.set_defaults(fn=fn)
        for field in ["root", *fields]:
            command.add_argument(field, type=str if field == "version" else Path)
    args = vars(parser.parse_args())
    fn = args.pop("fn")
    print(json.dumps(fn(**args)))


if __name__ == "__main__":
    try:
        main()
    except ReleaseError as error:
        sys.exit(str(error))
    except OSError:
        sys.exit("local file or process error, check permissions and status")
