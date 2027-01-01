use keldryon_sdk::*;
use std::{collections::HashMap, env, error, fs, io};

fn main() -> Result<(), Box<dyn error::Error>> {
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let (name, secret) = input
        .trim()
        .split_once(' ')
        .ok_or("expected fixture login")?;
    let ca = fs::read(env::var("EDGE_CA")?)?;
    let a = Https::new(&env::var("EDGE_A")?, Some(&ca))?;
    let b = Https::new(&env::var("EDGE_B")?, Some(&ca))?;
    let bad = Https::new(&env::var("EDGE_BAD")?, Some(&ca))?;
    let entry = env::var("NODE_A")?;
    let owner = env::var("NODE_B")?;
    let match_id = env::var("MATCH_ID")?.parse()?;
    let login = a.public()?.auth_login(&AuthLoginInput {
        name: name.into(),
        secret: secret.into(),
    })?;
    let token = login.token.as_str();
    let player = a.player(token)?;
    let me = player.auth_me(&AuthMeInput {})?;
    assert!(
        player
            .profile_get(&ProfileGetInput { owner_id: me.id })?
            .owner_id
            == me.id
    );

    let mut guest = a.guest()?;
    guest.send(GuestCommand::Create)?;
    assert!(matches!(guest.recv()?, GuestEvent::Joined { .. }));
    guest.close()?;

    let error = bad.player(token)?.auth_me(&AuthMeInput {}).unwrap_err();
    assert!(error.status == 0 && error.code == "transport");
    let route = player.match_route(&MatchRouteInput { match_id })?;
    assert!(route.node == entry && route.owner.as_ref() == Some(&owner));
    let command = MatchMoveInput {
        match_id,
        version: 0,
        take: 1,
    };
    let mut nodes = HashMap::from([(entry.clone(), a)]);
    let error = routed_move_https(&nodes, &entry, token, &command).unwrap_err();
    assert!(error.status == 0 && error.code == "unknown_node");
    nodes.insert(owner, b);
    let result = routed_move_https(&nodes, &entry, token, &command)?;
    assert!(
        result.source == "snapshot"
            && result.snapshot.version == 1
            && result.snapshot.last_take == 1
    );
    println!("edge=ok");
    Ok(())
}
