//! Run against a local guest listener. No database is required.
//! Pass `--idle` to verify a seven-second pause while the host waits for a peer.
use keldryon_sdk::{Guest, GuestCommand, GuestEvent, GuestRejection};
use std::{env, error, thread, time::Duration};

fn main() -> Result<(), Box<dyn error::Error>> {
    let port = env::var("PORT")?.parse()?;
    let mut host = Guest::connect(port)?;
    let mut peer = Guest::connect(port)?;
    if host.id() == peer.id() {
        return Err("duplicate guest identity".into());
    }
    host.send(GuestCommand::Create)?;
    let GuestEvent::Joined { room } = host.recv()? else {
        return Err("create failed".into());
    };
    peer.send(GuestCommand::Join { room: &room })?;
    if peer.recv()? != (GuestEvent::Joined { room: room.clone() }) {
        return Err("join failed".into());
    }
    if env::args().nth(1).as_deref() == Some("--idle") {
        let ready = GuestEvent::Message {
            room: room.clone(),
            from: peer.id(),
            text: "ready".into(),
        };
        let received = thread::scope(|scope| -> Result<_, Box<dyn error::Error>> {
            let sender = scope.spawn(|| {
                thread::sleep(Duration::from_secs(7));
                peer.send(GuestCommand::Say {
                    room: &room,
                    text: "ready",
                })
            });
            let received = host.recv();
            sender.join().map_err(|_| "sender stopped")??;
            Ok(received?)
        })?;
        if received != ready || peer.recv()? != ready {
            return Err("delivery after pause failed".into());
        }
    }
    host.send(GuestCommand::Say {
        room: &room,
        text: "hello",
    })?;
    let expected = GuestEvent::Message {
        room: room.clone(),
        from: host.id(),
        text: "hello".into(),
    };
    if host.recv()? != expected || peer.recv()? != expected {
        return Err("delivery failed".into());
    }
    peer.send(GuestCommand::Leave)?;
    if peer.recv()? != (GuestEvent::Left {}) {
        return Err("leave failed".into());
    }

    let previous = peer.id();
    peer.reconnect()?;
    peer.send(GuestCommand::Say {
        room: &room,
        text: "new identity",
    })?;
    if peer.id() == previous
        || peer.recv()?
            != (GuestEvent::Error {
                code: GuestRejection::NotMember,
            })
    {
        return Err("fresh identity check failed".into());
    }
    host.close()?;
    peer.close()?;
    peer.close()?;
    println!("guest=ok");
    Ok(())
}
