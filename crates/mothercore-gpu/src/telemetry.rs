//! The ten-second lines every build writes to its log, so a run can be checked from its log
//! alone: `10 s: ...` (the frames, and the draws and dispatches skipped for want of a host
//! pipeline, `not_ready_skips`), then ray tracing's `RT: 10 s: ...` and `RT: memory: ...`
//! (`crate::rt::log_ten_seconds`), and the gate telemetry line `G4: 10 s: ...`.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How often the lines are written.
const EVERY: Duration = Duration::from_secs(10);

/// What the frame meter has counted since the last lines, and the skips since the start.
#[derive(Default)]
pub(crate) struct TenSeconds {
    time: Duration,
    frames: u64,
    draws: u64,
    skipped: u64,
    skipped_ever: u64,
}

impl TenSeconds {
    /// Counts one of the meter's seconds (`time` long, of `frames` frames with `draws` draws
    /// and `skipped` skips in all); the frame line once ten seconds have passed. `making`:
    /// the pipelines being made now.
    pub(crate) fn second(
        &mut self,
        time: Duration,
        frames: u32,
        draws: u64,
        skipped: u64,
        making: u64,
    ) -> Option<String> {
        self.time += time;
        self.frames += u64::from(frames);
        self.draws += draws;
        self.skipped += skipped;
        self.skipped_ever += skipped;
        if self.time < EVERY {
            return None;
        }
        let secs = self.time.as_secs_f64();
        let line = format!(
            "10 s: {secs:.1} s, {} frames, {:.1} fps, {:.0} draws/frame; not_ready_skips={} (since start {}), {making} \
             pipelines being made",
            self.frames,
            self.frames as f64 / secs,
            self.draws as f64 / self.frames.max(1) as f64,
            self.skipped,
            self.skipped_ever,
        );
        *self = TenSeconds {
            skipped_ever: self.skipped_ever,
            ..TenSeconds::default()
        };
        Some(line)
    }
}

/// G4 telemetry: host calls recorded since the last ten-second line. Incremented with a
/// relaxed atomic at the command hook, swapped only when the periodic line is written.
static G4_DISPATCH_MESH: AtomicU64 = AtomicU64::new(0);
static G4_EXECUTE_INDIRECT: AtomicU64 = AtomicU64::new(0);
static G4_INDIRECT_DROPPED: AtomicU64 = AtomicU64::new(0);
static G4_MESH_X_CUT: AtomicU64 = AtomicU64::new(0);
static G4_MESH_YZ_CUT: AtomicU64 = AtomicU64::new(0);

/// A host `DispatchMesh` was recorded.
pub(crate) fn note_dispatch_mesh() {
    G4_DISPATCH_MESH.fetch_add(1, Ordering::Relaxed);
}

/// A host `ExecuteIndirect` was recorded.
pub(crate) fn note_execute_indirect() {
    G4_EXECUTE_INDIRECT.fetch_add(1, Ordering::Relaxed);
}

/// An indirect execution was dropped before reaching the host.
pub(crate) fn note_indirect_dropped() {
    G4_INDIRECT_DROPPED.fetch_add(1, Ordering::Relaxed);
}

/// A host `DispatchMesh` was recorded with fewer groups than the title asked for: its x, or its
/// y or z, was cut to D3D12's limit.
pub(crate) fn note_mesh_cut(x: bool, yz: bool) {
    G4_MESH_X_CUT.fetch_add(u64::from(x), Ordering::Relaxed);
    G4_MESH_YZ_CUT.fetch_add(u64::from(yz), Ordering::Relaxed);
}

/// What the G4 telemetry line says.
#[derive(Default)]
struct G4 {
    /// Loops the loop report found stopped; `None` where nothing looks for them.
    loops_stopped: Option<u64>,
    loop_limit: u32,
    mesh_yz_cut: u64,
    mesh_x_cut: u64,
    indirect_dropped: u64,
    dispatch_mesh: u64,
    execute_indirect: u64,
    /// Indirect records cut at the host's limit, those not filled (run empty), and direct
    /// dispatches cut at the limit.
    indirect_cut: u64,
    indirect_unfilled: u64,
    dispatch_cut: u64,
}

impl G4 {
    /// Each counter as `key=<digits>`, which is how the gate tools read it: a remark stands after
    /// the digits and names no key.
    fn line(&self) -> String {
        let remark = match (self.loops_stopped, self.loop_limit) {
            (Some(_), _) => "",
            (None, 0) => " (no loop has a limit)",
            (None, _) => " (not measured, the loop report is off)",
        };
        format!(
            "G4: 10 s: loops_stopped={}{remark}, loop_limit={}, mesh_yz_ignored={}, indirect_dropped={}, \
             DispatchMesh={}, ExecuteIndirect={}, mesh_x_cut={}, indirect_cut={}, indirect_unfilled={}, dispatch_cut={}",
            self.loops_stopped.unwrap_or(0),
            self.loop_limit,
            self.mesh_yz_cut,
            self.indirect_dropped,
            self.dispatch_mesh,
            self.execute_indirect,
            self.mesh_x_cut,
            self.indirect_cut,
            self.indirect_unfilled,
            self.dispatch_cut,
        )
    }
}

/// Writes the G4 telemetry line for the last ten seconds. With `LOOP_LIMIT` zero the shader
/// translator emits no abort block, so no loop is stopped by a limit; with a limit, the loop
/// report (diagnostics builds) counts them where it is on. `mesh_yz_ignored` and `mesh_x_cut` are
/// the mesh dispatches cut to 65,535 groups in those dimensions. Counts are real host call
/// counts; the line is written every ten seconds from the frame meter, not per draw.
pub(crate) fn log_g4_ten_seconds() {
    #[cfg(feature = "diagnostics")]
    let loops_stopped = crate::loopreport::take_stopped();
    #[cfg(not(feature = "diagnostics"))]
    let loops_stopped = None;
    // The rise of totals kept since the start.
    static CUT_SAID: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let rise = |i: usize, total: u64| total.saturating_sub(CUT_SAID[i].swap(total, Ordering::Relaxed));
    let line = G4 {
        loops_stopped,
        loop_limit: mothercore_shader::emit::loop_limit(),
        mesh_yz_cut: G4_MESH_YZ_CUT.swap(0, Ordering::Relaxed),
        mesh_x_cut: G4_MESH_X_CUT.swap(0, Ordering::Relaxed),
        indirect_dropped: G4_INDIRECT_DROPPED.swap(0, Ordering::Relaxed),
        dispatch_mesh: G4_DISPATCH_MESH.swap(0, Ordering::Relaxed),
        execute_indirect: G4_EXECUTE_INDIRECT.swap(0, Ordering::Relaxed),
        indirect_cut: rise(0, crate::indirect::CUT[0].load(Ordering::Relaxed)),
        indirect_unfilled: rise(1, crate::indirect::CUT[1].load(Ordering::Relaxed)),
        dispatch_cut: rise(2, crate::draw::dispatch_cut_now()),
    }
    .line();
    tracing::info!("{line}");
}

/// Frames longer than this (ms) get an immediate spike line
/// ([`spike_line`]): at 60 fps a frame budget is 16.7 ms, so 44 ms is a
/// frame that visibly stalled, not ordinary jitter.
const SPIKE_MS: f64 = 44.0;

/// The rolling window the ten-second summary is taken over.
const DIAG_WINDOW: Duration = Duration::from_secs(10);

pub(crate) fn diag_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("ENGINE_PERF_DIAG").as_deref() == Ok("1"))
}

#[derive(Clone, Copy)]
pub(crate) enum Stage {
    DrawRec,
    Binds,
    PsoWait,
    FenceWait,
}

impl Stage {
    fn index(self) -> usize {
        match self {
            Stage::DrawRec => 0,
            Stage::Binds => 1,
            Stage::PsoWait => 2,
            Stage::FenceWait => 3,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Stage::DrawRec => "draw_rec",
            Stage::Binds => "binds",
            Stage::PsoWait => "pso_wait",
            Stage::FenceWait => "fence_wait",
        }
    }
}

static STAGE_US: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static STAGE_CALLS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Times one hot-path stage when `ENGINE_PERF_DIAG=1`; when off, `since` is
/// `None` and dropping it costs only that branch.
pub(crate) struct StageTimer {
    stage: Stage,
    since: Option<Instant>,
}

impl StageTimer {
    pub(crate) fn start(stage: Stage) -> Self {
        StageTimer { stage, since: diag_enabled().then(Instant::now) }
    }
}

impl Drop for StageTimer {
    fn drop(&mut self) {
        let Some(since) = self.since else { return };
        let i = self.stage.index();
        STAGE_US[i].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
        STAGE_CALLS[i].fetch_add(1, Ordering::Relaxed);
    }
}

/// The stage time accumulated since the last call, in ms per stage.
pub(crate) fn take_stages() -> [f64; 4] {
    STAGE_US.each_ref().map(|us| us.swap(0, Ordering::Relaxed) as f64 / 1000.0)
}

fn pct(sorted: &[f64], share: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * share).round() as usize]
}

/// Per-frame stage totals over a rolling ten seconds: every 10 s a summary
/// line (avg/p95/p99/max per stage), and an immediate spike line for any
/// frame over [`SPIKE_MS`].
pub(crate) struct FrameDiag {
    samples: VecDeque<(Instant, f64, [f64; 4])>,
    summary_at: Instant,
}

impl FrameDiag {
    pub(crate) fn new(now: Instant) -> Self {
        FrameDiag { samples: VecDeque::new(), summary_at: now }
    }

    /// Records one presented frame; true when it spiked.
    pub(crate) fn frame(&mut self, now: Instant, frame_ms: f64, stages: [f64; 4]) -> bool {
        let spike = frame_ms > SPIKE_MS;
        self.samples.push_back((now, frame_ms, stages));
        while self.samples.front().is_some_and(|(t, ..)| now.duration_since(*t) > DIAG_WINDOW) {
            self.samples.pop_front();
        }
        spike
    }

    /// The ten-second summary, once ten seconds have passed since the last.
    pub(crate) fn summary(&mut self, now: Instant) -> Option<String> {
        if now.duration_since(self.summary_at) < DIAG_WINDOW {
            return None;
        }
        self.summary_at = now;
        if self.samples.is_empty() {
            return None;
        }
        let mut series: [Vec<f64>; 5] = Default::default();
        for (_, frame_ms, stages) in &self.samples {
            series[0].push(*frame_ms);
            for (slot, value) in series[1..].iter_mut().zip(stages.iter()) {
                slot.push(*value);
            }
        }
        let names = ["frame", Stage::DrawRec.name(), Stage::Binds.name(), Stage::PsoWait.name(), Stage::FenceWait.name()];
        let mut line = format!("perf diag 10 s: {} frames", self.samples.len());
        for (name, values) in names.into_iter().zip(series.iter_mut()) {
            let sorted = values;
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let avg = sorted.iter().sum::<f64>() / sorted.len().max(1) as f64;
            line.push_str(&format!(
                "; {name} avg {avg:.2} p95 {:.2} p99 {:.2} max {:.2} ms",
                pct(sorted, 0.95),
                pct(sorted, 0.99),
                pct(sorted, 1.0)
            ));
        }
        Some(line)
    }
}

/// The line written at once for a frame over [`SPIKE_MS`]: what the frame's
/// stages cost, and the contention the pager and the deferred retirements
/// were showing then.
pub(crate) fn spike_line(frame_ms: f64, stages: [f64; 4]) -> String {
    let (yields, streak_max, elastic) = crate::pager::diag_counts();
    format!(
        "perf diag spike: frame {frame_ms:.2} ms (>{SPIKE_MS:.1}); stages draw_rec {:.3} binds {:.3} pso_wait {:.3} \
         fence_wait {:.3} ms; pager yield_now total={yields} longest streak={streak_max} elastic_raise={elastic}; \
         deferred heap retirement depth={}; SlotHolds stripe waits={}",
        stages[0],
        stages[1],
        stages[2],
        stages[3],
        crate::host::retired_waiting(),
        crate::descriptor::host::slot_stripe_waits(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_comes_every_ten_seconds_and_keeps_the_skips_since_the_start() {
        let second = Duration::from_secs(1);
        let mut ten = TenSeconds::default();
        for _ in 0..9 {
            assert_eq!(ten.second(second, 60, 600, 0, 0), None);
        }
        let line = ten.second(second, 60, 600, 3, 5).expect("the tenth second");
        assert_eq!(
            line,
            "10 s: 10.0 s, 600 frames, 60.0 fps, 10 draws/frame; not_ready_skips=3 (since start 3), 5 pipelines being made"
        );
        for _ in 0..9 {
            assert_eq!(ten.second(second, 30, 0, 0, 0), None);
        }
        let line = ten
            .second(second, 30, 0, 0, 0)
            .expect("the twentieth second");
        assert!(line.contains("300 frames, 30.0 fps"), "{line}");
        assert!(line.contains("not_ready_skips=0 (since start 3)"), "{line}");
    }

    #[test]
    fn diag_spikes_only_past_44_ms_and_summarizes_at_ten_seconds() {
        let start = Instant::now();
        let mut diag = FrameDiag::new(start);
        assert!(!diag.frame(start, 44.0, [0.0; 4]), "44.0 ms exactly does not spike");
        assert!(diag.frame(start, 44.1, [1.0, 2.0, 3.0, 4.0]), "44.1 ms spikes");
        assert_eq!(diag.summary(start), None);
        let later = start + Duration::from_secs(10);
        let line = diag.summary(later).expect("a summary after ten seconds");
        assert!(line.contains("2 frames"), "{line}");
        assert!(line.contains("frame avg"), "{line}");
        assert!(line.contains("draw_rec avg"), "{line}");
        assert!(line.contains("pso_wait"), "{line}");
        assert!(line.contains("fence_wait"), "{line}");
        assert_eq!(diag.summary(later), None, "not again until the next ten seconds");
    }

    #[test]
    fn diag_percentiles_read_the_sorted_series() {
        let mut series: Vec<f64> = (1..=100).map(f64::from).collect();
        series.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(pct(&series, 0.0), 1.0);
        assert_eq!(pct(&series, 0.5), 51.0);
        assert_eq!(pct(&series, 1.0), 100.0);
        assert_eq!(pct(&[], 0.95), 0.0);
    }

    /// Reads `key=<digits>` as `audit_gates.ps1`'s `key[=:\\s]+(\\d+)` captures it.
    fn counter(line: &str, key: &str) -> Option<u64> {
        let (_, rest) = line.split_once(&format!("{key}="))?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }

    #[test]
    fn g4_line_formats_every_counter_audit_gates_expects() {
        let line = G4 { loop_limit: mothercore_shader::emit::loop_limit(), ..G4::default() }.line();
        assert_eq!(
            line,
            "G4: 10 s: loops_stopped=0 (no loop has a limit), loop_limit=0, mesh_yz_ignored=0, indirect_dropped=0, \
             DispatchMesh=0, ExecuteIndirect=0, mesh_x_cut=0, indirect_cut=0, indirect_unfilled=0, dispatch_cut=0"
        );
        for (key, want) in [
            ("loops_stopped", 0),
            ("loop_limit", 0),
            ("mesh_yz_ignored", 0),
            ("indirect_dropped", 0),
            ("DispatchMesh", 0),
            ("ExecuteIndirect", 0),
            ("mesh_x_cut", 0),
            ("indirect_cut", 0),
            ("indirect_unfilled", 0),
            ("dispatch_cut", 0),
        ] {
            assert_eq!(counter(&line, key), Some(want), "{key} in {line}");
        }
    }

    #[test]
    fn g4_line_keeps_nonzero_host_counts_and_no_extra_counter_tokens() {
        let line = G4 {
            mesh_yz_cut: 3,
            mesh_x_cut: 2,
            indirect_dropped: 7,
            dispatch_mesh: 123,
            execute_indirect: 456,
            indirect_cut: 5,
            indirect_unfilled: 6,
            dispatch_cut: 8,
            ..G4::default()
        }
        .line();
        assert_eq!(
            line,
            "G4: 10 s: loops_stopped=0 (no loop has a limit), loop_limit=0, mesh_yz_ignored=3, indirect_dropped=7, \
             DispatchMesh=123, ExecuteIndirect=456, mesh_x_cut=2, indirect_cut=5, indirect_unfilled=6, dispatch_cut=8"
        );
        assert_eq!(counter(&line, "mesh_yz_ignored"), Some(3));
        assert_eq!(counter(&line, "mesh_x_cut"), Some(2));
        assert_eq!(counter(&line, "DispatchMesh"), Some(123));
        assert_eq!(counter(&line, "ExecuteIndirect"), Some(456));
        assert_eq!(counter(&line, "indirect_dropped"), Some(7));
        assert_eq!(line.matches("DispatchMesh").count(), 1);
        assert_eq!(line.matches("ExecuteIndirect").count(), 1);
        assert_eq!(line.matches("loops_stopped").count(), 1);
        assert_eq!(line.matches("loop_limit").count(), 1);
        assert_eq!(line.matches("mesh_yz_ignored").count(), 1);
        assert_eq!(line.matches("indirect_dropped").count(), 1);
        assert_eq!(line.matches("mesh_x_cut").count(), 1);
    }

    #[test]
    fn g4_line_says_whether_stopped_loops_were_looked_for() {
        let line = G4 { loops_stopped: Some(4), loop_limit: 4096, ..G4::default() }.line();
        assert!(line.starts_with("G4: 10 s: loops_stopped=4, loop_limit=4096, "), "{line}");
        let line = G4 { loop_limit: 4096, ..G4::default() }.line();
        assert!(line.contains("loops_stopped=0 (not measured, the loop report is off), loop_limit=4096, "), "{line}");
        assert_eq!(counter(&line, "loops_stopped"), Some(0));
        assert_eq!(counter(&line, "loop_limit"), Some(4096));
    }
}
