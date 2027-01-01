//! Exercise a short replay, a duplicate and a gap on a local v2 listener.
use keldryon_sdk::{
    Error, ResumableCommand as Command, ResumableEvent as Event, ResumableGuest,
    ResumableRejection, ResumeInfo,
};
use std::{
    env, thread,
    time::{Duration, Instant},
};

fn restore(guest: &mut ResumableGuest) -> Result<ResumeInfo, Error> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match guest.resume() {
            Err(e) if e.code == "still_connected" && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10))
            }
            result => return result,
        }
    }
}

fn message(room: &str, from: i64, seq: i64, cursor: i64) -> Event {
    Event::Message {
        room: room.into(),
        from,
        text: seq.to_string(),
        seq,
        cursor,
    }
}

fn send(host: &mut ResumableGuest, room: &str, seq: i64) -> Result<(), Error> {
    host.send(Command::Say {
        room,
        text: &seq.to_string(),
        seq,
    })?;
    assert_eq!(host.recv()?, message(room, host.id(), seq, seq + 1));
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = env::var("PORT")?.parse()?;
    let mut host = ResumableGuest::connect(port)?;
    let mut peer = ResumableGuest::connect(port)?;
    let id = peer.id();
    assert_ne!(id, host.id());
    host.send(Command::Create)?;
    let Event::Joined {
        room,
        cursor: 0,
        next: 1,
    } = host.recv()?
    else {
        return Err("create failed".into());
    };
    peer.send(Command::Join { room: &room })?;
    assert_eq!(
        peer.recv()?,
        Event::Joined {
            room: room.clone(),
            cursor: 0,
            next: 1
        }
    );
    peer.send(Command::Say {
        room: &room,
        text: "1",
        seq: 1,
    })?;
    assert_eq!(host.recv()?, message(&room, id, 1, 1));
    // Interrupt the sender before it consumes its own echo.

    peer.close()?;
    for seq in 1..=2 {
        send(&mut host, &room, seq)?;
    }
    assert_eq!(
        restore(&mut peer)?,
        ResumeInfo {
            gap: false,
            cursor: 3,
            next: 2
        }
    );
    assert_eq!(peer.id(), id);
    assert_eq!(peer.recv()?, message(&room, id, 1, 1));
    for seq in 1..=2 {
        assert_eq!(peer.recv()?, message(&room, host.id(), seq, seq + 1));
    }
    peer.send(Command::Say {
        room: &room,
        text: "1",
        seq: 1,
    })?;
    assert_eq!(
        peer.recv()?,
        Event::Error {
            code: ResumableRejection::InvalidSequence
        }
    );

    peer.close()?;
    for seq in 3..=11 {
        send(&mut host, &room, seq)?;
    }
    assert_eq!(
        restore(&mut peer)?,
        ResumeInfo {
            gap: true,
            cursor: 12,
            next: 2
        }
    );
    assert_eq!(peer.id(), id);
    // A game would request a new state snapshot before applying live events.
    send(&mut host, &room, 12)?;
    assert_eq!(peer.recv()?, message(&room, host.id(), 12, 13));
    peer.send(Command::Leave)?;
    assert_eq!(peer.recv()?, Event::Left);
    peer.close()?;
    let rejected = peer.resume().unwrap_err();
    assert_eq!((rejected.status, rejected.code), (0, "invalid_resume"));
    let mut other = ResumableGuest::connect(port)?;
    assert_ne!(other.id(), id);
    other.send(Command::Join { room: &room })?;
    assert_eq!(
        other.recv()?,
        Event::Joined {
            room,
            cursor: 13,
            next: 1
        }
    );
    other.send(Command::Leave)?;
    assert_eq!(other.recv()?, Event::Left);
    other.close()?;
    host.send(Command::Leave)?;
    assert_eq!(host.recv()?, Event::Left);
    host.close()?;
    println!("resume=ok");
    Ok(())
}
