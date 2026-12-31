//! Disposable account only. In memory we simulate an interrupted storage write.
//! A game must store the complete record atomically in protected durable storage.
use keldryon_sdk::*;
use std::{env, error, io};

fn main() -> Result<(), Box<dyn error::Error>> {
    let port = env::var("PORT")?.parse()?;
    let account = PublicClient::new(port)?.auth_register(&AuthRegisterInput {
        name: "example_rotate_rust".into(),
    })?;

    let mut stored = Credentials::Current(account.clone());
    let interrupted = rotate_secret(port, &account, |record| {
        if matches!(record, Credentials::Current(_)) {
            return Err(io::Error::other("simulated final write failure"));
        }
        stored = record.clone();
        Ok(())
    });
    if !matches!(interrupted, Err(e) if e.code == "storage") {
        return Err("expected interrupted storage".into());
    }
    let Credentials::Pending(pending) = stored.clone() else {
        return Err("missing saved proposal".into());
    };

    let recovered = resume_rotation(port, &pending, |record| {
        stored = record.clone();
        Ok(())
    })?;
    let Credentials::Current(saved) = stored else {
        return Err("missing recovered session".into());
    };
    if !recovered.changed || saved != recovered.account || saved.secret != pending.next {
        return Err("rotation did not commit".into());
    }

    let player = PlayerClient::new(port, &saved.token)?;
    let me = player.auth_me(&AuthMeInput {})?;
    if me.id != account.id || me.name != account.name {
        return Err("wrong account".into());
    }

    // Only this new, disposable account has exactly one other session, issued
    // at confirmation. Never revoke another device's session in a real game.
    let list = player.auth_sessions(&AuthSessionsInput {})?;
    if list.sessions.len() != 2 || list.sessions.iter().filter(|s| s.current).count() != 1 {
        return Err("unexpected sessions".into());
    }
    let other = list
        .sessions
        .iter()
        .find(|s| !s.current)
        .ok_or("missing confirmation session")?;
    if !player
        .auth_revoke(&AuthRevokeInput { id: other.id })?
        .revoked
        || player.auth_sessions(&AuthSessionsInput {})?.sessions.len() != 1
        || !player.auth_logout(&AuthLogoutInput {})?.revoked
    {
        return Err("session cleanup failed".into());
    }
    println!("rotation=ok");
    Ok(())
}
