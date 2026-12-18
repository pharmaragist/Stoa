mod fixtures;
mod measure;
mod report;

use std::env;
use std::process::ExitCode;

use stoa_core::api::ListOptions;
use stoa_core::local::LocalBackend;

use crate::fixtures::Fixtures;
use crate::measure::Timing;
use crate::report::{
    FILTER_THRESHOLD_MS, KEYPRESS_PROXY_THRESHOLD_MS, Metric, OPEN_THRESHOLD_MS, Report,
};

const HELP: &str = "\
Stoa performance harness (Linux, Wayland only; no X11)

Usage:
  cargo run --release -p stoa-bench -- [OPTIONS]

Options:
  --runs N          measured iterations per metric (default: 21, minimum: 5)
  --warmup N        untimed warmup iterations per metric (default: 3)
  --no-human        suppress the human summary on stderr
  -h, --help        print this help

Output:
  stdout            one JSON report
  stderr            human-readable summary unless --no-human

Exit status:
  0                 every threshold passed
  1                 a threshold failed or a benchmark could not run

Thresholds on p95:
  directory open to first rows (10k and 100k)   < 100 ms
  filter result (100k)                          < 100 ms
  keypress-to-frame proxy (100k)                < 16 ms

Directory open metrics time list_window(offset 0, limit 50); filter and proxy
use one cached full core listing outside the timed region.

The keypress-to-frame metric is a CPU-only proxy: a cached core listing,
core sort options, and a simulated selection and visible-window mutation.
No GPUI frame or UI event loop exists yet.
";

struct Config {
    runs: usize,
    warmup: usize,
    human: bool,
}

enum Parsed {
    Help,
    Run(Config),
    Error(String),
}

struct MetricSpec {
    name: &'static str,
    label: &'static str,
    fixture: &'static str,
    proxy: bool,
    threshold_ms: f64,
}

const OPEN_10K: MetricSpec = MetricSpec {
    name: "directory_open_first_rows_10k",
    label: "Directory open to first rows (10k)",
    fixture: "10k",
    proxy: false,
    threshold_ms: OPEN_THRESHOLD_MS,
};

const OPEN_100K: MetricSpec = MetricSpec {
    name: "directory_open_first_rows",
    label: "Directory open to first rows",
    fixture: "100k",
    proxy: false,
    threshold_ms: OPEN_THRESHOLD_MS,
};

const FILTER_100K: MetricSpec = MetricSpec {
    name: "filter_result_100k",
    label: "Filter result",
    fixture: "100k",
    proxy: false,
    threshold_ms: FILTER_THRESHOLD_MS,
};

const KEYPRESS_PROXY: MetricSpec = MetricSpec {
    name: "keypress_to_frame_proxy",
    label: "Keypress-to-frame proxy (CPU only)",
    fixture: "100k",
    proxy: true,
    threshold_ms: KEYPRESS_PROXY_THRESHOLD_MS,
};

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let config = match parse(&arguments) {
        Parsed::Help => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Parsed::Error(error) => {
            let mut report = Report::new(0, 0);
            report.error = Some(error.to_string());
            println!("{}", report.to_json());
            eprint!("{}", report.to_human());
            return ExitCode::FAILURE;
        }
        Parsed::Run(config) => config,
    };
    let report = run(&config);
    println!("{}", report.to_json());
    if config.human {
        eprint!("{}", report.to_human());
    }
    if report.pass() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn parse(arguments: &[String]) -> Parsed {
    let mut config = Config {
        runs: 21,
        warmup: 3,
        human: true,
    };
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "-h" | "--help" => return Parsed::Help,
            "--no-human" => {
                config.human = false;
                index += 1;
            }
            "--runs" | "--warmup" => {
                let flag = arguments[index].clone();
                if index + 1 >= arguments.len() {
                    return Parsed::Error(format!("{flag} requires a value"));
                }
                let value = &arguments[index + 1];
                let parsed = value.parse::<usize>();
                let number = match parsed {
                    Ok(number) => number,
                    Err(error) => {
                        return Parsed::Error(format!("invalid value for {flag}: {error}"));
                    }
                };
                if flag == "--runs" {
                    config.runs = number;
                } else {
                    config.warmup = number;
                }
                index += 2;
            }
            other => return Parsed::Error(format!("unknown option: {other}")),
        }
    }
    if config.runs < 5 {
        return Parsed::Error("--runs must be at least 5".into());
    }
    Parsed::Run(config)
}

fn run(config: &Config) -> Report {
    let mut report = Report::new(config.runs, config.warmup);
    let fixtures = match Fixtures::generate() {
        Ok(fixtures) => fixtures,
        Err(error) => {
            report.error = Some(error.to_string());
            return report;
        }
    };
    report.fixture_root = Some(fixtures.root().display().to_string());
    let backend = LocalBackend::new();

    let open_10k = match measure::measure_open(
        &fixtures.dir_10k,
        measure::DEFAULT_FIRST_ROWS,
        config.runs,
        config.warmup,
    ) {
        Ok(timing) => timing,
        Err(error) => {
            report.error = Some(error.to_string());
            return report;
        }
    };
    let open_10k_detail = format!(
        "list_window offset 0 limit {} returned {} rows; no full-list read",
        open_10k.total, open_10k.observed
    );
    push_metric(&mut report, OPEN_10K, open_10k, open_10k_detail);

    let open_100k = match measure::measure_open(
        &fixtures.dir_100k,
        measure::DEFAULT_FIRST_ROWS,
        config.runs,
        config.warmup,
    ) {
        Ok(timing) => timing,
        Err(error) => {
            report.error = Some(error.to_string());
            return report;
        }
    };
    let open_100k_detail = format!(
        "list_window offset 0 limit {} returned {} rows; no full-list read",
        open_100k.total, open_100k.observed
    );
    push_metric(&mut report, OPEN_100K, open_100k, open_100k_detail);

    let entries = match measure::list_entries(&backend, &fixtures.dir_100k, &ListOptions::default())
    {
        Ok(entries) => entries,
        Err(error) => {
            report.error = Some(error.to_string());
            return report;
        }
    };
    let query = measure::DEFAULT_FILTER_QUERY;
    let filter = match measure::measure_filter(&entries, query, config.runs, config.warmup) {
        Ok(timing) => timing,
        Err(error) => {
            report.error = Some(error.to_string());
            return report;
        }
    };
    let filter_detail = format!(
        "query \"{query}\"; {} matches of {} entries",
        filter.observed, filter.total
    );
    push_metric(&mut report, FILTER_100K, filter, filter_detail);

    let keypress =
        match measure::measure_keypress(&backend, &fixtures.dir_100k, config.runs, config.warmup) {
            Ok(timing) => timing,
            Err(error) => {
                report.error = Some(error.to_string());
                return report;
            }
        };
    let keypress_detail = format!(
        "{} visible rows of {} entries; core SortKey::Name, selection walk",
        keypress.observed, keypress.total
    );
    push_metric(&mut report, KEYPRESS_PROXY, keypress, keypress_detail);
    report
}

fn push_metric(report: &mut Report, spec: MetricSpec, timing: Timing, detail: String) {
    report.metrics.push(Metric {
        name: spec.name,
        label: spec.label,
        fixture: spec.fixture,
        proxy: spec.proxy,
        threshold_ms: spec.threshold_ms,
        timing,
        detail,
    });
}
