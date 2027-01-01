//! Run this player in a read-only container with only a public test CA and ephemeral tickets.
mod wire;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::{self, Read};
use tungstenite::{Message, WebSocket, client::IntoClientRequest};
use wire::{Gateway, Tls};

fn channel(api: &Gateway, path: &str, token: &str) -> Result<WebSocket<Tls>> {
    let mut req = format!("wss://{}:{}{path}", api.host, api.port).into_client_request()?;
    req.headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse()?);
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_frame_size(Some(16384))
        .max_message_size(Some(16384));
    let (socket, _) = tungstenite::client::client_with_config(req, api.connect()?, Some(config))
        .map_err(|_| anyhow::anyhow!("WebSocket handshake failed"))?;
    Ok(socket)
}
fn read(socket: &mut WebSocket<Tls>) -> Result<Value> {
    let packet = socket.read()?;
    ensure!(packet.is_text(), "Missing text frame");
    Ok(serde_json::from_slice(&packet.into_data())?)
}

fn play(api: &Gateway, spec: &Value) -> Result<()> {
    if let Some(tickets) = spec["tickets"].as_array() {
        api.request("POST", "/v1/guest", None, b"", 404)?;
        ensure!(tickets.len() == 2, "Expected two tickets");
        let open = |i: usize| {
            channel(
                api,
                "/arena",
                tickets[i].as_str().context("Ticket missing")?,
            )
        };
        let mut first = open(0)?;
        let mut second = open(1)?;
        for (player, run) in [(&mut first, true), (&mut second, false)] {
            ensure!(read(player)?["ticks"] == 0, "Missing initial snapshot");
            player.send(Message::text(json!({"run":run}).to_string()))?;
        }
        for _ in 0..240 {
            let state = read(&mut first)?;
            ensure!(state == read(&mut second)?, "Diverged snapshots");
            if state["terminal"] == true {
                ensure!(state["winner_id"] == spec["winner"], "Unexpected winner");
                return Ok(());
            }
        }
        bail!("Missing terminal frame")
    }
    let post = |op: &str, data: Value, token: Option<&str>| -> Result<Value> {
        let response = api.request(
            "POST",
            &format!("/v1/rpc/{op}"),
            token,
            &serde_json::to_vec(&data)?,
            200,
        )?;
        Ok(serde_json::from_slice(&response)?)
    };
    let account = post("auth.register", json!({"name":spec["name"]}), None)?;
    let login = post(
        "auth.login",
        json!({"name":account["name"],"secret":account["secret"]}),
        None,
    )?;
    let token = Some(login["token"].as_str().context("Missing login token")?);
    post(
        "profile.put",
        json!({"owner_id":account["id"],"version":0,"data":{"level":1}}),
        token,
    )?;
    ensure!(
        post("profile.get", json!({"owner_id":account["id"]}), token)?["data"]
            == json!({"level":1}),
        "Profile mismatch"
    );
    let ticket = api.request("POST", "/v1/guest", None, b"", 201)?;
    let mut guest = channel(api, "/v1/ws", std::str::from_utf8(&ticket)?)?;
    ensure!(read(&mut guest)?["event"] == "hello", "Missing guest hello");
    guest.send(Message::text(r#"{"op":"create"}"#))?;
    ensure!(read(&mut guest)?["event"] == "joined", "Guest did not join");
    Ok(())
}

fn main() -> Result<()> {
    let spec: Value = serde_json::from_reader(io::stdin().take(16384))?;
    let api = Gateway::new(
        spec["ca"].as_str().context("Missing public CA")?.as_bytes(),
        spec["host"].as_str().context("Missing endpoint")?,
        spec["port"].as_u64().context("Missing port")?.try_into()?,
    )?;
    play(&api, &spec)?;
    println!("verified");
    Ok(())
}
