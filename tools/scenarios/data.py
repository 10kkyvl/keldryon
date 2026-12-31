"""Exercise storage with two sessions for one account and a separate account."""

from concurrent.futures import ThreadPoolExecutor
from threading import Barrier


def race(call, operation, requests, tokens, error="conflict"):
    ready = Barrier(2, timeout=10)

    def put(index):
        ready.wait()
        return call(operation, requests[index], tokens[index], status=(200, 409))

    with ThreadPoolExecutor(max_workers=2) as clients:
        results = list(clients.map(put, range(2)))
    assert results.count({"error": error}) == 1
    winner = next(r for r in results if "error" not in r)
    expected = requests[results.index(winner)]
    assert winner["version"] > 0
    assert winner == {**expected, "version": winner["version"]}
    return winner


def run(call, register):
    owner = register()
    token = owner["token"]
    peer = call("auth.login", {"name": owner["name"], "secret": owner["secret"]})
    tokens = [token, peer["token"]]
    stranger = register()["token"]
    profile = {"owner_id": owner["id"]}
    private = {**profile, "name": "B"}
    for key, kind in ((profile, "profile"), (private, "object")):
        get, put, delete = (kind + "." + verb for verb in ("get", "put", "delete"))
        create = {**key, "version": 0, "data": {"level": 1}}
        call(get, key, status=401)
        call(put, create, status=401)
        call(get, key, token, status=404)
        call(put, create, stranger, status=403)
        saved = call(put, create, token)
        assert saved["version"] > 0
        assert saved["data"] == create["data"]
        assert call(get, key, peer["token"]) == saved
        call(get, key, stranger, status=403 if kind == "profile" else 404)
        assert call(put, create, token, status=409) == {"error": "conflict"}
        update = {**key, "version": saved["version"]}
        call(put, {**update, "data": {}}, stranger, status=403)
        call(delete, update, stranger, status=403)
        call(delete, update, status=401)
        call(delete, {**key, "version": 0}, token, status=400)
        contenders = [{**saved, "data": {"level": level}} for level in (2, 3)]
        winner = race(call, put, contenders, tokens)
        assert winner["version"] != saved["version"]
        assert call(put, saved, token, status=409) == {"error": "conflict"}
        call(delete, update, token, status=409)
        for session in tokens:
            assert call(get, key, session) == winner

        current = {**key, "version": winner["version"]}
        assert call(delete, current, token) == {"deleted": True}
        call(get, key, token, status=404)
        call(put, winner, token, status=409)
        recreated = call(put, create, token)
        assert recreated["version"] not in (saved["version"], winner["version"])
        call(put, saved, token, status=409)
        call(delete, current, token, status=409)
        assert call(get, key, token) == recreated

    call("profile.put", {**profile, "version": 0, "data": []}, token, status=400)
    call("profile.get", {**profile, "public_read": True}, token, status=400)
    for name in ("", "bad/name", "a" * 65):
        call("object.get", {**profile, "name": name}, token, status=400)
    create = {**profile, "name": "A", "version": 0, "public_read": True}
    for data in ("x" * 4095, 2**53):
        call("object.put", {**create, "data": data}, token, status=400)
    first = call("object.put", {**create, "data": "x" * 4094}, token)
    last = call("object.put", {**create, "name": "c", "data": None}, token)
    assert call("object.get", {**profile, "name": "c"}, stranger) == last
    call("object.put", first, stranger, status=403)
    call("object.list", profile, status=401)
    call("object.list", {**profile, "limit": 33}, token, status=400)
    page = call("object.list", profile, token)
    assert [item["name"] for item in page["items"]] == ["A", "B", "c"]
    assert page["next"] is None
    assert page["items"][1]["public_read"] is False
    part = call("object.list", {**profile, "limit": 1}, stranger)
    assert part == {"items": [page["items"][0]], "next": "A"}
    tail = call("object.list", {**profile, "limit": 1, "after": part["next"]}, stranger)
    assert tail == {"items": [page["items"][2]], "next": None}
    del first["public_read"]
    assert call("object.put", first, token)["public_read"] is False
    call("object.get", {**profile, "name": "A"}, stranger, status=404)

    # Both sessions attempt to claim the final slot with different names.
    def slot(index):
        return {**create, "name": f"slot-{index}", "data": []}

    for index in range(124):
        call("object.put", slot(index), token)
    race(call, "object.put", [slot(124), slot(125)], tokens, error="object_limit")
    assert call("object.put", slot(0), token, status=409) == {"error": "conflict"}
    changed = call("object.put", {**last, "data": True}, token)
    call(
        "object.delete", {**profile, "name": "c", "version": changed["version"]}, token
    )
    created = call("object.put", slot(126), token)

    # At quota a batch can exchange one name, but cannot consume two slots.
    removed = {**profile, "name": "slot-126", "version": created["version"]}
    swap = batch([slot(127), slot(128)], [removed])
    assert call("object.batch", swap, token, status=409) == {"error": "object_limit"}
    assert (
        call("object.get", {**profile, "name": "slot-126"}, token)["version"]
        == removed["version"]
    )
    call("object.get", {**profile, "name": "slot-127"}, token, status=404)
    swapped = call("object.batch", batch([slot(127)], [removed]), token)
    assert (
        call("object.get", {**profile, "name": "slot-127"}, token)["version"]
        == swapped["versions"][0]
    )
    call("object.get", {**profile, "name": "slot-126"}, token, status=404)


def batch(puts, deletes=()):
    import secrets

    return {"request_id": secrets.token_hex(16), "puts": puts, "deletes": list(deletes)}


def before_restart(sql, port, call, register):
    import json
    import socket

    owner, stranger = register(), register()
    actor, token = owner["id"], owner["token"]
    peer = call("auth.login", {"name": owner["name"], "secret": owner["secret"]})[
        "token"
    ]
    keys = {"owner_id": actor, "names": ["b", "a"]}

    def read():
        return call("object.get_many", keys, peer)["items"]

    def create(name, data=None):
        return {"owner_id": actor, "name": name, "version": 0, "data": data}

    def race_batch(requests):
        ready = Barrier(2, timeout=8)

        def write(index):
            ready.wait()
            return call(
                "object.batch", requests[index], [token, peer][index], status=(200, 409)
            )

        with ThreadPoolExecutor(2) as pool:
            return list(pool.map(write, range(2)))

    pair = [create(name, "é" * 2047) for name in keys["names"]]
    request = batch(pair)
    call("object.batch", request, status=401)
    call("object.batch", request, stranger["token"], status=403)
    for invalid in (
        batch([]),
        batch([*pair, create("c", 1)]),
        batch([create(str(i)) for i in range(9)]),
        batch([create("b")] * 2),
        batch([create("b")], [{"owner_id": actor, "name": "b", "version": 1}]),
        batch([create("")]),
        batch([create("a", "x" * 4095)]),
        batch([[actor, "a", 0, None, False]]),
        {**request, "request_id": "bad"},
        {**request, "award": 10},
    ):
        assert call("object.batch", invalid, token, status=400) == {
            "error": "invalid_input"
        }
    assert call("object.list", {"owner_id": actor}, token)["items"] == []
    # The 8192-byte pair fits exactly. A concurrent duplicate gets the same versions.
    receipts = race_batch([request, request])
    assert (
        receipts[0] == receipts[1]
        and receipts[0]["request_id"] == request["request_id"]
    )
    original = read()
    assert [r["version"] for r in original] == receipts[0]["versions"]
    assert [r["data"] for r in original] == [p["data"] for p in pair]
    call("object.get_many", keys, stranger["token"], status=404)
    for names in ([], ["a", "a"], ["a", ""], list("123456789")):
        call("object.get_many", {**keys, "names": names}, token, status=400)
    call("object.get_many", {**keys, "names": ["a", "missing"]}, token, status=404)
    call("object.batch", {**request, "puts": pair[::-1]}, token, status=409)
    changed = {**original[0], "data": 1, "public_read": True}
    foreign = {**original[1], "owner_id": stranger["id"]}
    call("object.batch", batch([changed, foreign]), token, status=403)
    call("object.batch", batch([changed, pair[1]]), token, status=409)
    assert read() == original
    call("object.get", {"owner_id": actor, "name": "b"}, stranger["token"], status=404)

    contenders = [
        batch([{**row, "data": i} for row in rows])
        for i, rows in enumerate([original, original[::-1]])
    ]
    outcomes = race_batch(contenders)
    assert outcomes.count({"error": "conflict"}) == 1
    winner = next(i for i, result in enumerate(outcomes) if "versions" in result)
    current = read()
    assert [r["data"] for r in current] == [winner, winner]
    assert [r["version"] for r in (current[::-1] if winner else current)] == outcomes[
        winner
    ]["versions"]
    assert call("object.batch", request, token) == receipts[0] and read() == current

    # A failed second operation rolls back the earlier delete as well.
    delete = {k: current[1][k] for k in ("owner_id", "name", "version")}
    call("object.batch", batch([original[0]], [delete]), token, status=409)
    assert read() == current
    only_delete = batch([], [delete])
    assert call("object.batch", only_delete, token)["versions"] == []
    recreated = call("object.put", create("a", 4), token)
    assert recreated["version"] != delete["version"]
    assert call("object.batch", only_delete, peer)["versions"] == []
    call(
        "object.batch",
        batch([{**current[0], "data": 5}, current[1]]),
        token,
        status=409,
    )
    assert read() == [current[0], recreated]
    assert call("wallet.get", {}, token) == {"coins": 0}

    lost = batch([{**r, "data": [None, 0.5, 2**53 - 1]} for r in read()])
    body = json.dumps(lost).encode()
    headers = (
        "POST /v1/rpc/object.batch HTTP/1.1\r\n"
        f"Host: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n"
        f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n"
    )
    with socket.create_connection(("127.0.0.1", port), timeout=6) as client:
        client.sendall(headers.encode("ascii") + body)
        # The server replies only after commit. Break before reading even the status.
        assert client.recv(1) == b"H"
    committed = read()
    assert all(r["data"] == [None, 0.5, 2**53 - 1] for r in committed)
    assert (
        sql(f"SELECT count(*) FROM keldryon.object_receipts WHERE owner_id = {actor}")
        == "4"
    )
    return owner, lost, committed


def after_restart(sql, call, state):
    owner, lost, committed = state
    token = call("auth.login", {"name": owner["name"], "secret": owner["secret"]})[
        "token"
    ]
    keys = {"owner_id": owner["id"], "names": ["b", "a"]}
    assert call("object.get_many", keys, token)["items"] == committed
    receipt = call("object.batch", lost, token)
    assert receipt == {
        "request_id": lost["request_id"],
        "versions": [r["version"] for r in committed],
    }
    assert call("object.get_many", keys, token)["items"] == committed
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.object_receipts WHERE owner_id = {owner['id']}"
        )
        == "4"
    )
    print("Lost batch response, restart and durable receipt OK")
