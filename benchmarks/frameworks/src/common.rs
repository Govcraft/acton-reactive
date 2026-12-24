//! Everything the sides share: the workload list, sizes and the meter.

use std::hint::black_box;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Every bounded mailbox gets Acton's default of 512. Actix defaults to 16
/// and Kameo to 64. Ractor's mailbox has no bound. `INBOX` in the environment
/// overrides it for all of them.
pub fn inbox() -> usize {
    std::env::var("INBOX").map_or(512, |s| s.parse().expect("an inbox capacity"))
}

/// The pause before each request in `LatencyIdle`.
pub const PAUSE: Duration = Duration::from_micros(200);
/// Actors that never stop computing in `LatencyBusy`, and actors probed.
pub const HOGS: usize = 2;
pub const PROBES: usize = 8;
/// Messages in flight per producer before it waits for the actor to catch up.
/// Below the inbox size, so Acton's bounded send never has to wait in these runs.
pub const WINDOW: u64 = 256;
pub const RING: usize = 64;
pub const TOKENS: u64 = 64;
pub const PAIRS: usize = 8;
pub const PRODUCERS: usize = 4;
pub const POOL: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Workload {
    /// Sequential request and reply. One operation is one round trip.
    Ask,
    /// As `Ask`, timing every round trip for the percentiles.
    Latency,
    /// As `Latency`, with a pause first, so that idle threads have parked.
    LatencyIdle,
    /// As `Latency`, asking `PROBES` light actors in turn while `HOGS` others
    /// each keep one core busy with an endless run of 8 us messages.
    LatencyBusy,
    /// One producer, one actor, windows of `WINDOW` small messages.
    Tell,
    /// As `Tell` with a 256-byte message.
    TellLarge,
    /// One producer sends everything at once. Acton and Kameo apply
    /// backpressure at the inbox size. Actix `do_send` ignores the bound and
    /// Ractor has none, so their queues grow.
    Burst,
    /// `PRODUCERS` tasks feed one actor.
    FanIn,
    /// `PAIRS` producers, each with its own actor. Actix keeps both halves
    /// of a pair on one arbiter.
    Pairs,
    /// As `Pairs`, but Actix puts the halves on different arbiters.
    PairsCross,
    /// `TOKENS` tokens travel round `RING` actors. One operation is one hop.
    Ring,
    /// About 8 us of arithmetic per message, spread evenly over `POOL` actors.
    CpuEven,
    /// The same total work, with Zipf-distributed load per actor.
    CpuSkewed,
    /// Start an actor, let it answer one message, stop it.
    Lifecycle,
    /// Resident memory for each started, idle actor.
    Memory,
}

impl FromStr for Workload {
    type Err = String;
    fn from_str(name: &str) -> Result<Self, String> {
        Ok(match name {
            "ask" => Self::Ask,
            "latency" => Self::Latency,
            "latency_idle" => Self::LatencyIdle,
            "latency_busy" => Self::LatencyBusy,
            "tell" => Self::Tell,
            "tell_large" => Self::TellLarge,
            "burst" => Self::Burst,
            "fan_in" => Self::FanIn,
            "pairs" => Self::Pairs,
            "pairs_cross" => Self::PairsCross,
            "ring" => Self::Ring,
            "cpu_even" => Self::CpuEven,
            "cpu_skewed" => Self::CpuSkewed,
            "lifecycle" => Self::Lifecycle,
            "memory" => Self::Memory,
            other => return Err(format!("unknown workload {other}")),
        })
    }
}

#[derive(Default)]
pub struct Sample {
    pub ops: u64,
    pub wall: Duration,
    pub cpu: Duration,
    pub allocs: u64,
    pub alloc_bytes: u64,
    pub peak_rss_kib: u64,
    /// p50, p99, p99.9 in nanoseconds.
    pub percentiles: Option<[u64; 3]>,
    pub bytes_per_actor: Option<f64>,
}

impl Sample {
    pub fn json(&self) -> String {
        let per = |value: f64| value / self.ops.max(1) as f64;
        let mut out = format!(
            "{{\"ns_per_op\":{:.3},\"cpu_ns_per_op\":{:.3},\"allocs_per_op\":{:.3},\"alloc_bytes_per_op\":{:.1},\"peak_rss_kib\":{}",
            per(self.wall.as_nanos() as f64),
            per(self.cpu.as_nanos() as f64),
            per(self.allocs as f64),
            per(self.alloc_bytes as f64),
            self.peak_rss_kib,
        );
        if let Some([p50, p99, p999]) = self.percentiles {
            out += &format!(",\"p50\":{p50},\"p99\":{p99},\"p999\":{p999}");
        }
        if let Some(bytes) = self.bytes_per_actor {
            out += &format!(",\"bytes_per_actor\":{bytes:.0}");
        }
        out + "}"
    }
}

/// Covers the timed section only. Setup, warm-up and teardown stay outside.
pub struct Meter {
    wall: Instant,
    cpu: Duration,
    allocs: (u64, u64),
}

impl Meter {
    pub fn start() -> Self {
        Self {
            allocs: alloc::totals(),
            cpu: usage(),
            wall: Instant::now(),
        }
    }

    pub fn stop(self, ops: u64) -> Sample {
        let wall = self.wall.elapsed();
        let cpu = usage();
        let (count, bytes) = alloc::totals();
        Sample {
            ops,
            wall,
            cpu: cpu - self.cpu,
            allocs: count - self.allocs.0,
            alloc_bytes: bytes - self.allocs.1,
            peak_rss_kib: peak_rss_kib(),
            ..Sample::default()
        }
    }
}

/// Runs the body for a tenth of the operations untimed, then in full.
#[macro_export]
macro_rules! measure {
    ($ops:expr, |$n:ident| $body:block) => {{
        let $n: u64 = ($ops / 10).max(1);
        $body;
        let $n: u64 = $ops;
        let meter = $crate::common::Meter::start();
        $body;
        meter.stop($n)
    }};
}

pub fn percentiles(mut nanos: Vec<u64>) -> [u64; 3] {
    nanos.sort_unstable();
    [0.5, 0.99, 0.999].map(|q| nanos[((nanos.len() - 1) as f64 * q) as usize])
}

/// Process CPU time across all threads.
fn usage() -> Duration {
    let mut raw: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut raw) }, 0);
    let time = |t: libc::timeval| {
        Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
    };
    time(raw.ru_utime) + time(raw.ru_stime)
}

/// `ru_maxrss` survives `exec`, so it would report the parent's peak.
fn peak_rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux procfs");
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

pub fn resident_bytes() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("Linux procfs");
    let pages: u64 = statm.split(' ').nth(1).unwrap().parse().unwrap();
    pages * 4096
}

/// Fixed arithmetic, so all sides do exactly the same work.
pub fn compute() -> u64 {
    let mut x = black_box(0x9E37_79B9_7F4A_7C15_u64);
    for _ in 0..5_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    black_box(x)
}

/// Messages for each actor in the CPU workloads. The skewed plan gives the
/// actor of rank r a share proportional to 1/r, in a fixed shuffled order so
/// that round-robin placement is neither helped nor targeted.
pub fn plan(ops: u64, skewed: bool) -> Vec<u64> {
    if !skewed {
        return vec![ops / POOL as u64; POOL];
    }
    let total: f64 = (1..=POOL).map(|r| 1.0 / r as f64).sum();
    let mut shares: Vec<u64> = (1..=POOL)
        .map(|r| (ops as f64 / total / r as f64) as u64)
        .collect();
    let mut seed = std::env::var("PLAN_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for i in (1..POOL).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        shares.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    shares
}

/// Catch hogs that stopped early. An unshared core fits about 120 turns in a
/// millisecond, so this passes unless they ran for a fraction of the sample.
pub fn check_hogs(busy: bool, turns: &AtomicU64, wall: Duration) {
    let expected = wall.as_micros() as u64 * HOGS as u64 / 8;
    let seen = turns.load(Ordering::Relaxed);
    assert!(
        !busy || seen > expected / 4,
        "hogs ran {seen} of {expected}"
    );
}

mod alloc {
    #[cfg(feature = "count-alloc")]
    mod counting {
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

        pub static COUNT: AtomicU64 = AtomicU64::new(0);
        pub static BYTES: AtomicU64 = AtomicU64::new(0);
        struct Counting;

        unsafe impl GlobalAlloc for Counting {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                COUNT.fetch_add(1, Relaxed);
                BYTES.fetch_add(layout.size() as u64, Relaxed);
                unsafe { System.alloc(layout) }
            }
            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                unsafe { System.dealloc(ptr, layout) }
            }
        }

        #[global_allocator]
        static GLOBAL: Counting = Counting;
    }

    #[cfg(feature = "count-alloc")]
    pub fn totals() -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (counting::COUNT.load(Relaxed), counting::BYTES.load(Relaxed))
    }

    #[cfg(not(feature = "count-alloc"))]
    pub fn totals() -> (u64, u64) {
        (0, 0)
    }
}
