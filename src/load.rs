use std::{
    fmt::Write as _,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use sysinfo::{MemoryRefreshKind, System};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const MIB: u64 = 1024 * 1024;
const JOB_MEMORY: u64 = 512 * MIB;
const JOB_CPUS: usize = 2;
const MAX_JOBS: usize = 4;
const GROW_AFTER: u8 = 3;

pub struct Load {
    request: SyncSender<()>,
    samples: Receiver<Sample>,
    pending: bool,
    next_poll: Instant,
    latest: Option<Sample>,
    playing: bool,
    limit: Limit,
}

impl Default for Load {
    fn default() -> Self {
        let (request, requests) = mpsc::sync_channel(1);
        let (publish, samples) = mpsc::sync_channel(1);
        // The worker exits when Load drops the request sender, even while idle.
        let _ = thread::Builder::new()
            .name("subsync-load".into())
            .spawn(move || poll(requests, publish));
        Self {
            request,
            samples,
            pending: false,
            next_poll: Instant::now(),
            latest: None,
            playing: false,
            limit: Limit::default(),
        }
    }
}

impl Load {
    pub fn refresh(&mut self, active: usize, playing: bool) {
        let playing_changed = self.playing != playing;
        self.playing = playing;
        let fresh = match self.samples.try_recv() {
            Ok(sample) => {
                self.pending = false;
                self.latest = Some(sample);
                self.next_poll = Instant::now() + POLL_INTERVAL;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.limit.observe(1, Reason::Unavailable, false);
                return;
            }
        };
        if let Some(sample) = self.latest.as_ref().filter(|_| fresh || playing_changed) {
            let (target, reason) = sample.target(active, playing);
            self.limit
                .observe(target, reason, fresh && !playing_changed);
        }

        if !self.pending && Instant::now() >= self.next_poll {
            self.pending = self.request.try_send(()).is_ok();
        }
    }

    pub fn capacity(&self) -> usize {
        self.limit.capacity
    }

    pub fn summary(&self) -> String {
        let mut text = String::with_capacity(112);
        let sample = self.latest.as_ref();
        text.push_str("CPU ");
        if let Some(cpu) = sample.and_then(|sample| sample.cpu) {
            let _ = write!(text, "{cpu:.0}%");
        } else {
            text.push('—');
        }
        text.push_str(" · 여유 메모리 ");
        if let Some((available, _)) = sample.and_then(|sample| sample.memory) {
            let _ = write!(text, "{:.1} GiB", available as f64 / (1024 * MIB) as f64);
        } else {
            text.push('—');
        }
        if self.limit.reason != Reason::PoolCeiling {
            let _ = write!(text, "\n{}", self.limit.reason.label());
        }
        text
    }
}

fn poll(requests: Receiver<()>, publish: SyncSender<Sample>) {
    let Ok(mut system) = System::new() else {
        return;
    };
    let usable_cpus = thread::available_parallelism()
        .ok()
        .map(|count| count.get());
    let mut primed = false;
    #[cfg(target_os = "linux")]
    let mut io = IoPressure::default();
    while requests.recv().is_ok() {
        system.refresh_cpu_usage();
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let reported_cpus = system.cpus().len();
        let cpu = system.global_cpu_usage();
        let total_memory = system.total_memory();
        let sample = Sample {
            cores: usable_cpus.unwrap_or(reported_cpus).max(1),
            cpu: (primed && reported_cpus != 0 && cpu.is_finite()).then_some(cpu),
            memory: (total_memory != 0).then(|| (system.available_memory(), total_memory)),
            #[cfg(target_os = "linux")]
            io_stall: io.measure(),
            #[cfg(not(target_os = "linux"))]
            io_stall: None,
        };
        primed = true;
        if publish.send(sample).is_err() {
            break;
        }
    }
}

struct Sample {
    cores: usize,
    cpu: Option<f32>,
    memory: Option<(u64, u64)>, // Available and total bytes.
    io_stall: Option<f32>,      // Percentage of the interval lost to I/O stalls.
}

impl Sample {
    fn target(&self, active: usize, playing: bool) -> (usize, Reason) {
        let (Some(cpu), Some((available, total))) = (self.cpu, self.memory) else {
            return (1, Reason::Unavailable);
        };
        let reserved_cores = if playing { 3 } else { 2 };
        let core_limit = self.cores.saturating_sub(reserved_cores) / JOB_CPUS;
        let mut capacity = core_limit.clamp(1, MAX_JOBS);
        let mut reason = if core_limit >= MAX_JOBS {
            Reason::PoolCeiling
        } else if playing {
            Reason::Playback
        } else {
            Reason::CpuReserve
        };
        let mut constrain = |slots: usize, cause: Reason, pressured: bool| {
            let slots = slots.max(1);
            if slots < capacity || (slots == capacity && pressured) {
                capacity = slots;
                reason = cause;
            }
        };

        // The measurements already include running jobs. Budget only new jobs
        // except under pressure, when we let the pool shrink as jobs finish.
        let (cpu_budget, cpu_pressure) = if playing { (65.0, 78.0) } else { (80.0, 90.0) };
        let cpu_pressured = cpu >= cpu_pressure;
        let cpu_slots = if cpu_pressured {
            active.saturating_sub(1)
        } else {
            let spare_cores = (cpu_budget - cpu).max(0.0) * self.cores as f32 / 100.0;
            active.saturating_add((spare_cores / JOB_CPUS as f32) as usize)
        };
        constrain(cpu_slots, Reason::Cpu, cpu_pressured);

        let reserve =
            (total / 8).clamp(768 * MIB, 4096 * MIB) + if playing { JOB_MEMORY } else { 0 };
        let memory_pressured = available < reserve;
        let memory_slots = if memory_pressured {
            1
        } else {
            let extra_jobs = ((available - reserve) / JOB_MEMORY).min(MAX_JOBS as u64);
            active.saturating_add(extra_jobs as usize)
        };
        constrain(memory_slots, Reason::Memory, memory_pressured);

        if let Some(stall) = self.io_stall {
            let (hold, drain) = if playing { (5.0, 15.0) } else { (10.0, 25.0) };
            if stall >= drain {
                constrain(1, Reason::Io, true);
            } else if stall >= hold {
                constrain(active, Reason::Io, true);
            }
        }
        (capacity, reason)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Measuring,
    Unavailable,
    PoolCeiling,
    CpuReserve,
    Playback,
    Cpu,
    Memory,
    Io,
    Recovering,
}

impl Reason {
    fn label(self) -> &'static str {
        match self {
            Self::Measuring => "시스템 부하 측정 중",
            Self::Unavailable => "부하 정보 부족",
            Self::PoolCeiling => "동시 작업 상한",
            Self::CpuReserve => "CPU 여유 확보",
            Self::Playback => "재생 여유 확보",
            Self::Cpu => "CPU 사용량 높음",
            Self::Memory => "메모리 여유 부족",
            Self::Io => "디스크 입출력 지연",
            Self::Recovering => "부하 안정화 대기",
        }
    }
}

struct Limit {
    capacity: usize,
    growth_streak: u8,
    reason: Reason,
}

impl Default for Limit {
    fn default() -> Self {
        Self {
            capacity: 1,
            growth_streak: 0,
            reason: Reason::Measuring,
        }
    }
}

impl Limit {
    fn observe(&mut self, target: usize, reason: Reason, fresh: bool) {
        if target <= self.capacity {
            self.capacity = target;
            self.growth_streak = 0;
        } else if fresh {
            self.growth_streak += 1;
            if self.growth_streak == GROW_AFTER {
                self.capacity += 1;
                self.growth_streak = 0;
            }
        } else {
            self.growth_streak = 0;
        }
        self.reason = if target > self.capacity {
            Reason::Recovering
        } else {
            reason
        };
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct IoPressure {
    previous: Option<(Instant, u64)>,
}

#[cfg(target_os = "linux")]
impl IoPressure {
    fn measure(&mut self) -> Option<f32> {
        // PSI counts wall time in which at least one task stalled on I/O. Unlike
        // byte throughput, it distinguishes busy storage from storage delaying work.
        let total = std::fs::read_to_string("/proc/pressure/io")
            .ok()
            .and_then(|text| io_stall_total(&text));
        self.observe(Instant::now(), total)
    }

    fn observe(&mut self, now: Instant, total: Option<u64>) -> Option<f32> {
        let previous = self.previous.take();
        let total = total?;
        self.previous = Some((now, total));
        let (before, prior_total) = previous?;
        let elapsed = now.duration_since(before).as_micros();
        let stalled = total.checked_sub(prior_total)?;
        (elapsed != 0).then(|| (100.0 * stalled as f64 / elapsed as f64).min(100.0) as f32)
    }
}

#[cfg(target_os = "linux")]
fn io_stall_total(text: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut fields = line.split_ascii_whitespace();
        if fields.next()? != "some" {
            return None;
        }
        fields.find_map(|field| field.strip_prefix("total=")?.parse().ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roomy() -> Sample {
        Sample {
            cores: 8,
            cpu: Some(4.0),
            memory: Some((8 * 1024 * MIB, 16 * 1024 * MIB)),
            io_stall: None,
        }
    }

    #[test]
    fn playback_reserves_more_cpu_and_memory() {
        let sample = roomy();
        assert_eq!(sample.target(0, false), (3, Reason::CpuReserve));
        assert_eq!(sample.target(0, true), (2, Reason::Playback));
        let constrained = Sample {
            memory: Some((3 * 1024 * MIB, 16 * 1024 * MIB)),
            ..sample
        };
        assert_eq!(constrained.target(0, false), (2, Reason::Memory));
        assert_eq!(constrained.target(0, true), (1, Reason::Memory));
    }

    #[test]
    fn counts_running_jobs_without_budgeting_their_cost_again() {
        let sample = Sample {
            cpu: Some(50.0),
            memory: Some((2560 * MIB, 16 * 1024 * MIB)),
            ..roomy()
        };
        assert_eq!(sample.target(2, false).0, 3);
        let cpu_pressure = Sample {
            cpu: Some(91.0),
            ..sample
        };
        assert_eq!(cpu_pressure.target(3, false), (2, Reason::Cpu));
        let memory_pressure = Sample {
            memory: Some((256 * MIB, 16 * 1024 * MIB)),
            ..sample
        };
        assert_eq!(memory_pressure.target(3, false), (1, Reason::Memory));
    }

    #[test]
    fn limits_parallel_io_but_keeps_the_queue_moving() {
        let moderate = Sample {
            io_stall: Some(12.0),
            ..roomy()
        };
        assert_eq!(moderate.target(2, false), (2, Reason::Io));
        assert_eq!(moderate.target(0, false), (1, Reason::Io));
        let heavy = Sample {
            io_stall: Some(20.0),
            ..roomy()
        };
        assert_eq!(heavy.target(3, true), (1, Reason::Io));
    }

    #[test]
    fn keeps_running_on_a_single_core_or_without_cpu_counters() {
        let single_core = Sample {
            cores: 1,
            ..roomy()
        };
        assert_eq!(single_core.target(0, false).0, 1);
        let unavailable = Sample {
            cpu: None,
            ..roomy()
        };
        assert_eq!(unavailable.target(0, false), (1, Reason::Unavailable));
    }

    #[test]
    fn caps_parallelism_on_large_machines() {
        let large = Sample {
            cores: 32,
            ..roomy()
        };
        assert_eq!(large.target(0, false), (MAX_JOBS, Reason::PoolCeiling));
    }

    #[test]
    fn lowers_capacity_immediately_and_grows_one_slot_after_clean_samples() {
        let mut limit = Limit::default();
        for _ in 0..6 {
            limit.observe(4, Reason::CpuReserve, true);
        }
        assert_eq!(limit.capacity, 3);
        limit.observe(1, Reason::Memory, true);
        assert_eq!((limit.capacity, limit.reason), (1, Reason::Memory));
        for _ in 0..2 {
            limit.observe(4, Reason::CpuReserve, true);
        }
        limit.observe(1, Reason::Cpu, true);
        for _ in 0..2 {
            limit.observe(4, Reason::CpuReserve, true);
            assert_eq!(limit.capacity, 1);
        }
        limit.observe(4, Reason::CpuReserve, true);
        assert_eq!((limit.capacity, limit.reason), (2, Reason::Recovering));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn io_pressure_uses_interval_deltas_and_reprimes_after_reset_or_gap() {
        let text = "full avg10=1.00 total=76000\nsome avg10=3.12 avg60=1.00 total=245000\n";
        assert_eq!(io_stall_total(text), Some(245_000));
        let mut pressure = IoPressure::default();
        let now = Instant::now();
        let at = |seconds| now + Duration::from_secs(seconds);
        assert_eq!(pressure.observe(at(0), io_stall_total(text)), None);
        assert_eq!(pressure.observe(at(2), Some(645_000)), Some(20.0));
        assert_eq!(pressure.observe(at(3), Some(100)), None);
        assert_eq!(pressure.observe(at(4), Some(10_100)), Some(1.0));
        assert_eq!(pressure.observe(at(5), None), None);
        assert_eq!(pressure.observe(at(6), Some(210_100)), None);
    }
}
