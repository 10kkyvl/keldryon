use super::*;
use crate::rooms::{Hub, SESSION_TTL};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    client: usize,
    send: Option<Value>,
    expect: Value,
}

fn steps() -> Result<Vec<Step>> {
    serde_json::from_str(include_str!("../../fixtures/v1/room.json"))
        .map_err(|_| "invalid v1 fixture")
}

#[derive(Default)]
struct Bindings {
    ids: HashMap<u64, u64>,
    rooms: HashMap<String, String>,
}

impl Bindings {
    fn expand(&self, packet: &mut Value) -> Result<()> {
        if let Some(alias) = packet["room"].as_str() {
            packet["room"] = json!(self.rooms.get(alias).ok_or("unbound room")?);
        }
        for key in ["id", "from"] {
            if let Some(alias) = packet[key].as_u64() {
                packet[key] = json!(self.ids.get(&alias).ok_or("unbound guest")?);
            }
        }
        Ok(())
    }
}

async fn replay(mut next: impl AsyncFnMut(usize, Option<String>) -> Result<Message>) -> Result<()> {
    let mut names = Bindings::default();
    for (index, step) in steps()?.into_iter().enumerate() {
        let Step {
            client,
            send,
            mut expect,
        } = step;
        if !(1..=3).contains(&client) {
            return Err("unknown fixture client");
        }
        let creates = send.as_ref().is_some_and(|v| v["op"] == "create");
        let command = match send {
            Some(Value::String(raw)) => Some(raw),
            Some(mut packet @ Value::Object(_)) => {
                names.expand(&mut packet)?;
                Some(packet.to_string())
            }
            Some(_) => return Err("expected a command object or raw string"),
            None => None,
        };
        let Message::Text(raw) = next(client - 1, command).await? else {
            return Err("expected text event");
        };
        let event: Value = serde_json::from_str(&raw).map_err(|_| "invalid event")?;
        if expect["event"] == "hello" {
            let id = event["id"].as_u64().ok_or("missing guest ID")?;
            assert!(expect["id"] == client);
            assert!(!names.ids.values().any(|other| *other == id));
            assert!(names.ids.insert(client as u64, id).is_none());
        }
        if creates && expect["event"] == "joined" {
            let alias = expect["room"].as_str().ok_or("missing room alias")?;
            let room = event["room"].as_str().ok_or("missing room code")?;
            assert!(!room.is_empty() && !names.rooms.values().any(|other| other == room));
            assert!(
                names
                    .rooms
                    .insert(alias.to_owned(), room.to_owned())
                    .is_none()
            );
        }
        names.expand(&mut expect)?;
        // Keep dynamic identifiers and message contents out of failure output.
        assert!(event == expect, "v1 event mismatch at step {}", index + 1);
    }
    Ok(())
}

#[tokio::test]
async fn decoder() -> Result<()> {
    let hub = Hub::default();
    let until = tokio::time::Instant::now() + SESSION_TTL;
    let mut peers = [
        hub.connect(until)?,
        hub.connect(until)?,
        hub.connect(until)?,
    ];
    replay(async |i, command| {
        let peer = &mut peers[i];
        if let Some(raw) = command {
            peer.receive(&raw);
        }
        peer.rx
            .try_recv()
            .map(|item| item.message)
            .ok_or("missing decoder event")
    })
    .await?;
    assert!(peers.iter().all(|peer| peer.rx.is_empty()));
    drop(peers);
    assert!(hub.state().empty());
    Ok(())
}

#[tokio::test]
async fn websocket() -> Result<()> {
    // The second pass gets different IDs on the same server.
    exercise(2, async |addr| {
        let mut peers = Vec::new();
        for _ in 0..3 {
            peers.push(open(addr, &guest(addr).await?).await?);
        }
        replay(async |i, command| {
            let ws = &mut peers[i];
            if let Some(raw) = command {
                ws.send(Message::text(raw))
                    .await
                    .map_err(|_| "send failed")?;
            }
            ws.next()
                .await
                .and_then(|frame| frame.ok())
                .ok_or("missing socket event")
        })
        .await?;
        Ok(Duration::ZERO)
    })
    .await?;
    Ok(())
}

#[test]
fn documented_packets() -> Result<()> {
    let steps = steps()?;
    let protocol = include_str!("../../docs/protocol.md");
    let mut examples = protocol
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| s.starts_with('{'))
        .peekable();
    assert!(examples.peek().is_some());
    for raw in examples {
        let packet: Value = serde_json::from_str(raw).map_err(|_| "invalid protocol example")?;
        assert!(
            steps
                .iter()
                .any(|step| step.send.as_ref() == Some(&packet) || step.expect == packet),
            "protocol example missing from v1 fixture"
        );
    }
    Ok(())
}
