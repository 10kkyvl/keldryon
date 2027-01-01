#![forbid(unsafe_code)]
use keldryon::rules::{Fault, Game, Seat, Transition};
use serde::{Deserialize, Serialize};

struct Beacons;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Board {
    lit: [bool; 6],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Light {
    beacon: usize,
}

impl Game for Beacons {
    const API: u32 = 1;
    const KEY: &'static str = "beacons";
    const REVISION: i32 = 1;
    const TEAM_SIZE: usize = 3;
    type State = Board;
    type Command = Light;

    fn start(_: &[Seat]) -> Result<Board, Fault> {
        Ok(Board { lit: [false; 6] })
    }

    fn step(
        roster: &[Seat],
        actor: usize,
        mut state: Board,
        command: Light,
    ) -> Result<Transition<Board>, Fault> {
        // One beacon per player. A team can light its beacons in any order.
        if command.beacon != actor || state.lit[actor] {
            return Err(Fault::Rejected);
        }
        state.lit[actor] = true;
        let team = roster[actor].team;
        let complete = roster
            .iter()
            .enumerate()
            .all(|(i, seat)| seat.team != team || state.lit[i]);
        Ok(Transition {
            state,
            winner: complete.then_some(team),
        })
    }
}

fn main() -> std::process::ExitCode {
    keldryon::run_with::<Beacons>()
}
