"""Exercise authenticated administration without exposing any player secrets."""

from concurrent.futures import ThreadPoolExecutor


def run(call, register, key, sql):
    a = register()
    ident = {"id": a["id"]}
    creds = {"name": a["name"], "secret": a["secret"]}
    for other in (None, a["token"], a["secret"]):
        call("admin.access", {**ident, "disabled": True}, other, status=401)
    call("auth.me", {}, key, status=401)
    call("admin.players", {"prefix": "%"}, key, status=400)
    call("admin.revoke", {"id": 9007199254740991}, key, status=404)
    for invalid in (0, -1, 2**53):
        call("admin.sessions", {"id": invalid}, key, status=400)
        call("admin.access", {"id": invalid, "disabled": True}, key, status=400)
    assert not call("admin.players", {"prefix": a["name"]}, key)["players"][0][
        "disabled"
    ]
    sql("""INSERT INTO keldryon.accounts(name)
           SELECT 'synthetic_' || n FROM generate_series(1,26) n""")
    page = call("admin.players", {"prefix": "synthetic_"}, key)
    assert len(page["players"]) == 25 and page["next"] == page["players"][-1]["id"]
    end = call("admin.players", {"prefix": "synthetic_", "after": page["next"]}, key)
    assert len(end["players"]) == 1 and end["next"] is None
    assert end["players"][0]["id"] > page["next"]
    before = call("admin.overview", {}, key)
    assert before["accounts"] >= 27 and before["sessions"] > 0
    other = call("auth.login", creds)["token"]
    assert len(call("admin.sessions", ident, key)["sessions"]) == 2
    assert call("admin.revoke", ident, key) == {"revoked": 2}
    for stale in (a["token"], other):
        call("auth.me", {}, stale, status=401)
    token = call("auth.login", creds)["token"]
    with ThreadPoolExecutor(2) as pool:
        results = [
            pool.submit(call, "admin.access", {**ident, "disabled": True}, key)
            for _ in range(2)
        ]
    assert sorted(r.result()["revoked"] for r in results) == [0, 1]
    call("auth.login", creds, status=401)
    assert call("admin.overview", {}, key)["disabled"] == before["disabled"] + 1
    assert call("admin.sessions", ident, key) == {"sessions": []}
    assert call("admin.access", {**ident, "disabled": False}, key) == {
        "disabled": False,
        "revoked": 0,
    }
    call("auth.me", {}, token, status=401)
    assert call("auth.login", creds)["id"] == a["id"]
    events = call("admin.audit", {}, key)["events"]
    assert [(e["action"], e["revoked"]) for e in events[:3]] == [
        ("enable", 0),
        ("disable", 1),
        ("revoke", 2),
    ]
    assert all(e["account_id"] == a["id"] for e in events[:3])

    assert call("admin.me", {}, key) == {"role": "owner", "id": None}
    call("admin.grant", {"role": "owner"}, key, status=400)
    support = call("admin.grant", {"role": "support"}, key)
    operator = call("admin.grant", {"role": "operator"}, key)
    staff = call("admin.staff", {}, key)["staff"]
    assert [row["id"] for row in staff[:2]] == [operator["id"], support["id"]]
    assert sql(
        "SELECT count(*) FROM keldryon.staff WHERE octet_length(token_hash)=32"
    ) == str(len(staff))
    player = register()
    target = {"id": player["id"]}
    budget = call("admin.budget", {}, key)
    policy = {
        "revision": budget["revision"],
        "enabled": not budget["enabled"],
        "cap_cents": budget["cap_cents"],
    }
    history = sql("SELECT to_jsonb(e) FROM keldryon.budget_events e ORDER BY id")
    for grant in (operator, support):
        token = grant["token"]
        assert call("admin.me", {}, token) == {"id": grant["id"], "role": grant["role"]}
        assert call("admin.sessions", target, token) == call(
            "admin.sessions", target, key
        )
        assert call("admin.budget", {}, token) == budget
        call("auth.me", {}, token, status=401)
        for action, body in (
            ("access", {**target, "disabled": True}),
            ("grant", {"role": "owner"}),
            ("revoke_staff", {"id": grant["id"]}),
            ("staff", {}),
            ("limit", policy),
            ("reserve", {}),
            ("statement", {}),
        ):
            assert call("admin." + action, body, token, status=403) == {
                "error": "forbidden"
            }
    call("admin.revoke", target, support["token"], status=403)
    assert call("auth.me", {}, player["token"])["id"] == player["id"]
    assert call("admin.budget", {}, key) == budget
    assert (
        sql("SELECT to_jsonb(e) FROM keldryon.budget_events e ORDER BY id") == history
    )
    assert call("admin.revoke", target, operator["token"]) == {"revoked": 1}
    call("auth.me", {}, player["token"], status=401)
    call("admin.incidents", {}, support["token"], status=403)
    query = {"action": "admin.revoke"}
    page = call("admin.incidents", query, operator["token"])
    assert call("admin.incidents", query, key) == page
    result, attempt = page["events"][:2]
    assert result["role"] == "operator" and result["outcome"] == "ok"
    assert attempt["outcome"] == "attempt"
    assert result["operation_id"] == attempt["operation_id"]
    for grant in (operator, support):
        body = {"id": grant["id"]}
        assert call("admin.revoke_staff", body, key)["changed"]
        assert not call("admin.revoke_staff", body, key)["changed"]
        for action, entry in (("overview", {}), ("revoke", target)):
            call("admin." + action, entry, grant["token"], status=401)
        if grant is operator:
            call("admin.overview", {}, support["token"])
    assert call("admin.staff", {}, key)["staff"] == staff[2:]
