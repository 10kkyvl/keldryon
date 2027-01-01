//! Default team game. Each player takes a turn before any player repeats.
use super::{Fault, Game, Seat, Transition};
use serde::{Deserialize, Serialize};

pub(crate) struct Relay;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Board {
    scores: [u8; 2],
    next: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pass {
    points: u8,
}

impl Game for Relay {
    const API: u32 = 1;
    const KEY: &'static str = "relay";
    const REVISION: i32 = 1;
    type State = Board;
    type Command = Pass;

    fn start(_: &[Seat]) -> Result<Board, Fault> {
        Ok(Board {
            scores: [0; 2],
            next: Some(0),
        })
    }

    fn step(
        roster: &[Seat],
        actor: usize,
        mut state: Board,
        pass: Pass,
    ) -> Result<Transition<Board>, Fault> {
        if state.next != Some(actor) || !matches!(pass.points, 1 | 2) {
            return Err(Fault::Rejected);
        }
        if state.scores.iter().any(|&n| n >= 4) {
            return Err(Fault::Unavailable);
        }
        let team = roster[actor].team;
        let score = &mut state.scores[(team - 1) as usize];
        *score += pass.points;
        let winner = (*score >= 4).then_some(team);
        state.next = if winner.is_some() {
            None
        } else {
            Some([2, 3, 1, 0][actor])
        };
        Ok(Transition { state, winner })
    }
}
