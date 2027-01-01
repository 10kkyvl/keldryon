//! Trusted, statically linked handlers for two-seat counter games.
//! The host owns authentication, transactions, deadlines, versions and rewards.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(try_from = "String", rename_all = "lowercase")]
pub(super) enum Ruleset {
    #[default]
    Sparks,
    Stride,
    Arena,
}

// Only accept the wire string, never an externally tagged enum object.
impl TryFrom<String> for Ruleset {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_key(&value).ok_or("unknown ruleset")
    }
}

#[derive(Clone, Copy)]
pub(super) struct Turn {
    pub actor: i64,
    pub next: i64,
    pub now_ms: i64,
    pub deadline_ms: i64,
    pub remaining: i32,
    pub last_take: i32,
}

pub(super) trait Rules {
    fn permits(&self, turn: Turn, take: i32) -> bool;
}

struct Sparks;
struct Stride;

impl Rules for Sparks {
    fn permits(&self, turn: Turn, take: i32) -> bool {
        turn.remaining == 1 || take != turn.last_take
    }
}

impl Rules for Stride {
    fn permits(&self, _: Turn, take: i32) -> bool {
        matches!(take, 1 | 3)
    }
}

impl Ruleset {
    pub fn key(self) -> &'static str {
        match self {
            Self::Sparks => "sparks",
            Self::Stride => "stride",
            Self::Arena => "arena",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Sparks, Self::Stride, Self::Arena]
            .into_iter()
            .find(|r| r.key() == key)
    }

    pub fn supports(self, revision: i32) -> bool {
        revision == 1 || (matches!(self, Self::Sparks) && revision == 2)
    }

    pub fn apply(self, revision: i32, turn: Turn, take: i32) -> Option<i32> {
        if !self.supports(revision) || (revision == 2 && take == 3) {
            return None;
        }
        if turn.actor != turn.next
            || turn.now_ms >= turn.deadline_ms
            || !(1..=3).contains(&take)
            || take > turn.remaining
        {
            return None;
        }
        let handler: &dyn Rules = match self {
            Self::Sparks => &Sparks,
            Self::Stride => &Stride,
            Self::Arena => return None,
        };
        handler.permits(turn, take).then_some(turn.remaining - take)
    }
}
