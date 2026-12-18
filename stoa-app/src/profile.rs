//! Opt-in GPUI profiler harness for release scroll measurements.
//!
//! Compiled only with the `profiler` feature. Set `STOA_PROFILE_OUT` and
//! `STOA_PROFILE_PATH` to run a deterministic scroll benchmark; Stoa writes a
//! plain-text frame/journal report and quits. Scrolling dispatches real
//! `PlatformInput::Scroll` events on the retained window, so measurements use
//! the same input, layout, paint, and presentation path as a user scroll.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::profiler::journal::{
    DrainedEntries, ForegroundEvent, ForegroundJournalEntry, IntervalBoundary,
};
use gpui::profiler::{FrameEvent, FrameTiming, FrameTimingCollector, set_trace_enabled};
use gpui::{
    AnyWindowHandle, App, AsyncApp, BackgroundExecutor, DebugFrameOverlayMode, Modifiers,
    PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, WeakEntity, point, px,
};

use crate::workspace::Workspace;

const PATH_ENV: &str = "STOA_PROFILE_PATH";
const OUT_ENV: &str = "STOA_PROFILE_OUT";
const RUNS_ENV: &str = "STOA_PROFILE_RUNS";
const WARMUP_ENV: &str = "STOA_PROFILE_WARMUP";
const DELAY_ENV: &str = "STOA_PROFILE_DELAY_MS";
const ENTRIES_ENV: &str = "STOA_PROFILE_ENTRIES";

const DEFAULT_RUNS: usize = 21;
const DEFAULT_WARMUP: usize = 10;
const DEFAULT_DELAY_MS: usize = 16;
const SCROLL_X: f32 = 900.;
const SCROLL_Y: f32 = 420.;
const SCROLL_LINES: f32 = 24.;
const SETTLE: Duration = Duration::from_millis(500);
const BUDGET_60HZ: Duration = Duration::from_nanos(16_666_667);
const BUDGET_120HZ: Duration = Duration::from_nanos(8_333_333);

pub struct ProfileConfig {
    pub path: PathBuf,
    pub output: PathBuf,
    pub runs: usize,
    pub warmup: usize,
    pub step_delay: Duration,
    pub expected_entries: usize,
}

pub fn startup_path() -> PathBuf {
    std::env::var_os(PATH_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")))
}

pub fn config() -> Option<ProfileConfig> {
    let output = PathBuf::from(std::env::var_os(OUT_ENV)?);
    Some(ProfileConfig {
        path: startup_path(),
        output,
        runs: env_usize(RUNS_ENV).unwrap_or(DEFAULT_RUNS),
        warmup: env_usize(WARMUP_ENV).unwrap_or(DEFAULT_WARMUP),
        step_delay: Duration::from_millis(env_usize(DELAY_ENV).unwrap_or(DEFAULT_DELAY_MS) as u64),
        expected_entries: env_usize(ENTRIES_ENV).unwrap_or(0),
    })
}

fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name).ok()?.parse::<usize>().ok()
}

pub fn run(
    app: WeakEntity<Workspace>,
    window: AnyWindowHandle,
    config: ProfileConfig,
    cx: &mut App,
) {
    cx.spawn(async move |cx| run_async(app, window, config, cx).await)
        .detach();
}

async fn run_async(
    app: WeakEntity<Workspace>,
    window: AnyWindowHandle,
    config: ProfileConfig,
    cx: &mut AsyncApp,
) {
    let executor = cx.background_executor().clone();
    let listing_entries =
        wait_for_entries(&app, &config.path, config.expected_entries, &executor, cx).await;

    for _ in 0..config.warmup {
        dispatch_scroll(&window, cx);
        executor.timer(config.step_delay).await;
    }
    executor.timer(SETTLE).await;

    cx.update(|app| {
        let _ = window.update(app, |_, window, _| {
            window.set_debug_frame_overlay_mode(DebugFrameOverlayMode::Full);
            window.reset_debug_frame_overlay_stats();
        });
    });
    set_trace_enabled(true);
    let mut frame_collector = FrameTimingCollector::new();
    let mut journal_collector = cx.update(|app| app.foreground_journal().collector());

    for _ in 0..config.runs {
        executor.timer(config.step_delay).await;
        dispatch_scroll(&window, cx);
    }
    executor.timer(SETTLE).await;

    let frame_events = frame_collector.collect_unseen();
    let drained = journal_collector.collect_unseen();
    let overlay = cx.update(|app| {
        let mut result = None;
        let _ = window.update(app, |_, window, _| {
            result = Some(window.debug_frame_overlay_mode());
        });
        result
    });
    set_trace_enabled(false);

    let report = build_report(&config, listing_entries, &frame_events, &drained, overlay);
    eprintln!("{report}");
    let output = config.output.clone();
    let bytes = report.into_bytes();
    let write = executor
        .spawn(async move { std::fs::write(output, bytes) })
        .await;
    if let Err(error) = write {
        eprintln!("STOA_PROFILE report_write_failed={error}");
    }
    cx.update(|app| app.quit());
}

async fn wait_for_entries(
    app: &WeakEntity<Workspace>,
    path: &Path,
    expected_entries: usize,
    executor: &BackgroundExecutor,
    cx: &mut AsyncApp,
) -> usize {
    let mut observed = 0;
    for _ in 0..600 {
        let (matches, count) = cx.update(|app_context| {
            app.update(app_context, |this, cx| {
                let list = this.list.read(cx);
                (list.path() == path, list.entries().len())
            })
            .unwrap_or((false, 0))
        });
        observed = count;
        if matches && (expected_entries == 0 || count >= expected_entries) {
            return count;
        }
        executor.timer(Duration::from_millis(50)).await;
    }
    eprintln!(
        "STOA_PROFILE listing_timeout path={} entries={} expected={}",
        path.display(),
        observed,
        expected_entries
    );
    observed
}

fn dispatch_scroll(window: &AnyWindowHandle, cx: &mut AsyncApp) {
    let event = PlatformInput::Scroll(ScrollEvent {
        position: point(px(SCROLL_X), px(SCROLL_Y)),
        delta: ScrollDelta::Lines(point(0., SCROLL_LINES)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.update(|app| {
        let _ = window.update(app, |_, window, app| {
            window.dispatch_event(event, app);
        });
    });
}

#[derive(Debug, Default, PartialEq)]
struct DurationStats {
    count: usize,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
    over_60hz: usize,
    over_120hz: usize,
}

impl DurationStats {
    fn from_nanos(mut values: Vec<u64>) -> Self {
        if values.is_empty() {
            return Self::default();
        }
        let over_60hz = values
            .iter()
            .filter(|value| **value > BUDGET_60HZ.as_nanos() as u64)
            .count();
        let over_120hz = values
            .iter()
            .filter(|value| **value > BUDGET_120HZ.as_nanos() as u64)
            .count();
        values.sort_unstable();
        let percentile = |fraction: f64| -> u64 {
            let rank = ((values.len() as f64 * fraction).ceil() as usize).max(1);
            values[rank.min(values.len()) - 1]
        };
        Self {
            count: values.len(),
            p50_ms: nanos_to_ms(percentile(0.50)),
            p95_ms: nanos_to_ms(percentile(0.95)),
            p99_ms: nanos_to_ms(percentile(0.99)),
            max_ms: nanos_to_ms(*values.last().expect("non-empty")),
            over_60hz,
            over_120hz,
        }
    }
}

#[derive(Default)]
struct BucketSamples {
    draw: Vec<u64>,
    work: Vec<u64>,
    on_time: u64,
    late: u64,
    unmeasured: u64,
    missed_refreshes: u64,
}

struct JournalSummary {
    scroll_inputs: usize,
    scroll_inputs_invalidating: usize,
    input_stats: DurationStats,
    task_poll_stats: DurationStats,
    small_poll_count: u64,
    small_poll_total_ms: f64,
    view_timings: Vec<(String, &'static str, f64)>,
    skipped: HashMap<String, usize>,
    lost: u64,
}

fn summarize_journal(journal: &DrainedEntries) -> JournalSummary {
    let mut summary = JournalSummary {
        scroll_inputs: 0,
        scroll_inputs_invalidating: 0,
        input_stats: DurationStats::default(),
        task_poll_stats: DurationStats::default(),
        small_poll_count: 0,
        small_poll_total_ms: 0.,
        view_timings: Vec::new(),
        skipped: HashMap::new(),
        lost: 0,
    };
    let mut input_durations = Vec::new();
    let mut task_poll_durations = Vec::new();
    let mut views: HashMap<(&'static str, &'static str), f64> = HashMap::new();
    for entry in &journal.entries {
        match entry {
            ForegroundJournalEntry::Event(ForegroundEvent::Input(input)) => {
                if input.kind == "scroll" {
                    summary.scroll_inputs += 1;
                    summary.scroll_inputs_invalidating += usize::from(input.caused_invalidation);
                    input_durations
                        .push(input.end.saturating_duration_since(input.start).as_nanos() as u64);
                }
            }
            ForegroundJournalEntry::Event(ForegroundEvent::TaskPoll(poll)) => {
                task_poll_durations.push(poll.poll_duration().as_nanos() as u64);
            }
            ForegroundJournalEntry::Event(ForegroundEvent::SmallPolls(flush)) => {
                summary.small_poll_count += flush.summary.count;
                summary.small_poll_total_ms += nanos_to_ms(flush.summary.total.as_nanos() as u64);
            }
            ForegroundJournalEntry::Event(ForegroundEvent::View(view)) => {
                *views.entry((view.name, view.phase.as_str())).or_default() +=
                    nanos_to_ms(view.self_duration.as_nanos() as u64);
            }
            ForegroundJournalEntry::Boundary(IntervalBoundary::FrameSkipped(skipped)) => {
                *summary
                    .skipped
                    .entry(format!("{:?}", skipped.reason))
                    .or_default() += 1;
            }
            ForegroundJournalEntry::Discontinuity { lost } => summary.lost += lost,
            _ => {}
        }
    }
    summary.input_stats = DurationStats::from_nanos(input_durations);
    summary.task_poll_stats = DurationStats::from_nanos(task_poll_durations);
    summary.view_timings = views
        .into_iter()
        .map(|((name, phase), total_ms)| (name.to_owned(), phase, total_ms))
        .collect();
    summary.view_timings.sort_by(|a, b| b.2.total_cmp(&a.2));
    summary.view_timings.truncate(12);
    summary
}

fn nanos_to_ms(nanos: u64) -> f64 {
    nanos as f64 / 1_000_000.
}

fn render_stats(label: &str, stats: &DurationStats, out: &mut String) {
    use std::fmt::Write as _;
    let _ = writeln!(
        out,
        "{label}_count={} {label}_p50_ms={:.3} {label}_p95_ms={:.3} {label}_p99_ms={:.3} {label}_max_ms={:.3} {label}_over_60hz={} {label}_over_120hz={}",
        stats.count,
        stats.p50_ms,
        stats.p95_ms,
        stats.p99_ms,
        stats.max_ms,
        stats.over_60hz,
        stats.over_120hz,
    );
}

fn render_inline_stats(label: &str, stats: &DurationStats, out: &mut String) {
    use std::fmt::Write as _;
    let _ = write!(
        out,
        "{label}_p50_ms={:.3} {label}_p95_ms={:.3} {label}_p99_ms={:.3} {label}_max_ms={:.3} {label}_over_60hz={} {label}_over_120hz={} ",
        stats.p50_ms, stats.p95_ms, stats.p99_ms, stats.max_ms, stats.over_60hz, stats.over_120hz,
    );
}

fn build_report(
    config: &ProfileConfig,
    listing_entries: usize,
    frame_events: &[FrameEvent],
    journal: &DrainedEntries,
    overlay: Option<DebugFrameOverlayMode>,
) -> String {
    use std::fmt::Write as _;

    let mut pending_draws: VecDeque<FrameTiming> = VecDeque::new();
    let mut draws = Vec::new();
    let mut dirty_to_draw = Vec::new();
    let mut dirty_to_present = Vec::new();
    let mut draw_to_present = Vec::new();
    let mut work = Vec::new();
    let mut present_duration = Vec::new();
    let mut buckets: HashMap<Option<Duration>, BucketSamples> = HashMap::new();

    for event in frame_events {
        match *event {
            FrameEvent::Draw(frame) => {
                let duration = frame.draw_duration().as_nanos() as u64;
                draws.push(duration);
                let bucket = buckets.entry(frame.refresh_interval).or_default();
                bucket.draw.push(duration);
                if let Some(dirty) = frame.dirty_to_draw_duration() {
                    dirty_to_draw.push(dirty.as_nanos() as u64);
                }
                pending_draws.push_back(frame);
            }
            FrameEvent::Present(present) => {
                present_duration.push(present.present_duration().as_nanos() as u64);
                let Some(frame) = pending_draws.pop_front() else {
                    continue;
                };
                let bucket = buckets.entry(frame.refresh_interval).or_default();
                if let Some(dirty) = frame.dirty_at {
                    let value = present
                        .present_end
                        .saturating_duration_since(dirty)
                        .as_nanos() as u64;
                    dirty_to_present.push(value);
                }
                let value = present
                    .present_end
                    .saturating_duration_since(frame.draw_end)
                    .as_nanos() as u64;
                draw_to_present.push(value);
                if let Some(duration) = frame.work(present.present_start) {
                    let value = duration.as_nanos() as u64;
                    work.push(value);
                    bucket.work.push(value);
                }
                match frame.is_late(present.present_start) {
                    Some(true) => bucket.late += 1,
                    Some(false) => bucket.on_time += 1,
                    None => bucket.unmeasured += 1,
                }
                bucket.missed_refreshes +=
                    frame.missed_refreshes(present.present_start).unwrap_or(0);
            }
        }
    }

    let mut report = String::new();
    let overlay_label = overlay
        .map(|mode| format!("{mode:?}"))
        .unwrap_or_else(|| "unavailable".to_owned());
    let _ = writeln!(report, "STOA_PROFILE profile=release feature=profiler");
    let _ = writeln!(
        report,
        "fixture={} expected_entries={} listing_entries={} runs={} warmup={} step_delay_ms={} overlay_mode={overlay_label}",
        config.path.display(),
        config.expected_entries,
        listing_entries,
        config.runs,
        config.warmup,
        config.step_delay.as_millis(),
    );
    render_stats(
        "draw_duration_ms",
        &DurationStats::from_nanos(draws),
        &mut report,
    );
    render_stats(
        "dirty_to_draw_ms",
        &DurationStats::from_nanos(dirty_to_draw),
        &mut report,
    );
    render_stats(
        "dirty_to_present_ms",
        &DurationStats::from_nanos(dirty_to_present),
        &mut report,
    );
    render_stats(
        "draw_to_present_ms",
        &DurationStats::from_nanos(draw_to_present),
        &mut report,
    );
    render_stats("work_ms", &DurationStats::from_nanos(work), &mut report);
    render_stats(
        "present_duration_ms",
        &DurationStats::from_nanos(present_duration),
        &mut report,
    );

    for (refresh, bucket) in &buckets {
        let refresh_ms = refresh
            .map(|value| format!("{:.3}", value.as_secs_f64() * 1000.))
            .unwrap_or_else(|| "unknown".to_owned());
        let draw_stats = DurationStats::from_nanos(bucket.draw.clone());
        let work_stats = DurationStats::from_nanos(bucket.work.clone());
        let _ = write!(
            report,
            "refresh_ms={refresh_ms} drawn={} on_time={} late={} unmeasured={} missed_refreshes={} ",
            bucket.draw.len(),
            bucket.on_time,
            bucket.late,
            bucket.unmeasured,
            bucket.missed_refreshes
        );
        render_inline_stats("draw_ms", &draw_stats, &mut report);
        render_inline_stats("work_ms", &work_stats, &mut report);
        let _ = writeln!(report);
    }

    let journal_summary = summarize_journal(journal);
    render_stats(
        "input_dispatch_ms",
        &journal_summary.input_stats,
        &mut report,
    );
    render_stats(
        "task_poll_ms",
        &journal_summary.task_poll_stats,
        &mut report,
    );
    let _ = writeln!(
        report,
        "journal_scroll_inputs={} invalidating={} small_poll_count={} small_poll_total_ms={:.3} lost={}",
        journal_summary.scroll_inputs,
        journal_summary.scroll_inputs_invalidating,
        journal_summary.small_poll_count,
        journal_summary.small_poll_total_ms,
        journal_summary.lost,
    );
    for (reason, count) in &journal_summary.skipped {
        let _ = writeln!(report, "frame_skipped_{reason}={count}");
    }
    for (name, phase, total_ms) in &journal_summary.view_timings {
        let _ = writeln!(
            report,
            "view_ms name={name} phase={phase} total={total_ms:.3}"
        );
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_stats_reports_percentiles_and_budgets() {
        let stats = DurationStats::from_nanos(vec![
            1_000_000,
            5_000_000,
            10_000_000,
            17_000_000,
            100_000_000,
        ]);
        assert_eq!(stats.count, 5);
        assert!((stats.p50_ms - 10.).abs() < 1e-9);
        assert!((stats.p95_ms - 100.).abs() < 1e-9);
        assert!((stats.p99_ms - 100.).abs() < 1e-9);
        assert!((stats.max_ms - 100.).abs() < 1e-9);
        assert_eq!(stats.over_60hz, 2);
        assert_eq!(stats.over_120hz, 3);
        assert_eq!(
            DurationStats::from_nanos(Vec::new()),
            DurationStats::default()
        );
    }

    #[test]
    fn report_names_required_metrics() {
        let config = ProfileConfig {
            path: PathBuf::from("/tmp/stoa-profile/fixture"),
            output: PathBuf::from("/tmp/stoa-profile/report.txt"),
            runs: 21,
            warmup: 10,
            step_delay: Duration::from_millis(16),
            expected_entries: 10_000,
        };
        let report = build_report(
            &config,
            10_000,
            &[],
            &DrainedEntries::default(),
            Some(DebugFrameOverlayMode::Full),
        );
        for key in [
            "draw_duration_ms_count",
            "dirty_to_draw_ms_count",
            "dirty_to_present_ms_count",
            "draw_to_present_ms_count",
            "work_ms_count",
            "present_duration_ms_count",
            "input_dispatch_ms_count",
            "task_poll_ms_count",
            "expected_entries=10000",
            "overlay_mode=Full",
        ] {
            assert!(report.contains(key), "missing {key} in report");
        }
    }
}
