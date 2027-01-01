"""Reviewed dependency inputs and notices for release artifacts."""

import hashlib
import json
from pathlib import Path
import re
import tarfile
from zipfile import ZipFile

import pack_unity
from privacy import ROOT, scan

NOTICES = "THIRD_PARTY_LICENSES.txt"
APACHE = "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"

# Independent review pins. A lock update alone must never approve a dependency.
# Cargo inputs include every target's name, version, checksum and full expression.
# Debian inputs include package names and copyright bytes, independent of arch.
REVIEWED = {
    "Debian common licenses": "cad0e0de01ce7ec340b96d262d798980a5c42ca5272e57a9d54dac80ea37b685",
    "Go declarations": "19d31b43054b3807281b12211d7462c551eec9bb5d4b280bfe491dd298aaf2fa",
    "OIDC example": "c76969fb91c42da3970cf6d4dffaec4d629795c5b397fea54b415e0205e1d216",
    "custom rules": "c6caf2a6057ffbb6fe2d8c318f56628c9b581cbf88bafdaf78d32ebf2a136606",
    "Rust SDK": "2c464e02d0dcdfaaa7a332462e11fdc592abf4d825fc0897c87830dda57a1df1",
    "HTTP example": "c91cc02b1e096150122a70790354c6e4ab6cf7351910fe51704604b33197bc4e",
    "server": "6c0c2c4aa1baa5ec6233a4bb71e5d08e2f8b0af6349ae8c8af0f7e0def9d9136",
    "Go SDK": "1ba3f1c159276fb288c0bd667f14783b94c9f4b91e969dc38e77cde458f08212",
    "Lua package": "be1de667e69adda6158ce8eba785f1376bdff6fc37cba6d709bb00e688e58a47",
    "TypeScript package": "081724cd84aef361246f44f8731c76e7b913dafe17ae46dfab7cc31091f08792",
    "Lua test packages": "987720ee63b4f0c21b28faf90c8847cb2cdcc92cb10166584b378e065f20242a",
}
DEBIAN = {
    "adduser": "b143053a4862ab354831487b5f8bd31dc9ffdc589d15de9d9c764332a0209796",
    "apt": "b4701305243d8d746f4acaafe15d94f946251b05691bd6917fef41dd15e9ee12",
    "base-files": "fd7e4aae7e7b05f217bcf2d02322825c360e66c52c4c2f1b28d784d6297a1c23",
    "base-passwd": "0f1cde79bd80a75f9029ae9a8c252b642223027ef36f6989c63a8230aae576a7",
    "bash": "06319d84c3e5ed096036f6a9310a030c7e84e50dff2b8a6792285c83ec0ada73",
    "bsdutils": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "coreutils": "24e86c5ca53d6bfd8e0c47988160daa62d10a74997fe11f651e1d9533c78bff6",
    "dash": "d98c53f281321baad38164aa9ae6e368a9253be6ec51bd26a759b5e72b326f4a",
    "debconf": "57163c71bd8a5289660892827dd0dfaa7fef47f89deedc9dc6711ced7d0a28d7",
    "debian-archive-keyring": "b32aecaae84643700a33bc9ee83fa9b36938d35aa7b61b5042092eca77ddb732",
    "debianutils": "fd2d797e208bcfb713510e47a89867191180943e1167d44c2acd8ff1b88e5c10",
    "diffutils": "8654d7cc7cdae1f31bb67a3ce5bf35d512c0bdfffd071df757edc54153cc7930",
    "dpkg": "7442bdadcd44e818fddd786057db07639cc68225c389c7c240d3bb3984b05173",
    "e2fsprogs": "1ca415a294c0e56958c4f795b3f1f69ea3479bca53d7811f5cdd020a258949db",
    "findutils": "8fbcc77ed31f480a85654e9b6d1d25cbb95b62e9dc5159ae1565bca684c3e1dc",
    "gcc-12-base": "da8191658b3452ce9caf31638ba61dab31a38c619fa39df119812e050f592fd3",
    "gpgv": "84dab06b5c1baf3a7a45c3cdc5f98fb121234e98fdd6266c3f773d54fcdc4f54",
    "grep": "42d9b4d610396b1e8d1303dcb9487af3f5a2d2709623cf03a04cf76acdf6c5e3",
    "gzip": "1ca5dd5098fe2e1c0f0d05196f5b3da8b414a807702e6ca8b536eb5fd3059130",
    "hostname": "94189fc5a9a7b7224d96e1a0cfdfe9be0df2018b04bf21d591627ab96b30cad1",
    "init-system-helpers": "7534601cc4fa513804d16490359f5831e7b6a1212da3bbf948bebdd4c8799783",
    "libacl1": "9a2dfb4a5abc7e84be2cc41f1089be665519c9409549296f6c19de57ab1d37c2",
    "libapt-pkg6.0": "b4701305243d8d746f4acaafe15d94f946251b05691bd6917fef41dd15e9ee12",
    "libattr1": "0cbec745d85ea775450b2d54fac55277197f429e52d611f72852ed420450620e",
    "libaudit-common": "6c7011e93f643b112c4cc3622131e28a30477afad6c4f5efe466b13aa7f603cc",
    "libaudit1": "6c7011e93f643b112c4cc3622131e28a30477afad6c4f5efe466b13aa7f603cc",
    "libblkid1": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "libbz2-1.0": "832ed535ff3c3d025a8d2348eb1b697b89addcf2eaadbc17650262040b9145e2",
    "libc-bin": "40c7e1f2118531f038ca22999bd976901254e1bc5cd1b0f0211bdd064c599987",
    "libc6": "40c7e1f2118531f038ca22999bd976901254e1bc5cd1b0f0211bdd064c599987",
    "libcap-ng0": "49b5db19990a3e3cc1a9ed716aed231f6f3c1c217e58f62ae4dc2818c6d3e9cc",
    "libcap2": "e60a5642e12e340060e4e519a65b2eb0330be2917854841c644e36268f607d54",
    "libcom-err2": "1ca415a294c0e56958c4f795b3f1f69ea3479bca53d7811f5cdd020a258949db",
    "libcrypt1": "5a5e7ca0e9f3f9679977e3a3e9ede45ad92885a3297ea78e766979f9866c5a16",
    "libdb5.3": "8b53da37d73289d9df7317b3a2dbe16491f1fa9fec8b77b86d69704b40ce2c26",
    "libdebconfclient0": "cf63099896d1c0f6529c41b8d95738e6fea342ffba609187d339c4f38ce36ecc",
    "libext2fs2": "1ca415a294c0e56958c4f795b3f1f69ea3479bca53d7811f5cdd020a258949db",
    "libffi8": "f83d2ecba1ea4d99957e81c50bebbd076a128194288a3ec22cc8ccdb77c43087",
    "libgcc-s1": "da8191658b3452ce9caf31638ba61dab31a38c619fa39df119812e050f592fd3",
    "libgcrypt20": "95db2f9da663f2bfe2aabe9c72fce9d6c9ae767b912f397d7823f50bd55a1a7d",
    "libgmp10": "7d366aef5ba325150246de1d7820c4c9926cd27ca61a69948492b26cd3b61601",
    "libgnutls30": "bb7e5c24b3e27bbba5671dd710d159a0066833bda4caa1d55d8027ffed539337",
    "libgpg-error0": "8760fd36efa1d7186f8769d4e76a3e678045b94d54465bf6f2db5eb871c7c27f",
    "libhogweed6": "ca2ca597320220c00ef6dc0fe5d0d82025548d6d4ba80e85615eb691f9021f93",
    "libidn2-0": "41702469f28e8ff406345e3d1dd0c741f11bdfca319264f67036efd6aaa79e4b",
    "liblz4-1": "d3be0f43fe14da244f97c451bbae789c0acf868612598a69f5f22a289abeca40",
    "liblzma5": "a2dc8fac0f496e1c58aff67018cf0c6b88336316afa5642f9335b71642e28aa8",
    "libmd0": "4365ef6255ad553fce69dd4bc0e093472c5d0e41b8ea493a545cc926ce171aa6",
    "libmount1": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "libnettle8": "ca2ca597320220c00ef6dc0fe5d0d82025548d6d4ba80e85615eb691f9021f93",
    "libp11-kit0": "ed139379f7c874f0ee75f3ddcc2e01091dd828d84ee1a0bdff6a1c5673ee6e58",
    "libpam-modules": "9596b9028339d66c285422237728d6170e1e29d0b0d9adf0e9f1bda82e2391ce",
    "libpam-modules-bin": "9596b9028339d66c285422237728d6170e1e29d0b0d9adf0e9f1bda82e2391ce",
    "libpam-runtime": "9596b9028339d66c285422237728d6170e1e29d0b0d9adf0e9f1bda82e2391ce",
    "libpam0g": "9596b9028339d66c285422237728d6170e1e29d0b0d9adf0e9f1bda82e2391ce",
    "libpcre2-8-0": "030511beb4d9d620ad09914c369c36ec0528dcf301d1923cc643c948ee7c6a38",
    "libseccomp2": "6da0653a365b80ab31478dbfe9e7c358e80d58b6d2b52b4e16b4dbb42d7d9f5c",
    "libselinux1": "641806738b0c6a3d03168c2649e6b94205198bb66cd557e6bae3a20b71c9bb0b",
    "libsemanage-common": "e00e6a86c598f9e24ced0180a70a5f2f2e45e133d93adf2b17ce8a06ce4b1b51",
    "libsemanage2": "e00e6a86c598f9e24ced0180a70a5f2f2e45e133d93adf2b17ce8a06ce4b1b51",
    "libsepol2": "78d2a34606a0302057ec499a3b3c07bcbc43ca334064ce4c80891a0f69c8f6c6",
    "libsmartcols1": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "libss2": "1ca415a294c0e56958c4f795b3f1f69ea3479bca53d7811f5cdd020a258949db",
    "libstdc++6": "da8191658b3452ce9caf31638ba61dab31a38c619fa39df119812e050f592fd3",
    "libsystemd0": "a7d06854714a1ca99f6dbd1a1641dde5bcf28635be149f6554449618f8f427f3",
    "libtasn1-6": "572ad60ad184d8f52c6dc66d83a61a68f137db560b3452ce00588c9ecf128a65",
    "libtinfo6": "f0974fb41778e23c94111ff90da0546de8971f8270c58877283d372e6bd7f17e",
    "libudev1": "a7d06854714a1ca99f6dbd1a1641dde5bcf28635be149f6554449618f8f427f3",
    "libunistring2": "0035f89e5317f3cec389383e8727788521b0fde3e75cea881fa0e92e1d48cb57",
    "libuuid1": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "libxxhash0": "a123c93b07e781919ae996276ac02bb1c8b19dfde88176cd1240ab277c14a4ce",
    "libzstd1": "35e85e8e9bbb71492c5f5dddf39ed65b68775a02ad8d710c25d097b497f06c49",
    "login": "a4c3e5b19700dd3cc5961663d204bd7150f65f913314682aede5931548c436d5",
    "logsave": "1ca415a294c0e56958c4f795b3f1f69ea3479bca53d7811f5cdd020a258949db",
    "mawk": "167d04422f2fdf76ab565878c23be8ba0c2ebb2c57a5dac0a5a59ccd27e747a5",
    "mount": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "ncurses-base": "f0974fb41778e23c94111ff90da0546de8971f8270c58877283d372e6bd7f17e",
    "ncurses-bin": "f0974fb41778e23c94111ff90da0546de8971f8270c58877283d372e6bd7f17e",
    "passwd": "a4c3e5b19700dd3cc5961663d204bd7150f65f913314682aede5931548c436d5",
    "perl-base": "b52f3ca17b45473cb0da6ec46748949101fcf0dda1fd5d8b306e6c97fd41af4d",
    "sed": "719320e425e8e6da53a55e0fcfa2f2ed9b1332cea16abd65321bd651b2a88568",
    "sysvinit-utils": "ad7cb339e58a88918a883d553ca236795191f027e158788a8b33f747ff502fb2",
    "tar": "bea61e0c172868e07845cf50423f97f093a9a46de167dbbe333a38be610c8e00",
    "tzdata": "cb61132bc0fc7b26ef5a82ee18b2fb644a1362f4f286ed980ff22e408471f59a",
    "usr-is-merged": "9836bfe2ef94505bbf29701e8c90799ab1a5fd966d26d60d019a822cdbf3d61a",
    "util-linux": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "util-linux-extra": "30539a2df6a89d844f43c727505a3193a60515f8ec6cdede8cc515ed22941d1c",
    "zlib1g": "9e5b96d63773a5d177ba264254390f792be07e41748ebd94730981c6cac31cc6",
}
RUST_LIBRARY = "5647be074c8edf7339fd863055923a8fc80bc5610a8d4661ec3b767b9d392c27"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def reviewed(scope, inputs):
    digest = sha(json.dumps(inputs, sort_keys=True, separators=(",", ":")).encode())
    if digest != REVIEWED.get(scope):
        raise ValueError(f"Review {scope} licensing before release (SHA256 {digest})")


def cargo(scope, packages):
    reviewed(
        scope,
        sorted(
            (p["name"], p["version"], p["checksum"], p["license"])
            for p in packages
            if p["checksum"]
        ),
    )


def declarations(oidc):
    for path in ("LICENSE", "sdk/unity/LICENSE.md", "addons/keldryon/LICENSE"):
        if sha((ROOT / path).read_bytes()) != APACHE:
            raise ValueError("Missing or changed Apache-2.0 license")
    # The Unity Companion package is resolved externally by Unity.
    unity = json.loads((ROOT / "sdk/unity/package.json").read_bytes())
    if unity.get("license") != "Apache-2.0" or unity.get("dependencies") != {
        "com.unity.nuget.newtonsoft-json": "3.2.1"
    }:
        raise ValueError("Review Unity package licenses")
    reviewed(
        "Go declarations",
        [(ROOT / "sdk/go" / name).read_text() for name in ("go.mod", "go.sum")],
    )
    reviewed("OIDC example", oidc)
    reviewed("custom rules", (ROOT / "examples/custom-rules/Cargo.toml.in").read_text())


def assets(out, inventory, tag):
    for name, asset in inventory.items():
        if not name.endswith((".zip", ".tgz", ".rock")):
            continue
        filename = "LICENSE.md" if name == pack_unity.NAME else "LICENSE"
        licenses = [v for k, v in asset["files"].items() if Path(k).name == filename]
        if licenses != [APACHE]:
            raise ValueError("Release archive needs its Apache-2.0 license")
        if name == pack_unity.NAME:
            with tarfile.open(out / name) as archive:
                package = json.load(archive.extractfile("package/package.json"))
                expected = json.loads((pack_unity.SOURCE / "package.json").read_bytes())
                if package != {**expected, "version": tag[1:]}:
                    raise ValueError("Unity package manifest mismatch")
        elif name.endswith(".tgz"):
            with tarfile.open(out / name) as archive:
                package = json.load(archive.extractfile("package/package.json"))
                package.pop("version")
                reviewed("TypeScript package", package)
        if name.endswith(".rock"):
            with ZipFile(out / name) as archive:
                (spec,) = [k for k in archive.namelist() if k.endswith(".rockspec")]
                text = archive.read(spec).decode()
                version = tag[1:]
                normalized = text.replace(
                    version.replace("-", ".") + "-1", "ROCK_VERSION", 1
                )
                reviewed("Lua package", normalized.replace(version, "VERSION"))


def image_notices(files):
    binary = files.get("usr/local/bin/keldryon")
    if (
        not binary
        or not re.fullmatch("[a-f0-9]{64}", binary[-1])
        or binary[-1] == sha(b"")
        or not binary[0] & 0o001
    ):
        raise ValueError("Expected a non-empty executable server file")
    prefix = "usr/local/share/keldryon/"
    expected = {
        "LICENSE": APACHE,
        NOTICES: sha((ROOT / NOTICES).read_bytes()),
        "COPYRIGHT-library.html": RUST_LIBRARY,
    }
    for name, digest in expected.items():
        entry = files.get(prefix + name)
        if not entry or entry[-1] != digest or not (entry[0] & 0o004):
            raise ValueError(
                f"Review missing, unreadable or changed image notice {name}"
            )
    return {"usr/local/bin/keldryon"} | {prefix + name for name in expected}


def debian(packages, files):
    current = {p["name"]: files[p["notice"]][-1] for p in packages}
    for name in sorted(current.keys() | DEBIAN.keys()):
        if current.get(name) != DEBIAN.get(name):
            digest = current.get(name, "removed")
            if not re.fullmatch(r"[a-z0-9][a-z0-9.+-]*", name) or not re.fullmatch(
                r"[a-f0-9]{64}|removed", digest
            ):
                raise ValueError("Invalid Debian package or notice")
            raise ValueError(f"Review Debian copyright for {name} ({digest})")
    reviewed(
        "Debian common licenses",
        {
            k: v[-1]
            for k, v in files.items()
            if k.startswith("usr/share/common-licenses/")
        },
    )


def server_notices(crates):
    """Use the .crate bytes verified against Cargo.lock, never a mutable source tree."""
    groups = {}
    rows = []
    for name, version, license_id, checksum, manifest in sorted(crates):
        package = f"{name}-{version}"
        directory = Path(manifest).parent
        registry = directory.parents[2]
        source = registry / "cache" / directory.parent.name / (package + ".crate")
        if not source.is_file() or sha(source.read_bytes()) != checksum:
            raise ValueError(f"Cargo cache differs from lock for {package}")
        # The accompanying LICENSE supplies Apache-2.0 for dual-licensed code.
        if license_id in ("MIT", "Unlicense OR MIT", "BSD-3-Clause"):
            chosen = "BSD-3-Clause" if license_id == "BSD-3-Clause" else "MIT"
            paths = {
                "LICENSE"
                if name != "zmij" and license_id != "Unlicense OR MIT"
                else "LICENSE-MIT"
            }
        elif license_id == "(MIT OR Apache-2.0) AND Unicode-3.0":
            chosen, paths = "Apache-2.0 AND Unicode-3.0", {"LICENSE-UNICODE"}
        elif license_id in {
            "MIT OR Apache-2.0",
            "MIT/Apache-2.0",
            "Apache-2.0 OR MIT",
            "Apache-2.0 OR BSL-1.0 OR MIT",
            "Zlib OR Apache-2.0 OR MIT",
            "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
            "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
        }:
            chosen, paths = "Apache-2.0", set()
        else:
            raise ValueError(f"Review server license for {package}")
        rows.append(f"{package}  {chosen}")
        with tarfile.open(source, "r:gz") as archive:
            # Include additional attributions even when the manifest offers a choice.
            for member in archive:
                path = member.name.removeprefix(package + "/")
                if member.isfile() and (
                    path.upper().startswith(
                        ("NOTICE", "COPYRIGHT", "LICENSE-THIRD-PARTY")
                    )
                    or path.endswith("/LICENSE")
                ):
                    paths.add(path)
            if name == "futures-channel":
                paths.add("src/mpsc/queue.rs")
            for path in sorted(paths):
                data = (
                    archive.extractfile(f"{package}/{path}")
                    .read()
                    .decode()
                    .strip()
                    .replace("\r\n", "\n")
                )
                if path.endswith(".rs"):
                    if not data.startswith("/* Copyright") or "*/" not in data:
                        raise ValueError("Review futures-channel queue notice")
                    data = data[: data.index("*/") + 2]
                if not data:
                    raise ValueError("Empty license")
                groups.setdefault(data, []).append(f"{package}/{path}")
    parts = [
        "Keldryon server dependency licenses",
        "This list covers Cargo.lock, including build and platform dependencies.\n"
        "The selected terms for each package appear below. See the accompanying\n"
        "LICENSE for Apache-2.0. Additional notices follow the package list.",
        "\n".join(rows),
    ]
    for text, labels in groups.items():
        parts.extend(["\n".join(labels), text])
    data = ("\n\n".join(parts) + "\n").encode()
    if any(scan(NOTICES, data)):
        raise ValueError("Check notice contents before distribution")
    return data


def verify_notices(expected, actual):
    if expected != actual:
        raise ValueError("Refresh and review " + NOTICES)


def negative_checks(packages):
    def rejected(check, *args):
        try:
            check(*args)
        except ValueError:
            return
        raise AssertionError(f"License drift accepted by {check.__name__}")

    original = [p for p in packages if p["checksum"]]
    for mutation in (
        {"license": "MIT AND LicenseRef-Unknown"},
        {"checksum": "0" * 64},
        {"version": "0.0.0-test"},
    ):
        rejected(cargo, "server", [original[0] | mutation, *original[1:]])
    rejected(cargo, "server", [*original, original[0] | {"name": "new-dependency"}])
    rejected(assets, None, {"sdk.zip": {"files": {}}}, "v0.0.0")
    data = (ROOT / NOTICES).read_bytes()
    rejected(verify_notices, data, data[:-1])
    prefix = "usr/local/share/keldryon/"
    files = {
        prefix + name: [0o644, 0, 0, digest]
        for name, digest in (
            ("LICENSE", APACHE),
            (NOTICES, sha(data)),
            ("COPYRIGHT-library.html", RUST_LIBRARY),
        )
    }
    executable = "usr/local/bin/keldryon"
    files[executable] = [0o755, 0, 0, sha(b"server")]
    image_notices(files)
    for mode, digest in (
        (0o755, sha(b"")),
        (0o644, sha(b"server")),
        (0o777, "32:link"),
    ):
        rejected(image_notices, files | {executable: [mode, 0, 0, digest]})
    for path in files:
        rejected(image_notices, {k: v for k, v in files.items() if k != path})
    rejected(image_notices, files | {prefix + NOTICES: [0o644, 0, 0, sha(data[:-1])]})
