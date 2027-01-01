//! Reproduce the original seed-77 workload, including draws rejected during
//! range sampling. Changing generator would invalidate the published baseline.
use super::{HORIZON, Party};

pub(super) const SEED: u32 = 77;

// MT19937 with one unsigned seed word. Only for repeatable test inputs.
struct Stream {
    words: [u32; 624],
    cursor: usize,
}

impl Stream {
    fn new() -> Self {
        let mut words = [0u32; 624];
        words[0] = 19_650_218;
        let mix = |x: u32, factor: u32| (x ^ (x >> 30)).wrapping_mul(factor);
        for i in 1..624 {
            words[i] = mix(words[i - 1], 1_812_433_253).wrapping_add(i as u32);
        }
        let mut slot = 1;
        for round in 0..(624 + 623) {
            let (factor, offset) = if round < 624 {
                (1_664_525, SEED)
            } else {
                (1_566_083_941, (slot as u32).wrapping_neg())
            };
            words[slot] = (words[slot] ^ mix(words[slot - 1], factor)).wrapping_add(offset);
            slot += 1;
            if slot == 624 {
                words[0] = words[623];
                slot = 1;
            }
        }
        words[0] = 1 << 31;
        Self { words, cursor: 0 }
    }

    fn next(&mut self) -> u32 {
        let i = self.cursor;
        let j = (i + 1) % 624;
        let joined = (self.words[i] & 0x8000_0000) | (self.words[j] & 0x7fff_ffff);
        self.words[i] = self.words[(i + 397) % 624] ^ (joined >> 1) ^ ((joined & 1) * 0x9908_b0df);
        self.cursor = j;
        let mut value = self.words[i];
        value ^= value >> 11;
        value ^= (value << 7) & 0x9d2c_5680;
        value ^= (value << 15) & 0xefc6_0000;
        value ^ (value >> 18)
    }

    fn below(&mut self, limit: u32) -> u32 {
        loop {
            let n = self.next() >> limit.leading_zeros();
            if n < limit {
                return n;
            }
        }
    }

    fn region(&mut self) -> &'static str {
        let upper = u64::from(self.next() >> 5);
        let lower = u64::from(self.next() >> 6);
        let sample = ((upper << 26) | lower) as f64 / ((1u64 << 53) as f64) * 100.;
        if sample < 65. {
            "east"
        } else if sample < 98. {
            "west"
        } else {
            "rare"
        }
    }
}

pub(super) fn traffic() -> Vec<Party> {
    let mut stream = Stream::new();
    (0..1800)
        .map(|_| {
            let at = stream.below(HORIZON);
            let region = stream.region();
            let cancel_at = (stream.below(4) == 0).then(|| at + 5 + stream.below(86));
            let wins = [stream.below(31), stream.below(31)];
            Party {
                at,
                region,
                wins,
                rtt: Some(1 + stream.below(150)),
                cancel_at,
            }
        })
        .collect()
}
