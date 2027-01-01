"""Cut one game process's private Unix socket link to postgres.disposable."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import select
import socket
from threading import Event
from time import monotonic

import postgres


def receive(stream, size):
    data = bytearray()
    while len(data) < size:
        chunk = stream.recv(size - len(data))
        if not chunk:
            raise EOFError
        data.extend(chunk)
    return data


def message(stream, startup=False):
    # The initial StartupMessage has no tag. No TLS on this private socket.
    tag = b"" if startup else bytes(receive(stream, 1))
    length = receive(stream, 4)
    size = int.from_bytes(length, "big")
    assert 4 <= size <= 1024 * 1024, "Unexpected database frame"
    return tag, length, receive(stream, size - 4)


class Link:
    def __init__(self, statement):
        self.statement = statement
        self.stop = Event()
        self.offline = Event()
        self.fault = None
        self.cut_at = None

    def serve(self, listener, target):
        # Only one synchronous RPC at a time on this node. Close the entire
        # pool on a cut and reject new sessions until the fixture reconnects.
        updating = None
        peers = {}
        clients = set()
        try:
            while not self.stop.is_set():
                readable, _, _ = select.select([listener, *peers], [], [], 0.05)
                for stream in readable:
                    if stream is listener:
                        client, _ = listener.accept()
                        if self.offline.is_set():
                            client.close()
                            continue
                        database = socket.socket(socket.AF_UNIX)
                        peers[client] = database
                        peers[database] = client
                        clients.add(client)
                        database.settimeout(2)
                        client.settimeout(2)
                        database.connect(target)
                        _, length, body = message(client, startup=True)
                        database.sendall(length + body)
                        continue
                    try:
                        tag, length, body = message(stream)
                        # Parse contains the statement name followed by SQL.
                        update = (
                            stream in clients
                            and tag == b"P"
                            and body.partition(b"\0")[2].startswith(self.statement)
                        )
                        if update:
                            updating = peers[stream]
                        commit = (
                            stream is updating and tag == b"C" and body == b"COMMIT\0"
                        )
                        if (self.fault == "before_update" and update) or (
                            self.fault == "after_commit" and commit
                        ):
                            updating = None
                            self.cut_at = monotonic()
                            self.fault = None
                            for connection in peers:
                                connection.close()
                            peers.clear()
                            clients.clear()
                            self.offline.set()
                            break
                        if commit:
                            updating = None
                        peers[stream].sendall(tag + length + body)
                    except (EOFError, ConnectionError):
                        other = peers.pop(stream)
                        del peers[other]
                        clients.difference_update((stream, other))
                        stream.close()
                        other.close()
        finally:
            for connection in peers:
                connection.close()


@contextmanager
def private_link(root, statement=b"UPDATE keldryon.match_state SET"):
    directory = root / "link"
    directory.mkdir(mode=0o700)
    name = f".s.PGSQL.{postgres.PORT}"
    link = Link(statement)
    with socket.socket(socket.AF_UNIX) as listener, ThreadPoolExecutor(1) as pool:
        listener.bind(str(directory / name))
        listener.listen(8)
        task = pool.submit(link.serve, listener, str(root / name))
        try:
            yield directory, link
        finally:
            link.stop.set()
            task.result(timeout=5)
