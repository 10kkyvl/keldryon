use super::*;

#[test]
fn slow_receiver_cannot_hold_more_than_16_kib() {
    let hub = Hub::default();
    let mut fast = hub.connect(Instant::now() + SESSION_TTL).unwrap();
    let mut slow = hub.connect(Instant::now() + SESSION_TTL).unwrap();
    fast.receive(r#"{"op":"create"}"#);
    let room = hub.state().rooms.keys().next().unwrap().clone();
    hub.state().enter(slow.id, room.clone()).unwrap();
    for guest in [&mut fast, &mut slow] {
        guest.rx.try_recv().unwrap();
        guest.rx.try_recv().unwrap();
    }
    // Each decoded character encodes as a six-byte JSON escape. The input
    // fits in a single 4096-byte frame, the fifth delivery exceeds 16 KiB.
    for i in 0..5 {
        let text = format!("{i}{}", "\u{1}".repeat(600));
        fast.receive(&json!({"op":"say","room":room,"text":text}).to_string());
        let message = fast.rx.try_recv().unwrap().message;
        assert!(
            serde_json::from_str::<serde_json::Value>(message.to_text().unwrap()).unwrap()["text"]
                == text
        );
    }
    assert_eq!(hub.state().rooms[&room].members.len(), 1);
}

fn drained_room(hub: &Hub, count: usize) -> (Vec<Client>, String, Budget) {
    let clients: Vec<_> = (0..count)
        .map(|_| hub.connect(Instant::now() + SESSION_TTL).unwrap())
        .collect();
    clients[0].receive(r#"{"op":"create"}"#);
    let room = hub.state().peers[&clients[0].id].room.clone().unwrap();
    let budget = hub.state().rooms[&room].budget.clone();
    for client in &clients[1..] {
        hub.state().enter(client.id, room.clone()).unwrap();
    }
    for client in &clients {
        client.rx.try_recv().unwrap();
        client.rx.try_recv().unwrap();
    }
    assert_eq!(budget.available_permits(), 96 * 1024);
    (clients, room, budget)
}

fn send(client: &Client, room: &str, index: u8, len: usize) {
    let overhead = json!({"event":"message","from":client.id,"room":room,"text":""})
        .to_string()
        .len();
    let bytes = len - overhead - 3;
    let text = format!(
        "{index}Я{}{}",
        "\u{1}".repeat(bytes / 6),
        "a".repeat(bytes % 6)
    );
    let cmd = json!({"op":"say","room":room,"text":text}).to_string();
    assert!(cmd.len() <= 4096);
    client.receive(&cmd);
}

fn receive(client: &Client, index: u8, len: usize) -> queue::Delivery {
    let item = client.rx.try_recv().unwrap();
    assert_eq!(item.message.len(), len);
    let value: serde_json::Value = serde_json::from_str(item.message.to_text().unwrap()).unwrap();
    assert!(
        value["text"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{index}Я"))
    );
    item
}

#[test]
fn peer_byte_boundary_counts_in_flight_until_cancelled() {
    let hub = Hub::default();
    let (mut clients, room, budget) = drained_room(&hub, 2);
    let mut slow = clients.pop().unwrap();
    let fast = &clients[0];
    send(fast, &room, 1, 4096);
    receive(fast, 1, 4096);
    let in_flight = receive(&slow, 1, 4096);
    for i in 2..=4 {
        send(fast, &room, i, 4096);
        receive(fast, i, 4096);
    }
    assert_eq!(budget.available_permits(), ROOM_BYTES - 16 * 1024);
    assert!(
        hub.state().peers[&slow.id]
            .tx
            .as_ref()
            .unwrap()
            .push(Message::text("a"), Some(&budget))
            .is_err()
    );
    assert_eq!(budget.available_permits(), ROOM_BYTES - 16 * 1024);
    send(fast, &room, 5, 120);
    receive(fast, 5, 120);
    assert_eq!(slow.closed.try_recv(), Ok(()));
    assert!(slow.rx.is_empty());
    drop(slow);
    assert_eq!(budget.available_permits(), ROOM_BYTES - 4096);
    drop(in_flight);
    assert_eq!(budget.available_permits(), ROOM_BYTES);
    let newcomer = hub.connect(Instant::now() + SESSION_TTL).unwrap();
    hub.state().enter(newcomer.id, room.clone()).unwrap();
    newcomer.rx.try_recv().unwrap();
    newcomer.rx.try_recv().unwrap();
    send(fast, &room, 6, 4096);
    receive(fast, 6, 4096);
    receive(&newcomer, 6, 4096);
    assert_eq!(budget.available_permits(), ROOM_BYTES);
}

#[test]
fn room_byte_boundary_sheds_backlog_only_and_does_not_charge_other_rooms() {
    let hub = Hub::default();
    let (clients, room, budget) = drained_room(&hub, 8);
    let (control, other, other_budget) = drained_room(&hub, 2);
    let fast = &clients[0];
    for i in 1..=3 {
        send(fast, &room, i, 4000);
        receive(fast, i, 4000);
    }
    // Seven queued copies of 12,000 bytes and eight of 1,788 fill 96 KiB exactly.
    send(fast, &room, 4, 1788);
    assert_eq!(budget.available_permits(), 0);
    assert!(
        hub.state().peers[&fast.id]
            .tx
            .as_ref()
            .unwrap()
            .push(Message::text("a"), Some(&budget))
            .is_err()
    );
    assert_eq!(other_budget.available_permits(), ROOM_BYTES);
    send(&control[0], &other, 1, 4096);
    for client in &control {
        receive(client, 1, 4096);
    }
    assert_eq!(other_budget.available_permits(), ROOM_BYTES);
    receive(fast, 4, 1788);
    send(fast, &room, 5, 224);
    receive(fast, 5, 224);
    let mut survivors = 0;
    for client in &clients[1..] {
        if client.rx.is_empty() {
            continue;
        }
        survivors += 1;
        for i in 1..=3 {
            receive(client, i, 4000);
        }
        receive(client, 4, 1788);
        receive(client, 5, 224);
    }
    assert_eq!(survivors, 6);
    assert_eq!(budget.available_permits(), ROOM_BYTES);
    drop((clients, control));
    assert!(hub.state().empty());
}

#[test]
fn encoded_queue_profile() {
    for v2 in [false, true] {
        for (text, size, deliveries) in [
            ("x".repeat(128), 208, 16),
            ("x".repeat(1024), 1104, 14),
            ("\u{1}".repeat(600), 3680, 4),
        ] {
            let hub = Hub::default();
            let host = hub.open(Instant::now() + SESSION_TTL, v2).unwrap();
            let mut slow = hub.open(Instant::now() + SESSION_TTL, v2).unwrap();
            host.receive(r#"{"op":"create"}"#);
            let room = hub.state().peers[&host.id].room.clone().unwrap();
            hub.state().enter(slow.id, room.clone()).unwrap();
            for guest in [&host, &slow] {
                guest.rx.try_recv().unwrap();
                guest.rx.try_recv().unwrap();
            }
            let budget = hub.state().rooms[&room].budget.clone();
            let mut charged = 0;
            for seq in 1..=deliveries + 1 {
                let mut cmd = json!({"op":"say","room":room,"text":text});
                if v2 {
                    cmd["seq"] = json!(seq);
                }
                host.receive(&cmd.to_string());
                let echo = host.rx.try_recv().unwrap();
                let payload = size
                    + if v2 {
                        19 + if seq > 9 { 2 } else { 0 }
                    } else {
                        0
                    };
                assert_eq!(echo.message.len(), payload);
                drop(echo);
                if seq <= deliveries {
                    charged += payload;
                    assert_eq!(budget.available_permits(), 96 * 1024 - charged);
                }
            }
            assert_eq!(slow.closed.try_recv(), Ok(()));
            assert!(slow.rx.is_empty());
            assert_eq!(budget.available_permits(), 96 * 1024);
            assert_eq!(hub.state().rooms[&room].members.len(), 1);
        }
    }
}
