//! Disposable test handler for tools/custom_rules.py only.
#![forbid(unsafe_code)]
use keldryon::rules::{Fault, Game, Seat, Transition};
use serde::{Deserialize, Serialize};
use std::{thread, time::Duration};

struct Probe<const VERSION: u32>;

#[derive(Serialize, Deserialize)]
struct Board {
    #[serde(skip_serializing_if = "omit_field")]
    data: String,
}

fn omit_field(value: &str) -> bool {
    value == "unreadable"
}

#[derive(Deserialize)]
struct Command {
    test: String,
}

impl<const VERSION: u32> Game for Probe<VERSION> {
    const API: u32 = VERSION;
    const KEY: &'static str = "probe";
    const REVISION: i32 = 7;
    const TEAM_SIZE: usize = 4;
    type State = Board;
    type Command = Command;

    fn start(_: &[Seat]) -> Result<Board, Fault> {
        Ok(Board {
            data: String::new(),
        })
    }

    fn step(
        _: &[Seat],
        _: usize,
        mut state: Board,
        command: Command,
    ) -> Result<Transition<Board>, Fault> {
        let mut winner = None;
        match command.test.as_str() {
            "slow" => thread::sleep(Duration::from_secs(10)),
            "crash" => panic!("synthetic rule failure"),
            "fail" => return Err(Fault::Unavailable),
            "foreign" => winner = Some(3),
            "overflow" => state.data = "x".repeat(8182),
            "flood" => state.data = "x".repeat(65536),
            "boundary" => state.data = "x".repeat(8181),
            "finish" => winner = Some(2),
            _ => state.data = command.test,
        }
        Ok(Transition { state, winner })
    }
}

fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("incompatible") {
        keldryon::run_with::<Probe<2>>()
    } else {
        keldryon::run_with::<Probe<1>>()
    }
}
