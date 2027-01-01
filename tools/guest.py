"""Exercise the Node guest client on a fresh local relay, without a database."""

import argparse
import os
import subprocess

import alpha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--expired", action="store_true", help="also wait out a real 30s ticket"
    )
    args = parser.parse_args()
    env = {"PATH": os.environ["PATH"]}
    subprocess.run(
        ["node", "--test", "sdk/guest.test.mjs"],
        env=env,
        cwd=alpha.ROOT,
        timeout=25,
        check=True,
    )
    with alpha.start(dict(env, KELDRYON_PORT="0", KELDRYON_HOST="127.0.0.1")) as (
        port,
        _,
        _,
    ):
        cmd = ["node", "sdk/guest.mjs", str(port)]
        if args.expired:
            cmd.append("--expired")
        subprocess.run(cmd, env=env, cwd=alpha.ROOT, timeout=60, check=True)
        subprocess.run(
            ["node", "sdk/unstable.mjs", str(port)],
            env=env,
            cwd=alpha.ROOT,
            timeout=30,
            check=True,
        )

    with alpha.start(
        dict(
            env, KELDRYON_PORT="0", KELDRYON_HOST="127.0.0.1", KELDRYON_RATE_LIMITS="1"
        )
    ) as (port, _, _):
        subprocess.run(
            ["node", "sdk/admission.mjs", str(port)],
            env=env,
            cwd=alpha.ROOT,
            timeout=20,
            check=True,
        )


if __name__ == "__main__":
    main()
