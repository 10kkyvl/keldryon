use super::*;

async fn upgrade(
    addr: SocketAddr,
    auth: &str,
    after: Option<&str>,
) -> std::result::Result<Socket, u16> {
    let mut req = format!("ws://{addr}/v2/ws").into_client_request().unwrap();
    req.headers_mut()
        .insert("authorization", auth.parse().unwrap());
    if let Some(after) = after {
        req.headers_mut()
            .insert("X-Keldryon-After", after.parse().unwrap());
    }
    let stream = TcpStream::connect(addr).await.unwrap();
    match client_async(req, stream).await {
        Ok((ws, _)) => Ok(ws),
        Err(Error::Http(reply)) => Err(reply.status().as_u16()),
        Err(_) => panic!("unexpected transport failure"),
    }
}

async fn fresh(addr: SocketAddr) -> Result<Player> {
    let ticket = guest(addr).await?;
    let ws = upgrade(addr, &format!("Bearer {ticket}"), None)
        .await
        .map_err(|_| "v2 upgrade failed")?;
    let mut p = Player { ws, id: 0 };
    p.id = p.event("hello").await?["id"].as_u64().ok_or("missing id")?;
    Ok(p)
}

fn auth(event: &Value) -> String {
    let token = event["resume"].as_str().unwrap();
    assert!(token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()));
    format!("Resume {token}")
}

async fn stop(mut p: Player) -> Result<()> {
    p.ws.close(None).await.map_err(|_| "close failed")?;
    assert!(matches!(p.ws.next().await, Some(Ok(Message::Close(_)))));
    Ok(())
}

async fn send(p: &mut Player, room: &str, seq: u64, cursor: u64) -> Result<Value> {
    let text = format!("step {cursor}");
    p.send(json!({"op":"say","room":room,"text":text,"seq":seq}))
        .await?;
    let expected =
        json!({"event":"message","room":room,"from":p.id,"text":text,"seq":seq,"cursor":cursor});
    assert!(p.event("message").await? == expected);
    Ok(expected)
}

#[tokio::test]
async fn v2_resume_replays_one_window_once_and_flags_a_gap() {
    exercise(2, async |addr| {
        let mut host = fresh(addr).await?;
        let mut reader = fresh(addr).await?;
        let room = host.create().await?;
        send(&mut host, &room, 1, 1).await?;
        reader.send(json!({"op":"join","room":room})).await?;
        let joined = reader.event("joined").await?;
        let proof = auth(&joined);
        assert!(joined["cursor"] == 1 && joined["next"] == 1);
        let id = reader.id;
        assert_eq!(upgrade(addr, &proof, Some("1")).await.err(), Some(409));
        let accepted = send(&mut reader, &room, 1, 2).await?;
        assert!(host.event("message").await? == accepted);
        stop(reader).await?;
        for bad in [None, Some("0"), Some("3"), Some("-1"), Some("+1")] {
            assert_eq!(upgrade(addr, &proof, bad).await.err(), Some(400));
        }
        let mut expected = Vec::new();
        for seq in 2..=9 {
            expected.push(send(&mut host, &room, seq, seq + 1).await?);
        }
        let (first, second) = tokio::join!(
            upgrade(addr, &proof, Some("2")),
            upgrade(addr, &proof, Some("2"))
        );
        let ws = match (first, second) {
            (Ok(ws), Err(401 | 409)) | (Err(401 | 409), Ok(ws)) => ws,
            _ => return Err("expected exactly one successful resume"),
        };
        let mut reader = Player { ws, id };
        let resumed = reader.event("resumed").await?;
        assert!(
            resumed["room"] == room
                && resumed["id"] == id
                && resumed["next"] == 2
                && resumed["cursor"] == 10
                && resumed["gap"] == false
        );
        assert!(auth(&resumed) != proof);
        assert_eq!(upgrade(addr, &proof, Some("2")).await.err(), Some(401));
        expected.push(send(&mut host, &room, 10, 11).await?);
        for packet in expected {
            assert!(reader.event("message").await? == packet);
        }
        for seq in [0, 1, 3] {
            reader
                .send(json!({"op":"say","room":room,"text":"retry","seq":seq}))
                .await?;
            assert!(reader.event("error").await?["code"] == "invalid_sequence");
        }
        for bad in [
            json!({"op":"say","room":room,"text":"missing"}),
            json!({"op":"say","room":room,"text":"null","seq":null}),
            json!({"op":"say","room":room,"text":"forged","seq":2,"from":host.id}),
        ] {
            reader.send(bad).await?;
            assert!(reader.event("error").await?["code"] == "invalid_command");
        }
        let accepted = send(&mut reader, &room, 2, 12).await?;
        assert!(host.event("message").await? == accepted);
        drop(reader);
        for seq in 11..=19 {
            send(&mut host, &room, seq, seq + 2).await?;
        }
        let ws = upgrade(addr, &auth(&resumed), Some("12"))
            .await
            .map_err(|_| "gap resume failed")?;
        let mut reader = Player { ws, id };
        let gap = reader.event("resumed").await?;
        assert!(gap["gap"] == true && gap["cursor"] == 21 && gap["next"] == 3);
        let next = send(&mut host, &room, 20, 22).await?;
        assert!(reader.event("message").await? == next);
        reader.send(json!({"op":"leave"})).await?;
        reader.event("left").await?;
        assert_eq!(
            upgrade(addr, &auth(&gap), Some("22")).await.err(),
            Some(401)
        );
        host.send(json!({"op":"leave"})).await?;
        host.event("left").await?;
        reader.send(json!({"op":"join","room":room})).await?;
        assert!(reader.event("error").await?["code"] == "no_room");
        Ok(Duration::ZERO)
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn v2_new_room_and_reentry_cannot_replay_former_history() {
    exercise(1, async |addr| {
        let mut host = fresh(addr).await?;
        let mut reader = fresh(addr).await?;
        let mut legacy = Player::new(addr).await?;
        let room = host.create().await?;
        legacy.send(json!({"op":"join","room":room})).await?;
        assert!(legacy.event("error").await?["code"] == "no_room");
        let other = legacy.create().await?;
        reader.send(json!({"op":"join","room":other})).await?;
        assert!(reader.event("error").await?["code"] == "no_room");
        legacy
            .send(json!({"op":"say","room":other,"text":"bad","seq":1}))
            .await?;
        assert!(legacy.event("error").await?["code"] == "invalid_command");
        legacy.say(&other, "control").await?;
        let old_id = legacy.id;
        stop(legacy).await?;
        let legacy = Player::new(addr).await?;
        assert_ne!(legacy.id, old_id);

        reader.send(json!({"op":"join","room":room})).await?;
        let old = auth(&reader.event("joined").await?);
        reader.send(json!({"op":"leave"})).await?;
        reader.event("left").await?;
        send(&mut host, &room, 1, 1).await?;
        reader.send(json!({"op":"create"})).await?;
        let different = reader.event("joined").await?;
        assert!(different["room"] != room && different["cursor"] == 0);
        let code = different["room"].as_str().unwrap();
        send(&mut reader, code, 1, 1).await?;
        reader.send(json!({"op":"leave"})).await?;
        reader.event("left").await?;
        reader.send(json!({"op":"join","room":room})).await?;
        let joined = reader.event("joined").await?;
        assert!(joined["cursor"] == 1 && joined["next"] == 1);
        let id = reader.id;
        stop(reader).await?;
        for proof in [old, auth(&different)] {
            assert_eq!(upgrade(addr, &proof, Some("0")).await.err(), Some(401));
        }
        assert_eq!(
            upgrade(addr, &auth(&joined), Some("0")).await.err(),
            Some(400)
        );
        let ws = upgrade(addr, &auth(&joined), Some("1"))
            .await
            .map_err(|_| "new resume failed")?;
        let mut reader = Player { ws, id };
        let resumed = reader.event("resumed").await?;
        assert!(resumed["cursor"] == 1 && resumed["gap"] == false);
        let next = send(&mut reader, &room, 1, 2).await?;
        assert!(host.event("message").await? == next);
        Ok(Duration::ZERO)
    })
    .await
    .unwrap();
}
