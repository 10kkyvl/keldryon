// tools/player_session.py stands in for the game's account UI on a private pipe.
use keldryon_sdk::*;
use std::{env, error, io};

type GameResult<T> = Result<T, Box<dyn error::Error>>;

fn next() -> GameResult<String> {
    let mut input = String::new();
    if io::stdin().read_line(&mut input)? == 0 {
        return Err("game closed".into());
    }
    Ok(input.trim_end().to_owned())
}

fn confirmed_login(name: &str) -> GameResult<AuthLoginInput> {
    let action = next()?;
    let secret = action.strip_prefix("resume ").ok_or("login cancelled")?;
    Ok(AuthLoginInput {
        name: name.into(),
        secret: secret.into(),
    })
}

fn denied<T>(reply: Result<T, Error>) {
    assert!(matches!(
        reply,
        Err(Error {
            status: 401,
            code: "unauthorized"
        })
    ));
}

fn play(port: u16) -> GameResult<i64> {
    let access = PublicClient::new(port)?;
    println!("ready");
    let match_id = next()?.parse()?;
    let mut player = PlayerClient::new(port, &next()?)?;
    let me = player.auth_me(&AuthMeInput {})?;
    let owner_id = me.id;
    let saved = player.profile_put(&ProfilePutInput {
        owner_id,
        version: 0,
        data: json!({"level": 1}),
    })?;
    let win = player.match_move(&MatchMoveInput {
        match_id,
        version: 4,
        take: 3,
    })?;
    assert_eq!(win.winner_id, Some(owner_id));
    println!("saved");

    for (count, action) in ["save", "wait"].into_iter().enumerate() {
        if next()? != action {
            return Err("unexpected action".into());
        }
        if action == "save" {
            denied(player.profile_put(&ProfilePutInput {
                owner_id,
                version: saved.version,
                data: json!({"level": 2}),
            }));
        } else {
            denied(player.notification_wait(&NotificationWaitInput { after: 0 }));
        }
        drop(player);
        println!("signed-out");
        let login = access.auth_login(&confirmed_login(&me.name)?)?;
        assert_eq!(login.id, owner_id);
        player = PlayerClient::new(port, &login.token)?;
        assert_eq!(player.auth_me(&AuthMeInput {})?.id, owner_id);
        // Read a fresh view. No replay of the save or winning move.
        let profile = player.profile_get(&ProfileGetInput { owner_id })?;
        assert!(
            profile.owner_id == owner_id
                && profile.version == saved.version
                && profile.data == json!({"level": 1})
        );
        let result = player.match_get(&MatchGetInput { match_id })?;
        assert!(result.winner_id == Some(owner_id) && result.version == 5);
        assert_eq!(player.wallet_get(&WalletGetInput {})?.coins, 10);
        let inbox = player.notification_list(&NotificationListInput {})?;
        assert_eq!(inbox.notifications.len(), count);
        println!("restored");
    }

    if next()? != "read" {
        return Err("unexpected action".into());
    }
    denied(player.auth_me(&AuthMeInput {}));
    drop(player);
    println!("signed-out");
    denied(access.auth_login(&confirmed_login(&me.name)?));
    println!("denied");
    Ok(owner_id)
}

fn main() -> GameResult<()> {
    let port = env::var("PORT")?.parse()?;
    let previous = play(port)?;
    let player = PlayerClient::new(port, &next()?)?;
    assert_ne!(player.auth_me(&AuthMeInput {})?.id, previous);
    assert!(matches!(
        player.profile_get(&ProfileGetInput { owner_id: previous }),
        Err(Error {
            status: 403,
            code: "forbidden"
        })
    ));
    assert_eq!(player.wallet_get(&WalletGetInput {})?.coins, 0);
    assert!(
        player
            .notification_list(&NotificationListInput {})?
            .notifications
            .is_empty()
    );
    assert!(player.auth_logout(&AuthLogoutInput {})?.revoked);
    denied(player.auth_me(&AuthMeInput {}));
    println!("session=ok");
    Ok(())
}
