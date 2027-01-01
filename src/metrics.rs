//! Opt-in process totals. No labels, event history, request bodies or exporter.
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    time::Instant,
};

static ENABLED: AtomicBool = AtomicBool::new(false);
pub fn enable() {
    ENABLED.store(true, Relaxed);
}
pub fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

pub struct Counter(AtomicU64);
impl Counter {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }
    pub fn bump(&self) {
        if enabled() {
            self.0.fetch_add(1, Relaxed);
        }
    }
    fn get(&self) -> u64 {
        self.0.load(Relaxed)
    }
}

pub static REFUSED: Counter = Counter::new();
pub static OVERFLOW: Counter = Counter::new();
pub static ERRORS: Counter = Counter::new();
pub static RATE_LIMITED: Counter = Counter::new();
static ACTIVE: Counter = Counter::new();
static ACTIVE_PEAK: Counter = Counter::new();
static BYTES: Counter = Counter::new();
static PEAK_BYTES: Counter = Counter::new();
static EVENTS: Counter = Counter::new();
static PEAK_EVENTS: Counter = Counter::new();

fn add(counter: &Counter, peak: &Counter, n: u64) {
    let value = counter.0.fetch_add(n, Relaxed) + n;
    peak.0.fetch_max(value, Relaxed);
}

pub struct Connection;
impl Connection {
    pub fn start() -> Option<Self> {
        if !enabled() {
            return None;
        }
        add(&ACTIVE, &ACTIVE_PEAK, 1);
        Some(Self)
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        ACTIVE.0.fetch_sub(1, Relaxed);
    }
}

pub struct Charge(u64);
impl Charge {
    pub fn start(bytes: u32) -> Option<Self> {
        if !enabled() {
            return None;
        }
        add(&EVENTS, &PEAK_EVENTS, 1);
        add(&BYTES, &PEAK_BYTES, u64::from(bytes));
        Some(Self(u64::from(bytes)))
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        BYTES.0.fetch_sub(self.0, Relaxed);
        EVENTS.0.fetch_sub(1, Relaxed);
    }
}

pub struct Clock {
    count: Counter,
    total_us: Counter,
    max_us: Counter,
}
impl Clock {
    const fn new() -> Self {
        Self {
            count: Counter::new(),
            total_us: Counter::new(),
            max_us: Counter::new(),
        }
    }
    pub fn start(&'static self) -> Option<Sample> {
        enabled().then(|| Sample(self, Instant::now()))
    }
    fn read(&self) -> Value {
        json!({"count":self.count.get(),"total_us":self.total_us.get(),"max_us":self.max_us.get()})
    }
}
pub static RPC: Clock = Clock::new();
pub static POOL: Clock = Clock::new();
pub static LOCK: Clock = Clock::new();
pub struct Sample(&'static Clock, Instant);
impl Drop for Sample {
    fn drop(&mut self) {
        let us = self.1.elapsed().as_micros().min(u64::MAX as u128) as u64;
        self.0.total_us.0.fetch_add(us, Relaxed);
        self.0.max_us.0.fetch_max(us, Relaxed);
        self.0.count.bump();
    }
}
pub fn snapshot() -> Value {
    json!({
        "rpc":RPC.read(),"pool":POOL.read(),"game_lock":LOCK.read(),
        "rpc_errors":ERRORS.get(),"rate_limited":RATE_LIMITED.get(),
        "connection_refusals":REFUSED.get(),"queue_overflows":OVERFLOW.get(),
        "connections":ACTIVE.get().saturating_sub(1),"peak_connections":ACTIVE_PEAK.get(),
        "relay_events":EVENTS.get(),"peak_relay_events":PEAK_EVENTS.get(),
        "relay_bytes":BYTES.get(),"peak_relay_bytes":PEAK_BYTES.get()
    })
}
