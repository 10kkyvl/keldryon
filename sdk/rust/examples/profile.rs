//! Run once on a disposable database. This synthetic account is intentionally throwaway.
use keldryon_sdk::*;
use std::{env, error};

fn main() -> Result<(), Box<dyn error::Error>> {
    let port = env::var("PORT")?.parse()?;
    let account = PublicClient::new(port)?.auth_register(&AuthRegisterInput {
        name: "example_sdk_rust".into(),
    })?;
    let player = PlayerClient::new(port, &account.token)?;
    let owner_id = account.id;
    let result = player
        .profile_put(&ProfilePutInput {
            owner_id,
            version: 0,
            data: json!({ "level": 1 }),
        })
        .and_then(|saved| {
            player
                .profile_get(&ProfileGetInput { owner_id })
                .map(|read| (saved, read))
        });
    let logged_out = player.auth_logout(&AuthLogoutInput {});
    let (saved, read) = result?;
    if !logged_out?.revoked
        || saved.owner_id != owner_id
        || read.owner_id != owner_id
        || read.version != saved.version
        || read.data != json!({ "level": 1 })
    {
        return Err("profile round trip failed".into());
    }
    println!("level={}", read.data["level"]);
    Ok(())
}
