use std::any::Any;
use std::cmp::Ordering;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::time::Instant;

use anyhow::{Result, anyhow, bail};

use stoa_core::api::{Backend, CoreResult, Entry, EntryKind, ListOptions, SortDirection, SortKey};
use stoa_core::listing;
use stoa_core::local::LocalBackend;

pub const DEFAULT_FILTER_QUERY: &str = "0042";
pub const DEFAULT_FIRST_ROWS: usize = 50;
const VIEW_ROWS: usize = 64;

pub struct Timing {
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    pub runs: usize,
    pub observed: usize,
    pub total: usize,
}

impl Timing {
    fn new(samples: &mut [f64], runs: usize, observed: usize, total: usize) -> Self {
        samples.sort_unstable_by(f64::total_cmp);
        Self {
            p50_ms: percentile(samples, 50),
            p95_ms: percentile(samples, 95),
            p99_ms: percentile(samples, 99),
            min_ms: samples.first().copied().unwrap_or(0.0),
            max_ms: samples.last().copied().unwrap_or(0.0),
            runs,
            observed,
            total,
        }
    }
}

fn percentile(sorted: &[f64], percent: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = (sorted.len() * percent)
        .div_ceil(100)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[index]
}

fn time_runs<F>(runs: usize, warmup: usize, mut action: F) -> Result<Timing>
where
    F: FnMut() -> Result<(usize, usize)>,
{
    if runs == 0 {
        bail!("runs must be greater than zero");
    }
    for _ in 0..warmup {
        action()?;
    }
    let mut samples = Vec::with_capacity(runs);
    let mut observed = 0;
    let mut total = 0;
    for _ in 0..runs {
        let started = Instant::now();
        (observed, total) = action()?;
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(Timing::new(&mut samples, runs, observed, total))
}

fn catch_core<T>(label: &str, action: impl FnOnce() -> CoreResult<T>) -> Result<T> {
    let previous_hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let outcome = panic::catch_unwind(AssertUnwindSafe(action));
    panic::set_hook(previous_hook);
    match outcome {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(anyhow!("core {label} failed: {error}")),
        Err(payload) => Err(anyhow!(
            "core {label} panicked: {}",
            panic_message(payload.as_ref())
        )),
    }
}

pub fn list_entries(
    backend: &LocalBackend,
    path: &Path,
    options: &ListOptions,
) -> Result<Vec<Entry>> {
    let label = format!("listing for {}", path.display());
    catch_core(&label, || backend.list(path, options))
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        return (*message).to_owned();
    }
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    "unknown panic".to_owned()
}

pub fn measure_open(path: &Path, first_rows: usize, runs: usize, warmup: usize) -> Result<Timing> {
    let options = ListOptions::default();
    let label = format!("windowed listing for {}", path.display());
    time_runs(runs, warmup, || {
        let window = catch_core(&label, || {
            listing::list_window(path, &options, 0, first_rows)
        })?;
        if window.len() < first_rows {
            bail!(
                "expected at least {first_rows} windowed rows, got {}",
                window.len()
            );
        }
        Ok((window.len(), first_rows))
    })
}

pub fn filter_entries<'a>(entries: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let needle = query.to_ascii_lowercase();
    entries
        .iter()
        .filter(|entry| {
            entry
                .name
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains(&needle)
        })
        .collect()
}

pub fn measure_filter(
    entries: &[Entry],
    query: &str,
    runs: usize,
    warmup: usize,
) -> Result<Timing> {
    let total = entries.len();
    time_runs(runs, warmup, || {
        Ok((filter_entries(entries, query).len(), total))
    })
}

fn compare_entries(
    left: &Entry,
    right: &Entry,
    key: SortKey,
    direction: SortDirection,
) -> Ordering {
    if left.kind == EntryKind::Directory && right.kind != EntryKind::Directory {
        return Ordering::Less;
    }
    if left.kind != EntryKind::Directory && right.kind == EntryKind::Directory {
        return Ordering::Greater;
    }
    let key_order = match key {
        SortKey::Name => left.name.cmp(&right.name),
        SortKey::Size => left.size.cmp(&right.size),
        SortKey::Modified => left.modified.cmp(&right.modified),
        SortKey::Created => left.created.cmp(&right.created),
        SortKey::Accessed => left.accessed.cmp(&right.accessed),
        SortKey::Kind => left.kind.cmp(&right.kind),
    };
    let key_order = match direction {
        SortDirection::Ascending => key_order,
        SortDirection::Descending => key_order.reverse(),
    };
    key_order.then_with(|| left.name.cmp(&right.name))
}

struct KeySimulator {
    entries: Vec<Entry>,
    order: Vec<usize>,
    selected: usize,
    sort_key: SortKey,
    sort_direction: SortDirection,
    visible_rows: usize,
}

impl KeySimulator {
    fn new(entries: Vec<Entry>, options: &ListOptions, visible_rows: usize) -> Self {
        let mut order: Vec<usize> = (0..entries.len()).collect();
        order.sort_by(|&left, &right| {
            compare_entries(
                &entries[left],
                &entries[right],
                options.sort_key,
                options.sort_direction,
            )
        });
        Self {
            entries,
            order,
            selected: 0,
            sort_key: options.sort_key,
            sort_direction: options.sort_direction,
            visible_rows,
        }
    }

    fn step(&mut self) -> usize {
        self.selected = (self.selected + 1) % self.order.len();
        let start = self.selected.saturating_sub(self.visible_rows / 2);
        let end = (start + self.visible_rows).min(self.order.len());
        let mut window: Vec<usize> = self.order[start..end].to_vec();
        window.sort_unstable_by(|&left, &right| {
            compare_entries(
                &self.entries[left],
                &self.entries[right],
                self.sort_key,
                self.sort_direction,
            )
        });
        let selected_is_visible = window.contains(&self.order[self.selected]);
        usize::from(selected_is_visible) * window.len()
    }
}

pub fn measure_keypress(
    backend: &LocalBackend,
    path: &Path,
    runs: usize,
    warmup: usize,
) -> Result<Timing> {
    let options = ListOptions::default();
    let entries = list_entries(backend, path, &options)?;
    let total = entries.len();
    if total == 0 {
        bail!("no entries in {}", path.display());
    }
    let mut simulator = KeySimulator::new(entries, &options, VIEW_ROWS);
    for _ in 0..warmup {
        simulator.step();
    }
    let mut samples = Vec::with_capacity(runs);
    let mut observed = 0;
    for _ in 0..runs {
        let started = Instant::now();
        observed = simulator.step();
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(Timing::new(&mut samples, runs, observed, total))
}
