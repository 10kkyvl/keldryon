use keldryon_sdk::*;
use std::{collections::HashMap, env, error, io};

fn main() -> Result<(), Box<dyn error::Error>> {
    let mut token = String::new();
    io::stdin().read_line(&mut token)?;
    let port = env::var("PORT")?.parse()?;
    let match_id = env::var("MATCH_ID")?.parse()?;
    let player = PlayerClient::new(port, token.trim())?;
    let mut arena = if env::var("ACTIVE").as_deref() == Ok("1") {
        Arena::active(port, token.trim(), match_id)?
    } else {
        let ports = HashMap::from([("local".into(), env::var("ARENA_PORT")?.parse()?)]);
        let ticket = player.arena_ticket(&ArenaTicketInput { match_id })?;
        Arena::connect(match_id, &ticket, &ports)?
    };
    let run = env::var("RUN")? == "1";
    loop {
        let state = arena.recv()?;
        if state.terminal {
            let pair = player.match_get(&MatchGetInput { match_id })?;
            if state.winner_id != Some(pair.first_id) || state.positions != [10, 0] {
                return Err("Unexpected race result".into());
            }
            break;
        }
        if let (Some(accepted), Some(seat)) = (state.accepted, state.seat) {
            let seq = accepted[seat] + 1;
            if state.ready == Some(true)
                && (seq == 1 || state.mode.as_deref() == Some("turn") && run)
            {
                arena.send_at(run, seq)?;
            }
        } else if state.ticks == 0 {
            arena.send(run)?;
        }
    }
    println!("arena=ok");
    Ok(())
}
