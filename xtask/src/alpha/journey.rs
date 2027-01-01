//! Both accounts, the social graph and the game must survive the restart.
use super::*;
pub(super) struct State {
    owner: Value,
    pub guest: Value,
    group: Value,
    lobby: Value,
    key: Value,
    turn: Value,
    saved: Value,
}
pub(super) fn begin(g: &Game) -> Result<State> {
    let owner = g.register()?;
    let a = token(&owner)?;
    let saved = rpc(
        g,
        "profile.put",
        json!({"owner_id":owner["id"],"version":0,"data":{"level":7}}),
        a,
    )?;
    ensure!(saved["version"].as_u64().unwrap_or(0) > 0 && saved["data"] == json!({"level":7}));
    let guest = g.register()?;
    let b = token(&guest)?;
    rpc(g, "friend.request", json!({"player_id":guest["id"]}), a)?;
    rpc(g, "friend.accept", json!({"player_id":owner["id"]}), b)?;
    let group = rpc(g, "group.create", json!({"name":"First pair"}), a)?;
    rpc(
        g,
        "group.invite",
        add(&group, json!({"player_id":guest["id"]})),
        a,
    )?;
    rpc(g, "group.accept", group.clone(), b)?;
    rpc(g, "chat.send", add(&group, json!({"text":"Play?"})), a)?;
    let lobby = rpc(g, "lobby.create", json!({"capacity":2}), a)?;
    rpc(
        g,
        "lobby.invite",
        add(&lobby, json!({"account_id":guest["id"]})),
        a,
    )?;
    rpc(g, "lobby.join", lobby.clone(), b)?;
    let key = rpc(g, "lobby.start", lobby.clone(), a)?;
    for t in [a, b] {
        rpc(g, "match.ready", add(&key, json!({"accept":true})), t)?;
    }
    let turn = rpc(g, "match.move", add(&key, json!({"version":0,"take":3})), a)?;
    ensure!(turn["turn_id"] == guest["id"]);
    Ok(State {
        owner,
        guest,
        group,
        lobby,
        key,
        turn,
        saved,
    })
}
pub(super) fn resume(s: &Suite, g: &Game, state: &State) -> Result<()> {
    let State {
        owner,
        guest,
        group,
        lobby,
        key,
        turn,
        saved,
    } = state;
    let new = login(g, owner)?;
    let (a, b) = (token(&new)?, token(guest)?);
    let profile = json!({"owner_id":owner["id"]});
    ensure!(rpc(g, "profile.get", profile.clone(), a)? == *saved);
    ensure!(rpc(g, "lobby.current", json!({}), a)? == *lobby);
    ensure!(rpc(g, "lobby.heartbeat", lobby.clone(), b)?["present"] == true);
    ensure!(
        rpc(g, "chat.list", group.clone(), b)?["messages"]
            .as_array()
            .and_then(|r| r.last())
            .context("No chat messages")?["text"]
            == "Play?"
    );
    ensure!(rpc(g, "match.get", key.clone(), a)? == *turn);
    for (i, take) in [2, 3, 2, 1, 1].into_iter().enumerate() {
        let body = add(key, json!({"version":i+1,"take":take}));
        let result = rpc(g, "match.move", body.clone(), [b, a][i % 2])?;
        if i == 4 {
            ensure!(result["state"] == "finished" && result["winner_id"] == guest["id"]);
            deny(g, "match.move", body, b, 409)?;
        }
    }
    for (t, coins) in [(a, 0), (b, 10)] {
        ensure!(rpc(g, "wallet.get", json!({}), t)? == json!({"coins":coins}));
    }
    ensure!(rpc(g, "leaderboard.me", json!({}), b)?["score"] == 1);
    let history = rpc(g, "wallet.history", json!({}), b)?;
    ensure!(
        history["items"].as_array().is_some_and(|r| r.len() == 1)
            && history["items"][0]["match_id"] == key["match_id"]
    );
    println!("Restored group, lobby and active match with admin disabled, one reward OK");
    deny(
        g,
        "profile.get",
        profile.clone(),
        token(&g.register()?)?,
        403,
    )?;
    s.sql(&format!(
        "UPDATE keldryon.sessions SET expires_at=clock_timestamp() WHERE account_id={}",
        owner["id"]
    ))?;
    deny(g, "profile.get", profile, a, 401)?;
    Ok(())
}
