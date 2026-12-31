use keldryon_sdk::*;
use std::{env, error};

fn main() -> Result<(), Box<dyn error::Error>> {
    let port = env::var("PORT")?.parse()?;
    let account = PublicClient::new(port)?.auth_register(&AuthRegisterInput {
        name: "example_replay_rust".into(),
    })?;
    let player = PlayerClient::new(port, &account.token)?;
    let owner_id = account.id;
    let request = ObjectBatchInput {
        // Fresh account. Use a new ID per logical save in an actual game.
        request_id: "1234567890abcdef1234567890abcdef".into(),
        puts: vec![ObjectBatchInputPuts {
            owner_id,
            version: 0,
            name: "slot".into(),
            data: json!({"level":1}),
            public_read: None,
        }],
        deletes: None,
    };
    let first = player.object_batch(&request)?;
    let replay = player.object_batch(&request)?;
    let slot = player.object_get(&ObjectGetInput {
        owner_id,
        name: "slot".into(),
    })?;
    if !player.auth_logout(&AuthLogoutInput {})?.revoked
        || first != replay
        || slot.data != json!({"level":1})
        || first.versions != [slot.version]
        || first.request_id != request.request_id
    {
        return Err("unexpected receipt".into());
    }
    println!("replay=ok");
    Ok(())
}
