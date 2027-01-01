"""Render a self-contained NGINX configuration for one trusted local upstream."""

import argparse
from ipaddress import IPv4Address
from pathlib import Path
import re

from contracts import OPS

# Review new namespaces before exposing them, even if a generated client can use them.
PLAYER = frozenset(
    """
arena auth chat friend group inventory leaderboard lobby match notification object
party profile queue season spectator team tournament wallet
""".split()
)


def render(
    port,
    *,
    listen=8443,
    standalone=False,
    bind="127.0.0.1",
    backend="127.0.0.1",
    certs="/run/keldryon",
):
    if any(not 1 <= n <= 65535 for n in (port, listen)):
        raise ValueError("Expected TCP ports")
    if backend not in ("127.0.0.1", "host.docker.internal"):
        raise ValueError("Expected a local upstream")
    if not re.fullmatch(r"/[a-zA-Z0-9_./-]+", certs) or ".." in Path(certs).parts:
        raise ValueError("Expected an absolute certificate directory without spaces")
    routes = ["GET:/arena"]
    if not standalone:
        routes += ["POST:/v1/guest", "GET:/v1/ws", "GET:/v2/ws", "GET:/lobby"]
        for op in sorted(OPS):
            if not re.fullmatch(r"[a-z][a-z0-9_]*[.][a-z][a-z0-9_]*", op):
                raise ValueError("Invalid operation name")
            if op.split(".", 1)[0] in PLAYER:
                routes.append("POST:/v1/rpc/" + op)
    # NGINX string map keys ignore case. Use anchored, case-sensitive expressions
    # on the original request URI, including any unwanted query or encoding.
    allowed = "\n".join(
        "        ~^" + route.replace(".", r"\.") + "$ 1;" for route in routes
    )
    return f"""worker_processes 1;
pid /run/keldryon-nginx-{listen}.pid;
error_log /dev/null;
events {{ worker_connections 512; }}
http {{
    access_log off;
    server_tokens off;
    map "$request_method:$request_uri" $play {{
        default 0;
{allowed}
    }}
    map $http_upgrade $client_connection {{
        default close;
        websocket upgrade;
    }}
    map $http_upgrade $upgrade {{
        default "";
        websocket websocket;
    }}
    limit_conn_zone $binary_remote_addr zone=peers:1m;
    limit_req_zone $binary_remote_addr zone=requests:1m rate=60r/s;
    server {{
        listen {IPv4Address(bind)}:{listen} ssl;
        ssl_certificate {certs}/fullchain.pem;
        ssl_certificate_key {certs}/privkey.pem;
        ssl_protocols TLSv1.2 TLSv1.3;
        ssl_session_tickets off;
        client_max_body_size 16k;
        client_header_timeout 5s;
        client_body_timeout 5s;
        send_timeout 5s;
        limit_conn peers 32;
        limit_req zone=requests burst=32 nodelay;
        limit_req_status 429;
        if ($play = 0) {{ return 404; }}
        location / {{
            proxy_pass http://{backend}:{port};
            proxy_http_version 1.1;
            proxy_set_header Host localhost;
            proxy_set_header X-Forwarded-For $remote_addr;
            proxy_set_header Forwarded "";
            proxy_set_header X-Real-IP "";
            proxy_set_header Upgrade $upgrade;
            proxy_set_header Connection $client_connection;
            proxy_connect_timeout 2s;
            proxy_send_timeout 5s;
            proxy_read_timeout 70s;
            proxy_next_upstream off;
            proxy_redirect off;
            proxy_buffering off;
        }}
    }}
}}
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=7350)
    parser.add_argument("--listen", type=int, default=8443)
    parser.add_argument("--bind", default="127.0.0.1", type=IPv4Address)
    parser.add_argument("--certs", default="/run/keldryon")
    parser.add_argument("--standalone", action="store_true", help="only GET /arena")
    print(render(**vars(parser.parse_args())), end="")
