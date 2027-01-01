//! Two independent login sessions compete for a version and the final object slot.
use super::*;
use std::io::{Read, Write};

fn compete(
    g: &Game,
    op: &str,
    queries: [Value; 2],
    tokens: [&str; 2],
    error: &str,
) -> Result<Value> {
    let responses =
        race::<2>(|i| g.call_any(op, queries[i].clone(), Some(tokens[i]), &[200, 409]))?;
    let i = responses
        .iter()
        .position(|r| r.get("error").is_none())
        .context("Neither session succeeded")?;
    ensure!(responses[1 - i] == json!({"error":error}));
    let winner = &responses[i];
    ensure!(
        num(&winner["version"])? > 0
            && *winner == add(&queries[i], json!({"version":winner["version"]}))
    );
    Ok(winner.clone())
}
fn batch(puts: &[Value], deletes: &[Value]) -> Result<Value> {
    Ok(json!({"request_id":random(16)?,"puts":puts,"deletes":deletes}))
}
pub(super) fn run(s: &Suite, g: &Game) -> Result<State> {
    let owner = g.register()?;
    let peer = login(g, &owner)?;
    let outsider = g.register()?;
    let (t, other, out) = (token(&owner)?, token(&peer)?, token(&outsider)?);
    let profile = json!({"owner_id":owner["id"]});
    let object = |name: &str| add(&profile, json!({"name":name}));
    let conflict = json!({"error":"conflict"});
    for (key, kind) in [(profile.clone(), "profile"), (object("B"), "object")] {
        let (get, put, del) = (
            &format!("{kind}.get"),
            &format!("{kind}.put"),
            &format!("{kind}.delete"),
        );
        let create = add(&key, json!({"version":0,"data":{"level":1}}));
        g.call(get, key.clone(), None, 401)?;
        g.call(put, create.clone(), None, 401)?;
        deny(g, get, key.clone(), t, 404)?;
        deny(g, put, create.clone(), out, 403)?;
        let saved = rpc(g, put, create.clone(), t)?;
        ensure!(num(&saved["version"])? > 0 && saved["data"] == create["data"]);
        ensure!(rpc(g, get, key.clone(), other)? == saved);
        deny(
            g,
            get,
            key.clone(),
            out,
            if kind == "profile" { 403 } else { 404 },
        )?;
        ensure!(deny(g, put, create.clone(), t, 409)? == conflict);
        let update = add(&key, json!({"version":saved["version"]}));
        deny(g, put, add(&update, json!({"data":{}})), out, 403)?;
        deny(g, del, update.clone(), out, 403)?;
        g.call(del, update.clone(), None, 401)?;
        deny(g, del, add(&key, json!({"version":0})), t, 400)?;
        let contenders = [2, 3].map(|level| add(&saved, json!({"data":{"level":level}})));
        let winner = compete(g, put, contenders, [t, other], "conflict")?;
        ensure!(winner["version"] != saved["version"]);
        ensure!(deny(g, put, saved.clone(), t, 409)? == conflict);
        deny(g, del, update, t, 409)?;
        for who in [t, other] {
            ensure!(rpc(g, get, key.clone(), who)? == winner);
        }
        let current = add(&key, json!({"version":winner["version"]}));
        ensure!(rpc(g, del, current.clone(), t)? == json!({"deleted":true}));
        deny(g, get, key.clone(), t, 404)?;
        deny(g, put, winner.clone(), t, 409)?;
        let recreated = rpc(g, put, create, t)?;
        ensure!(
            recreated["version"] != saved["version"] && recreated["version"] != winner["version"]
        );
        deny(g, put, saved, t, 409)?;
        deny(g, del, current, t, 409)?;
        ensure!(rpc(g, get, key, t)? == recreated);
    }
    deny(
        g,
        "profile.put",
        add(&profile, json!({"version":0,"data":[]})),
        t,
        400,
    )?;
    deny(
        g,
        "profile.get",
        add(&profile, json!({"public_read":true})),
        t,
        400,
    )?;
    for name in ["", "bad/name", &"a".repeat(65)] {
        deny(g, "object.get", object(name), t, 400)?;
    }
    let create = add(&object("A"), json!({"version":0,"public_read":true}));
    for data in [json!("x".repeat(4095)), json!(1u64 << 53)] {
        deny(g, "object.put", add(&create, json!({"data":data})), t, 400)?;
    }
    let mut first = rpc(
        g,
        "object.put",
        add(&create, json!({"data":"x".repeat(4094)})),
        t,
    )?;
    let last = rpc(
        g,
        "object.put",
        add(&create, json!({"name":"c","data":null})),
        t,
    )?;
    ensure!(rpc(g, "object.get", object("c"), out)? == last);
    deny(g, "object.put", first.clone(), out, 403)?;
    g.call("object.list", profile.clone(), None, 401)?;
    deny(g, "object.list", add(&profile, json!({"limit":33})), t, 400)?;
    let page = rpc(g, "object.list", profile.clone(), t)?;
    let rows = array(&page["items"])?;
    ensure!(
        rows.len() == 3
            && rows[0]["name"] == "A"
            && rows[1]["name"] == "B"
            && rows[2]["name"] == "c"
    );
    ensure!(page["next"].is_null() && rows[1]["public_read"] == false);
    let part = rpc(g, "object.list", add(&profile, json!({"limit":1})), out)?;
    ensure!(part == json!({"items":[rows[0]],"next":"A"}));
    let tail = rpc(
        g,
        "object.list",
        add(&profile, json!({"limit":1,"after":part["next"]})),
        out,
    )?;
    ensure!(tail == json!({"items":[rows[2]],"next":null}));
    first
        .as_object_mut()
        .context("Invalid object")?
        .remove("public_read");
    ensure!(rpc(g, "object.put", first, t)?["public_read"] == false);
    deny(g, "object.get", object("A"), out, 404)?;

    let slot = |i| add(&create, json!({"name":format!("slot-{i}"),"data":[]}));
    for i in 0..124 {
        rpc(g, "object.put", slot(i), t)?;
    }
    compete(
        g,
        "object.put",
        [slot(124), slot(125)],
        [t, other],
        "object_limit",
    )?;
    ensure!(deny(g, "object.put", slot(0), t, 409)? == conflict);
    let changed = rpc(g, "object.put", add(&last, json!({"data":true})), t)?;
    rpc(
        g,
        "object.delete",
        add(&object("c"), json!({"version":changed["version"]})),
        t,
    )?;
    let created = rpc(g, "object.put", slot(126), t)?;
    // At quota an atomic swap can reclaim one slot but cannot consume two.
    let removed = [add(
        &object("slot-126"),
        json!({"version":created["version"]}),
    )];
    let swap = batch(&[slot(127), slot(128)], &removed)?;
    ensure!(deny(g, "object.batch", swap, t, 409)? == json!({"error":"object_limit"}));
    ensure!(rpc(g, "object.get", object("slot-126"), t)?["version"] == created["version"]);
    deny(g, "object.get", object("slot-127"), t, 404)?;
    let swapped = rpc(g, "object.batch", batch(&[slot(127)], &removed)?, t)?;
    ensure!(rpc(g, "object.get", object("slot-127"), t)?["version"] == swapped["versions"][0]);
    deny(g, "object.get", object("slot-126"), t, 404)?;
    receipts(s, g)
}

pub(super) struct State {
    owner: Value,
    lost: Value,
    committed: Value,
}
fn versions(rows: &Value) -> Result<Value> {
    Ok(Value::Array(
        array(rows)?.iter().map(|v| v["version"].clone()).collect(),
    ))
}
fn durable(s: &Suite, owner: &Value) -> Result<()> {
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.object_receipts WHERE owner_id={}",
            owner["id"]
        ))? == "4"
    );
    Ok(())
}
fn receipts(s: &Suite, g: &Game) -> Result<State> {
    let [owner, stranger] = players(g)?;
    let fresh = login(g, &owner)?;
    let (t, peer, out) = (token(&owner)?, token(&fresh)?, token(&stranger)?);
    let actor = &owner["id"];
    let keys = json!({"owner_id":actor,"names":["b","a"]});
    let read =
        || Ok::<_, anyhow::Error>(rpc(g, "object.get_many", keys.clone(), peer)?["items"].clone());
    let create =
        |name: &str, data: Value| json!({"owner_id":actor,"name":name,"version":0,"data":data});
    let blank = |name: &str| create(name, Value::Null);
    let compete = |requests: [&Value; 2]| {
        race::<2>(|i| {
            g.call_any(
                "object.batch",
                requests[i].clone(),
                Some([t, peer][i]),
                &[200, 409],
            )
        })
    };
    let pair = ["b", "a"].map(|name| create(name, json!("é".repeat(2047))));
    let request = batch(&pair, &[])?;
    g.call("object.batch", request.clone(), None, 401)?;
    deny(g, "object.batch", request.clone(), out, 403)?;
    let nine: Vec<_> = (0..9).map(|i| blank(&i.to_string())).collect();
    for bad in [
        batch(&[], &[])?,
        batch(
            &[pair[0].clone(), pair[1].clone(), create("c", json!(1))],
            &[],
        )?,
        batch(&nine, &[])?,
        batch(&[blank("b"), blank("b")], &[])?,
        batch(
            &[blank("b")],
            &[json!({"owner_id":actor,"name":"b","version":1})],
        )?,
        batch(&[blank("")], &[])?,
        batch(&[create("a", json!("x".repeat(4095)))], &[])?,
        batch(&[json!([actor, "a", 0, null, false])], &[])?,
        add(&request, json!({"request_id":"bad"})),
        add(&request, json!({"award":10})),
    ] {
        ensure!(deny(g, "object.batch", bad, t, 400)? == json!({"error":"invalid_input"}));
    }
    ensure!(rpc(g, "object.list", json!({"owner_id":actor}), t)?["items"] == json!([]));
    let receipts = compete([&request, &request])?;
    ensure!(receipts[0] == receipts[1] && receipts[0]["request_id"] == request["request_id"]);
    let original = read()?;
    ensure!(versions(&original)? == receipts[0]["versions"] && array(&original)?.len() == 2);
    for i in 0..2 {
        ensure!(original[i]["data"] == pair[i]["data"]);
    }
    deny(g, "object.get_many", keys.clone(), out, 404)?;
    for names in [
        json!([]),
        json!(["a", "a"]),
        json!(["a", ""]),
        json!(["1", "2", "3", "4", "5", "6", "7", "8", "9"]),
    ] {
        deny(
            g,
            "object.get_many",
            add(&keys, json!({"names":names})),
            t,
            400,
        )?;
    }
    deny(
        g,
        "object.get_many",
        add(&keys, json!({"names":["a","missing"]})),
        t,
        404,
    )?;
    deny(
        g,
        "object.batch",
        add(&request, json!({"puts":[pair[1],pair[0]]})),
        t,
        409,
    )?;
    let changed = add(&original[0], json!({"data":1,"public_read":true}));
    let foreign = add(&original[1], json!({"owner_id":stranger["id"]}));
    deny(
        g,
        "object.batch",
        batch(&[changed.clone(), foreign], &[])?,
        t,
        403,
    )?;
    deny(
        g,
        "object.batch",
        batch(&[changed, pair[1].clone()], &[])?,
        t,
        409,
    )?;
    ensure!(read()? == original);
    deny(
        g,
        "object.get",
        json!({"owner_id":actor,"name":"b"}),
        out,
        404,
    )?;
    let contender = |i: usize| {
        batch(
            &[i, 1 - i].map(|j| add(&original[j], json!({"data":i}))),
            &[],
        )
    };
    let outcomes = compete([&contender(0)?, &contender(1)?])?;
    let i = outcomes
        .iter()
        .position(|v| v.get("versions").is_some())
        .context("No receipt")?;
    ensure!(outcomes[1 - i] == json!({"error":"conflict"}));
    let current = read()?;
    ensure!(array(&current)?.len() == 2 && current[0]["data"] == i && current[1]["data"] == i);
    ensure!(outcomes[i]["versions"] == json!([current[i]["version"], current[1 - i]["version"]]));
    ensure!(rpc(g, "object.batch", request, t)? == receipts[0] && read()? == current);
    // Roll back the first delete when a later write fails.
    let delete =
        [json!({"owner_id":actor,"name":current[1]["name"],"version":current[1]["version"]})];
    deny(
        g,
        "object.batch",
        batch(&[original[0].clone()], &delete)?,
        t,
        409,
    )?;
    ensure!(read()? == current);
    let only = batch(&[], &delete)?;
    ensure!(rpc(g, "object.batch", only.clone(), t)?["versions"] == json!([]));
    let recreated = rpc(g, "object.put", create("a", json!(4)), t)?;
    ensure!(recreated["version"] != delete[0]["version"]);
    ensure!(rpc(g, "object.batch", only, peer)?["versions"] == json!([]));
    deny(
        g,
        "object.batch",
        batch(
            &[add(&current[0], json!({"data":5})), current[1].clone()],
            &[],
        )?,
        t,
        409,
    )?;
    ensure!(read()? == json!([current[0], recreated]));
    ensure!(rpc(g, "wallet.get", json!({}), t)? == json!({"coins":0}));
    let data = json!([null, 0.5, 9007199254740991u64]);
    let modified: Vec<_> = array(&read()?)?
        .iter()
        .map(|r| add(r, json!({"data":data})))
        .collect();
    let lost = batch(&modified, &[])?;
    {
        let body = serde_json::to_vec(&lost)?;
        let mut socket = game::connect(g.port)?;
        write!(
            socket,
            "POST /v1/rpc/object.batch HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {t}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            g.port,
            body.len()
        )?;
        socket.write_all(&body)?;
        // A reply starts after commit. Drop before reading even the status.
        let mut prefix = [0];
        socket.read_exact(&mut prefix)?;
        ensure!(prefix == *b"H");
    }
    let committed = read()?;
    ensure!(array(&committed)?.iter().all(|r| r["data"] == data));
    durable(s, &owner)?;
    Ok(State {
        owner,
        lost,
        committed,
    })
}
pub(super) fn after(s: &Suite, g: &Game, state: State) -> Result<()> {
    let State {
        owner,
        lost,
        committed,
    } = state;
    let new = login(g, &owner)?;
    let t = token(&new)?;
    let read = || {
        rpc(
            g,
            "object.get_many",
            json!({"owner_id":owner["id"],"names":["b","a"]}),
            t,
        )
    };
    ensure!(read()?["items"] == committed);
    let receipt = rpc(g, "object.batch", lost.clone(), t)?;
    ensure!(receipt == json!({"request_id":lost["request_id"],"versions":versions(&committed)?}));
    ensure!(read()?["items"] == committed);
    durable(s, &owner)?;
    println!("Lost batch response, restart and durable receipt OK");
    Ok(())
}
