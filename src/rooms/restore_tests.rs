use super::*;
use serde_json::Value;
use tokio::time::advance;

fn event(guest: &Client, name: &str) -> Value {
    let item = guest.rx.try_recv().expect("missing event");
    let event: Value = serde_json::from_str(item.message.to_text().unwrap()).unwrap();
    assert!(event["event"] == name);
    event
}

fn guest(hub: &Hub) -> Client {
    let guest = hub.open(Instant::now() + SESSION_TTL, true).unwrap();
    event(&guest, "hello");
    guest
}

fn create(hub: &Hub) -> (Client, String, String) {
    let guest = guest(hub);
    guest.receive(r#"{"op":"create"}"#);
    let joined = event(&guest, "joined");
    assert!(joined["cursor"] == 0 && joined["next"] == 1);
    (
        guest,
        joined["room"].as_str().unwrap().to_owned(),
        joined["resume"].as_str().unwrap().to_owned(),
    )
}

fn join(hub: &Hub, room: &str) -> (Client, String) {
    let guest = guest(hub);
    guest.receive(&json!({"op":"join","room":room}).to_string());
    let proof = event(&guest, "joined")["resume"]
        .as_str()
        .unwrap()
        .to_owned();
    (guest, proof)
}

fn say(guest: &Client, room: &str, seq: u64, text: &str) {
    guest.receive(&json!({"op":"say","room":room,"text":text,"seq":seq}).to_string());
}

#[tokio::test(start_paused = true)]
async fn reservation_expires_without_traffic_and_never_extends_session() {
    let hub = Hub::default();
    let start = Instant::now();
    let (host, _, proof) = create(&hub);
    drop(host);
    assert!(hub.state().only_reservations());
    advance(Duration::from_millis(14_999)).await;
    let pending = hub.claim(&proof, 0).unwrap();
    advance(Duration::from_millis(1)).await;
    assert_eq!(pending.finish().err(), Some("invalid_resume"));
    assert!(hub.state().empty());

    let (host, _, proof) = create(&hub);
    drop(host);
    advance(Duration::from_secs(15)).await;
    hub.state().sweep(Instant::now());
    assert!(hub.state().empty());
    assert_eq!(hub.claim(&proof, 0).err(), Some("invalid_resume"));

    let (host, room, proof) = create(&hub);
    advance(Duration::from_secs(890)).await;
    drop(host);
    advance(Duration::from_millis(9_999)).await;
    let (current, expires_at) = hub.claim(&proof, 0).unwrap().finish().unwrap();
    assert_eq!(expires_at, start + Duration::from_secs(930));
    let proof = event(&current, "resumed")["resume"]
        .as_str()
        .unwrap()
        .to_owned();
    say(&current, &room, 1, "alive");
    event(&current, "message");
    drop(current);
    advance(Duration::from_millis(1)).await;
    assert_eq!(hub.claim(&proof, 1).err(), Some("invalid_resume"));
    assert!(hub.state().empty());
}

#[test]
fn stale_transport_and_cancelled_upgrade_never_take_the_seat() {
    let hub = Hub::default();
    let (host, room, proof) = create(&hub);
    let (control, _) = join(&hub, &room);
    assert_eq!(hub.claim(&proof, 0).err(), Some("still_connected"));
    hub.state().disconnect(host.id, &host.rx, Instant::now());
    let pending = hub.claim(&proof, 0).unwrap();
    assert_eq!(hub.claim(&proof, 0).err(), Some("still_connected"));
    drop(pending);
    let pending = hub.claim(&proof, 0).unwrap();
    say(&control, &room, 1, "during upgrade");
    let accepted = event(&control, "message");
    let (current, _) = pending.finish().unwrap();
    let resumed = event(&current, "resumed");
    assert!(resumed["cursor"] == 1 && resumed["id"] == host.id && resumed["resume"] != proof);
    assert!(event(&current, "message") == accepted);
    say(&host, &room, 1, "stale");
    drop(host);
    assert_eq!(hub.claim(&proof, 0).err(), Some("invalid_resume"));
    say(&current, &room, 1, "control");
    let received = event(&control, "message");
    assert!(
        received["text"] == "control" && received["cursor"] == 2 && received["from"] == current.id
    );
    assert!(event(&current, "message") == received);
}

#[test]
fn failed_replay_returns_all_provisional_bytes_and_preserves_proof() {
    let hub = Hub::default();
    let (host, room, proof) = create(&hub);
    let (control, _) = join(&hub, &room);
    drop(host);
    say(&control, &room, 1, &"a".repeat(1024));
    let accepted = event(&control, "message");
    let claim = hub.claim(&proof, 0).unwrap();
    let budget = hub.state().rooms[&room].budget.clone();
    // Force the resumed header to fit, then fail the first replay enqueue.
    let held = budget
        .clone()
        .try_acquire_many_owned((ROOM_BYTES - 512) as u32)
        .unwrap();
    assert_eq!(claim.finish().err(), Some("unavailable"));
    assert_eq!(budget.available_permits(), 512);
    assert_eq!(hub.claim(&proof, 0).err(), Some("unavailable"));
    drop(held);
    let (current, _) = hub.claim(&proof, 0).unwrap().finish().unwrap();
    event(&current, "resumed");
    assert!(event(&current, "message") == accepted);
    assert_eq!(budget.available_permits(), ROOM_BYTES);
}

#[test]
fn exact_replay_byte_window_then_gap_after_one_extra_byte() {
    let hub = Hub::default();
    let (control, room, _) = create(&hub);
    let (reader, proof) = join(&hub, &room);
    drop(reader);
    let mut expected = Vec::new();
    // A control character uses six bytes on the wire. Fill the window
    // with four 3072-byte messages, then add one extra byte to the fifth.
    for seq in 1..=4 {
        let text = padded_text(&control, &room, seq, 3072);
        say(&control, &room, seq, &text);
        let message = event(&control, "message");
        assert_eq!(message.to_string().len(), 3072);
        expected.push(message);
    }
    let (current, _) = hub.claim(&proof, 0).unwrap().finish().unwrap();
    let resumed = event(&current, "resumed");
    assert!(resumed["gap"] == false && resumed["cursor"] == 4);
    for message in &expected {
        assert!(&event(&current, "message") == message);
    }
    assert!(current.rx.is_empty());
    drop(current);
    let proof = resumed["resume"].as_str().unwrap();
    let text = padded_text(&control, &room, 5, 3073);
    say(&control, &room, 5, &text);
    event(&control, "message");
    let (current, _) = hub.claim(proof, 1).unwrap().finish().unwrap();
    let resumed = event(&current, "resumed");
    assert!(resumed["gap"] == true && resumed["cursor"] == 5 && current.rx.is_empty());
    drop(current);
    let proof = resumed["resume"].as_str().unwrap();
    assert_eq!(hub.claim(proof, 4).err(), Some("invalid_cursor"));
}

fn padded_text(control: &Client, room: &str, seq: u64, len: usize) -> String {
    let overhead =
        json!({"event":"message","from":control.id,"room":room,"seq":seq,"cursor":seq,"text":""})
            .to_string()
            .len();
    let bytes = len - overhead;
    "\u{1}".repeat(bytes / 6) + &"a".repeat(bytes % 6)
}

#[tokio::test(start_paused = true)]
async fn reserved_seat_counts_until_release_then_its_proof_is_dead() {
    let hub = Hub::default();
    let (host, room, proof) = create(&hub);
    drop(host);
    let active: Vec<_> = (1..8).map(|_| join(&hub, &room).0).collect();
    let extra = guest(&hub);
    let join = json!({"op":"join","room":room}).to_string();
    extra.receive(&join);
    assert!(event(&extra, "error")["code"] == "room_full");
    advance(Duration::from_secs(15)).await;
    extra.receive(&join);
    event(&extra, "joined");
    assert_eq!(hub.claim(&proof, 0).err(), Some("invalid_resume"));
    for client in active.into_iter().chain([extra]) {
        client.receive(r#"{"op":"leave"}"#);
        event(&client, "left");
    }
    assert!(hub.state().empty());
}

#[test]
fn lost_echo_replays_once_and_retry_does_not_resend() {
    let hub = Hub::default();
    let (sender, room, proof) = create(&hub);
    let (control, _) = join(&hub, &room);
    say(&sender, &room, 1, "first");
    let accepted = event(&control, "message");
    drop(sender);
    let (current, _) = hub.claim(&proof, 0).unwrap().finish().unwrap();
    let resumed = event(&current, "resumed");
    assert!(resumed["cursor"] == 1 && resumed["next"] == 2);
    assert!(event(&current, "message") == accepted);
    say(&current, &room, 1, "first");
    assert!(event(&current, "error")["code"] == "invalid_sequence");
    say(&current, &room, 2, "second");
    let next = event(&control, "message");
    assert!(next["cursor"] == 2 && next["text"] == "second");
    assert!(event(&current, "message") == next);
    assert!(control.rx.is_empty() && current.rx.is_empty());
}
