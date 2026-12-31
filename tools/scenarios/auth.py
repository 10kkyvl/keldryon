"""Exercise account ownership, concurrent revocation and the session cap."""

from concurrent.futures import ThreadPoolExecutor
import re


def run(call, register):
    for name in ("", "ab", "Aaa", "0aa", "_aa", "a-b", "a" * 33, "aaé", "abc\n"):
        assert call("auth.register", {"name": name}, status=400) == {
            "error": "invalid_input"
        }
    call("auth.register", {"name": "abc", "secret": "client"}, status=400)
    owner = register()
    other = register()
    name, secret, token = (owner[key] for key in ("name", "secret", "token"))
    identity = {"id": owner["id"], "name": name}
    credentials = {"name": name, "secret": secret}
    assert set(owner) == {"id", "name", "secret", "token"}
    assert token != secret
    assert all(re.fullmatch("[a-f0-9]{64}", value) for value in (token, secret))
    assert call("auth.me", {}, token) == identity
    call("auth.register", {"name": name}, status=409)
    call("auth.me", {"id": other["id"]}, token, status=400)
    for invalid in (None, secret, "0" * 64):
        assert call("auth.me", {}, invalid, status=401) == {"error": "unauthorized"}
    for wrong in (token, other["secret"]):
        call("auth.login", {"name": name, "secret": wrong}, status=401)
        call("auth.rotate", {"secret": wrong}, token, status=401)

    def login():
        result = call("auth.login", credentials)
        assert set(result) == {"id", "name", "token"}
        assert result["id"] == identity["id"] and result["name"] == name
        return result["token"]

    def sessions(bearer):
        return call("auth.sessions", {}, bearer)["sessions"]

    second = login()
    rows = sessions(token)
    assert [row["current"] for row in rows] == [False, True]
    for row in rows:
        assert set(row) == {"id", "created_at", "expires_at", "current"}
        assert row["expires_at"] - row["created_at"] == 3600
    target = {"id": rows[0]["id"]}
    for invalid in (0, -1, 2**53):
        call("auth.revoke", {"id": invalid}, token, status=400)
    assert call("auth.revoke", target, other["token"]) == {"revoked": False}
    assert call("auth.me", {}, second) == identity
    with ThreadPoolExecutor(max_workers=2) as pool:
        requests = [pool.submit(call, "auth.revoke", target, token) for _ in range(2)]
        assert sorted(job.result()["revoked"] for job in requests) == [False, True]
        call("auth.me", {}, second, status=401)
        first = login()
        for _ in range(5):
            login()
        # Seven active sessions. Two concurrent logins must evict exactly one.
        requests = [pool.submit(login) for _ in range(2)]
        newest = [job.result() for job in requests]
    call("auth.me", {}, token, status=401)
    assert call("auth.me", {}, first) == identity
    assert len(sessions(first)) == 8
    for bearer in newest:
        assert call("auth.me", {}, bearer) == identity

    rotated = call("auth.rotate", {"secret": secret}, first)
    assert rotated["secret"] != secret
    assert call("auth.me", {}, rotated["token"]) == identity
    assert len(sessions(rotated["token"])) == 1
    for bearer in (first, *newest):
        call("auth.me", {}, bearer, status=401)
    call("auth.login", credentials, status=401)
    assert call("auth.logout", {}, rotated["token"]) == {"revoked": True}
    call("auth.logout", {}, rotated["token"], status=401)
    credentials["secret"] = rotated["secret"]
    assert call("auth.me", {}, login()) == identity
    assert len(sessions(other["token"])) == 1


def check_identity(sql, call, register):
    """Only the fixture issues test-provider proofs."""
    import hashlib
    import secrets

    accounts = [register(), register()]
    subject = secrets.token_hex(32)

    def grant(target=None, *, identity=subject, expired=False):
        proof = secrets.token_hex(32)
        digest = hashlib.sha256(proof.encode("ascii")).hexdigest()
        age = 90 if expired else 0
        sql(
            "INSERT INTO keldryon.test_identity_proofs "
            "(proof_hash, subject_hash, target_id, issued_at, expires_at) "
            f"VALUES (decode('{digest}', 'hex'), decode('{identity}', 'hex'), "
            f"{target or 'NULL'}, statement_timestamp() - interval '{age} seconds', "
            f"statement_timestamp() + interval '{60 - age} seconds')"
        )
        return {"provider": "test", "proof": proof}

    def list_links(account):
        return call("auth.identities", {}, account["token"])["links"]

    denied = {"error": "unauthorized"}
    login = "auth.login_external"
    for request in (
        {"provider": "test", "proof": subject},
        {"provider": "unknown", "proof": subject},
        grant(expired=True),
        grant(),
    ):
        assert call(login, request, status=401) == denied
    call(login, {**grant(), "name": accounts[0]["name"]}, status=400)
    grants = [
        {**grant(account["id"]), "secret": account["secret"]} for account in accounts
    ]
    left, right = accounts
    call("auth.link", grants[0], status=401)
    call(
        "auth.link", {**grants[0], "secret": right["secret"]}, left["token"], status=401
    )
    call(
        "auth.link",
        {**grants[0], "secret": right["secret"]},
        right["token"],
        status=401,
    )
    assert all(list_links(account) == [] for account in accounts)
    for i, account in enumerate(accounts):
        call(
            "profile.put",
            {"owner_id": account["id"], "version": 0, "data": {"slot": i}},
            account["token"],
        )
        assert (
            sql(
                f"SELECT keldryon.award_match({account['id']}, {7_000_000_000_000_000 + i})"
            )
            == "t"
        )

    def claim(index):
        return call(
            "auth.link", grants[index], accounts[index]["token"], status=(200, 409)
        )

    outcomes = competing(claim)
    assert outcomes.count({"error": "conflict"}) == 1
    winner = next(i for i, result in enumerate(outcomes) if "id" in result)
    link = outcomes[winner]
    owner, other = accounts[winner], accounts[1 - winner]
    token, secret = owner["token"], owner["secret"]
    assert list_links(owner) == [link] and list_links(other) == []
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.identity_links WHERE subject_hash = decode('{subject}', 'hex')"
        )
        == "1"
    )
    assert call("auth.link", grants[winner], token, status=401) == denied
    assert call(login, grant(owner["id"]), status=401) == denied
    assert call("auth.link", {**grant(), "secret": secret}, token, status=401) == denied
    proof = grant()
    session = call(login, proof)
    assert session["id"] == owner["id"] and session["name"] == owner["name"]
    assert call(login, proof, status=401) == denied
    profile = {"owner_id": owner["id"]}
    assert call("profile.get", profile, session["token"]) == call(
        "profile.get", profile, token
    )
    assert call("wallet.get", {}, session["token"]) == {"coins": 10}
    assert call("wallet.history", {}, session["token"]) == call(
        "wallet.history", {}, token
    )

    unlink = {"id": link["id"], "secret": secret}
    call("auth.unlink", {**unlink, "secret": other["secret"]}, token, status=401)
    assert call(
        "auth.unlink", {**unlink, "secret": other["secret"]}, other["token"]
    ) == {"unlinked": False}
    assert list_links(owner) == [link]
    second = call(
        "auth.link",
        {**grant(owner["id"], identity=secrets.token_hex(32)), "secret": secret},
        token,
    )
    assert list_links(owner) == [link, second]

    # Simulate an unavailable issuer store while local login remains usable.
    sql("ALTER TABLE keldryon.test_identity_proofs RENAME TO offline_proofs")
    try:
        assert call(login, proof, status=503) == {"error": "unavailable"}
        local = call("auth.login", {"name": owner["name"], "secret": secret})
        assert local["id"] == owner["id"]
    finally:
        sql("ALTER TABLE keldryon.offline_proofs RENAME TO test_identity_proofs")
    outstanding = grant()
    assert call("auth.unlink", unlink, token) == {"unlinked": True}
    assert call("auth.unlink", unlink, token) == {"unlinked": False}
    call("auth.me", {}, session["token"], status=401)
    assert list_links(owner) == [second]
    assert call(login, grant(), status=401) == denied
    call("auth.unlink", {**unlink, "id": second["id"]}, token)
    assert list_links(owner) == []
    call("auth.unlink", {**unlink, "id": 0}, token, status=400)
    assert (
        call("auth.login", {"name": owner["name"], "secret": secret})["id"]
        == owner["id"]
    )

    # A login proof issued before unlink must not authenticate the next owner.
    call("auth.link", {**grant(other["id"]), "secret": other["secret"]}, other["token"])
    assert call(login, outstanding, status=401) == denied
    assert call(login, grant())["id"] == other["id"]


def competing(action):
    from threading import Barrier

    ready = Barrier(2, timeout=8)

    def run(index):
        ready.wait()
        return action(index)

    with ThreadPoolExecutor(2) as pool:
        return list(pool.map(run, range(2)))


def check_accounts(sql, call, register, key):
    committed = check_rotation(sql, call, register)
    studio = check_studio(sql, call, register, key)
    owner = register()
    pending = call("auth.rotate_begin", {"secret": owner["secret"]}, owner["token"])
    return committed, studio, owner, pending


def check_accounts_after_restart(sql, call, accounts, key):
    committed, studio, owner, pending = accounts
    previous, updated = committed
    call("auth.me", {}, previous["token"], status=401)
    call("auth.rotate_confirm", updated, previous["token"], status=401)
    call(
        "auth.login",
        {"name": previous["name"], "secret": previous["secret"]},
        status=401,
    )
    assert (
        call("auth.login", {"name": previous["name"], **updated})["id"]
        == previous["id"]
    )

    # A service restart and migration replay preserve a still-live proposal.
    before = {"name": owner["name"], "secret": owner["secret"]}
    candidate = {"secret": pending["secret"]}
    session = call("auth.login", before)
    call("auth.login", {**before, **candidate}, status=401)
    call("auth.rotate_confirm", candidate, owner["token"])
    call("auth.me", {}, session["token"], status=401)
    call("auth.rotate_confirm", candidate, owner["token"], status=401)
    call("auth.login", before, status=401)
    assert call("auth.login", {**before, **candidate})["id"] == owner["id"]
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.secret_rotations WHERE account_id={owner['id']}"
        )
        == "0"
    )

    sign_in, consumed, revoked, active = studio
    assert call("admin.identity_proof", sign_in, key, status=403) == {
        "error": "admin_disabled"
    }
    for proof in (consumed, revoked):
        call("auth.login_external", proof, status=401)
    assert any(
        link["provider"] == "studio"
        for link in call("auth.identities", {}, active["token"])["links"]
    )


def check_rotation(sql, call, register):
    begin, confirm = "auth.rotate_begin", "auth.rotate_confirm"
    owner, peer = register(), register()
    account, token = owner["id"], owner["token"]
    old = {"secret": owner["secret"]}
    login = {"name": owner["name"], **old}
    active = f"FROM keldryon.secret_rotations WHERE account_id = {account}"
    call(begin, old, status=401)
    call(begin, {"secret": peer["secret"]}, token, status=401)
    call(begin, {**old, "id": account}, token, status=400)
    assert sql(f"SELECT count(*) {active}") == "0"

    # An unanswered begin leaves the known login valid and cannot be overwritten.
    proposal = call(begin, old, token)
    assert proposal["id"] == account and proposal["name"] == owner["name"]
    assert re.fullmatch("[a-f0-9]{64}", proposal["secret"])
    assert proposal["secret"] != old["secret"]
    assert (
        sql(
            f"SELECT floor(extract(epoch FROM expires_at))::bigint = {proposal['expires_at']} "
            "AND expires_at BETWEEN now() + interval '4 minutes' AND now() + interval '5 minutes' "
            f"{active}"
        )
        == "t"
    )
    other = call("auth.login", login)["token"]
    call(begin, old, other, status=409)
    call("auth.rotate", old, other, status=409)
    pending = {"secret": proposal["secret"]}
    call("auth.login", {**login, **pending}, status=401)
    for bearer in (other, peer["token"]):
        call(confirm, pending, bearer, status=401)
    call(confirm, old, token, status=401)
    sql(
        f"UPDATE keldryon.secret_rotations SET expires_at=now() WHERE account_id={account}"
    )
    call(confirm, pending, token, status=401)
    third = call("auth.login", login)["token"]

    # Revoking the initiating session also retires its unconfirmed secret.
    abandoned = call(begin, old, third)
    call("auth.logout", {}, third)
    assert sql(f"SELECT count(*) {active}") == "0"
    call(confirm, {"secret": abandoned["secret"]}, third, status=401)

    devices = [token, other]
    results = competing(lambda i: call(begin, old, devices[i], status=(200, 409)))
    assert results.count({"error": "conflict"}) == 1
    winner = next(i for i, row in enumerate(results) if "secret" in row)
    proposal = {"secret": results[winner]["secret"]}
    assert sql(f"SELECT count(*) {active}") == "1"
    call(confirm, pending, token, status=401)
    call(confirm, proposal, devices[1 - winner], status=401)
    accepted = competing(
        lambda _: call(confirm, proposal, devices[winner], status=(200, 401))
    )
    assert accepted.count({"error": "unauthorized"}) == 1
    assert sql(f"SELECT count(*) {active}") == "0"
    assert (
        sql(f"SELECT count(*) FROM keldryon.sessions WHERE account_id={account}") == "1"
    )
    for bearer in devices:
        call("auth.me", {}, bearer, status=401)
    call("auth.login", login, status=401)
    # Ignore the returned token. A fresh login must recover the exact same account.
    recovered = call("auth.login", {**login, **proposal})
    assert recovered["id"] == account
    call(confirm, proposal, recovered["token"], status=401)
    assert len(call("auth.sessions", {}, recovered["token"])["sessions"]) == 2
    assert call("auth.me", {}, peer["token"])["id"] == peer["id"]
    return owner, proposal


def check_studio(sql, call, register, key):
    import secrets

    mint, login = "admin.identity_proof", "auth.login_external"
    left, right = register(), register()
    subject = secrets.token_hex(32)
    count = f"SELECT count(*) FROM keldryon.studio_identity_proofs WHERE account_id={left['id']}"
    target = {"purpose": "link", "subject": subject, "target_id": left["id"]}
    sign_in = {"purpose": "login", "subject": subject, "target_id": None}

    def issue(request):
        result = call(mint, request, key)
        assert result["provider"] == "studio"
        assert re.fullmatch("[a-f0-9]{64}", result["proof"])
        assert result["proof"] != key
        assert (
            sql(
                f"SELECT to_timestamp({result['expires_at']}) BETWEEN now() + interval '50 seconds' AND now() + interval '1 minute'"
            )
            == "t"
        )
        return {"provider": "studio", "proof": result["proof"]}

    def bind(account, proof, status=200):
        return call(
            "auth.link",
            {**proof, "secret": account["secret"]},
            account["token"],
            status=status,
        )

    for bearer in (None, left["token"]):
        call(mint, target, bearer, status=401)
    for role in ("operator", "support"):
        grant = call("admin.grant", {"role": role}, key)
        call(mint, target, grant["token"], status=403)
        call("admin.revoke_staff", {"id": grant["id"]}, key)
    for invalid in (
        {**target, "subject": ""},
        {**target, "subject": "x" * 129},
        {**target, "subject": "a b"},
        {**target, "purpose": {"link": None}},
        {**target, "purpose": "login"},
        {**target, "target_id": 2**53},
        {**target, "target_id": None},
        {"subject": subject, "purpose": "login"},
    ):
        call(mint, invalid, key, status=400)
    call(mint, sign_in, key, status=404)
    assert sql(count) == "0"

    proof = issue(target)
    bind(right, proof, 401)
    bind(left, {**proof, "provider": "test"}, 401)
    call(login, proof, status=401)
    call("auth.link", {**proof, "secret": right["secret"]}, left["token"], status=401)
    call(
        "auth.link",
        {**proof, "secret": left["secret"], "subject": subject},
        left["token"],
        status=400,
    )
    link = bind(left, proof)
    bind(left, proof, 401)
    assert call("auth.identities", {}, left["token"])["links"] == [link]
    call(mint, {**sign_in, "subject": secrets.token_hex(32)}, key, status=404)
    expired = issue(sign_in)
    sql(
        "UPDATE keldryon.studio_identity_proofs SET issued_at=now()-interval '1 minute', expires_at=now() "
        f"WHERE account_id={left['id']}"
    )
    call(login, expired, status=401)
    single = issue(sign_in)
    bind(left, single, 401)
    call(login, {**single, "subject": subject}, status=400)
    result = competing(lambda _: call(login, single, status=(200, 401)))
    assert result.count({"error": "unauthorized"}) == 1
    session = next(reply for reply in result if "token" in reply)
    assert session["id"] == left["id"]
    assert len(call("auth.sessions", {}, left["token"])["sessions"]) == 2
    call(login, single, status=401)
    outstanding = issue(sign_in)
    assert call(
        "auth.unlink", {"id": link["id"], "secret": left["secret"]}, left["token"]
    )["unlinked"]
    call("auth.me", {}, session["token"], status=401)
    assert sql(count) == "0"
    bind(right, issue({**target, "target_id": right["id"]}))
    call(login, outstanding, status=401)
    assert call(login, issue(sign_in))["id"] == right["id"]
    assert call("auth.me", {}, left["token"])["id"] == left["id"]

    # Competing studio claims for another subject still have exactly one owner.
    alias = secrets.token_hex(32)
    players = [left, right]
    proofs = [
        issue({**target, "subject": alias, "target_id": a["id"]}) for a in players
    ]
    claims = competing(lambda i: bind(players[i], proofs[i], (200, 409)))
    assert claims.count({"error": "conflict"}) == 1
    winner = next(i for i, reply in enumerate(claims) if "id" in reply)
    assert (
        call(login, issue({**sign_in, "subject": alias}))["id"] == players[winner]["id"]
    )
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.identity_links WHERE provider='studio' AND account_id IN ({left['id']}, {right['id']})"
        )
        == "2"
    )

    # A lost reply consumes bounded space even when the owner issues replacements.
    for _ in range(32 - int(sql(count))):
        call(mint, target, key)
    call(mint, target, key, status=409)
    assert sql(count) == "32"
    call("admin.access", {"id": left["id"], "disabled": True}, key)
    call(mint, target, key, status=404)
    call("admin.access", {"id": left["id"], "disabled": False}, key)
    return sign_in, single, outstanding, right
