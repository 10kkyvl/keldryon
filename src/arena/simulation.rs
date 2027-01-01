//! Only the host clock schedules work. The race consumes one input mask per step.
use serde::Deserialize;
use std::time::Duration;
use tokio::time::Instant;

pub(crate) const STEP: Duration = Duration::from_millis(50);
pub(crate) const MAX_TICKS: usize = 240;
pub(crate) const CATCH_UP: u32 = 4;
const FINISH: u8 = 10;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(try_from = "String")]
pub(super) enum Mode {
    #[default]
    Fixed,
    Turn,
}

impl TryFrom<String> for Mode {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "fixed" => Ok(Self::Fixed),
            "turn" => Ok(Self::Turn),
            _ => Err("unknown arena mode"),
        }
    }
}

pub(super) struct Schedule {
    next: Option<Instant>,
    held: u8,
}

impl Schedule {
    pub(super) fn new(mode: Mode, start: Instant) -> Self {
        Self {
            next: matches!(mode, Mode::Fixed).then_some(start + STEP),
            held: 0,
        }
    }

    pub(super) fn wake(&self, deadline: Instant) -> Instant {
        self.next.map_or(deadline, |next| next.min(deadline))
    }

    pub(super) fn command(&mut self, player: usize, run: bool) -> Option<u8> {
        let bit = 1 << player;
        if self.next.is_none() {
            return run.then_some(bit);
        }
        self.held = (self.held & !bit) | if run { bit } else { 0 };
        None
    }

    pub(super) fn due(&mut self, now: Instant) -> std::iter::RepeatN<u8> {
        let mut count = 0;
        if let Some(next) = &mut self.next {
            while *next <= now && count < CATCH_UP {
                *next += STEP;
                count += 1;
            }
            // Drop excess debt in constant time after a suspension.
            if *next <= now {
                *next = now + STEP;
            }
        }
        std::iter::repeat_n(self.held, count as usize)
    }
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Race {
    pub positions: [u8; 2],
    pub inputs: Vec<u8>,
}

impl Race {
    pub(crate) fn step(&mut self, mask: u8) {
        self.inputs.push(mask);
        self.positions[0] += mask & 1;
        self.positions[1] += (mask >> 1) & 1;
    }

    pub(crate) fn finished(&self) -> bool {
        self.positions.contains(&FINISH)
    }

    pub(crate) fn winner(&self) -> Option<usize> {
        match self.positions {
            [FINISH, FINISH] => None,
            [FINISH, _] => Some(0),
            [_, FINISH] => Some(1),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario(mode: Mode, polls: &[u32]) -> Race {
        let start = Instant::now();
        let mut clock = Schedule::new(mode, start);
        let mut race = Race::default();
        for &at in polls {
            for mask in clock.due(start + STEP * at) {
                race.step(mask);
            }
            let command = match at {
                0 => clock.command(1, true),
                2 => clock.command(0, true),
                4 => clock.command(1, false),
                _ => None,
            };
            if let Some(mask) = command {
                race.step(mask);
            }
        }
        race
    }

    #[test]
    fn identical_commands_with_and_without_a_pause() {
        for mode in [Mode::Turn, Mode::Fixed] {
            let expected = scenario(mode, &[0, 1, 2, 3, 4, 5, 6, 7, 8]);
            let paused = scenario(mode, &[0, 2, 4, 8]);
            assert_eq!(paused, expected);
            assert_eq!(paused, scenario(mode, &[0, 2, 4, 8]));
            match mode {
                Mode::Turn => {
                    assert_eq!(expected.positions, [1, 1]);
                    assert_eq!(expected.inputs, [2, 1]);
                }
                Mode::Fixed => {
                    assert_eq!(expected.positions, [6, 4]);
                    assert_eq!(expected.inputs, [2, 2, 3, 3, 1, 1, 1, 1]);
                }
            }
        }
    }

    #[test]
    fn long_pause_drops_debt_and_no_time_creates_a_turn() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3600);
        let mut fixed = Schedule::new(Mode::Fixed, start);
        assert_eq!(fixed.due(start + STEP - Duration::from_nanos(1)).count(), 0);
        assert_eq!(fixed.due(later).count(), 4);
        assert_eq!(fixed.due(later).count(), 0);
        assert_eq!(fixed.due(later + STEP).count(), 1);
        let mut turn = Schedule::new(Mode::Turn, start);
        assert_eq!(turn.due(later).count(), 0);
        assert_eq!(turn.command(1, true), Some(2));
        assert_eq!(turn.due(later + STEP).count(), 0);
    }

    #[test]
    fn simultaneous_finish_has_no_winner() {
        let mut race = Race::default();
        for _ in 0..10 {
            assert!(!race.finished());
            race.step(3);
        }
        assert!(race.finished());
        assert_eq!(race.winner(), None);
    }
}
