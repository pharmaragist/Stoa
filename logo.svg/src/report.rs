use crate::measure::Timing;

pub const OPEN_THRESHOLD_MS: f64 = 100.0;
pub const FILTER_THRESHOLD_MS: f64 = 100.0;
pub const KEYPRESS_PROXY_THRESHOLD_MS: f64 = 16.0;

pub struct Metric {
    pub name: &'static str,
    pub label: &'static str,
    pub fixture: &'static str,
    pub proxy: bool,
    pub threshold_ms: f64,
    pub timing: Timing,
    pub detail: String,
}

impl Metric {
    pub fn pass(&self) -> bool {
        self.timing.p95_ms <= self.threshold_ms
    }
}

pub struct Report {
    pub platform: &'static str,
    pub profile: &'static str,
    pub fixture_root: Option<String>,
    pub runs: usize,
    pub warmup: usize,
    pub metrics: Vec<Metric>,
    pub error: Option<String>,
}

impl Report {
    pub fn new(runs: usize, warmup: usize) -> Self {
        Self {
            platform: "linux-wayland",
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            fixture_root: None,
            runs,
            warmup,
            metrics: Vec::new(),
            error: None,
        }
    }

    pub fn pass(&self) -> bool {
        self.error.is_none() && !self.metrics.is_empty() && self.metrics.iter().all(Metric::pass)
    }

    pub fn to_json(&self) -> String {
        let mut json = String::new();
        json.push_str("{\n");
        json.push_str("  \"schema\": \"stoa-perf/1\",\n");
        json.push_str(&format!("  \"platform\": {},\n", quote(self.platform)));
        json.push_str(&format!("  \"profile\": {},\n", quote(self.profile)));
        json.push_str(&format!("  \"runs\": {},\n", self.runs));
        json.push_str(&format!("  \"warmup\": {},\n", self.warmup));
        match &self.fixture_root {
            Some(root) => json.push_str(&format!("  \"fixture_root\": {},\n", quote(root))),
            None => json.push_str("  \"fixture_root\": null,\n"),
        }
        match &self.error {
            Some(error) => json.push_str(&format!("  \"error\": {},\n", quote(error))),
            None => json.push_str("  \"error\": null,\n"),
        }
        json.push_str("  \"thresholds_ms\": {\n");
        json.push_str(&format!(
            "    \"directory_open_first_rows\": {:.3},\n",
            OPEN_THRESHOLD_MS
        ));
        json.push_str(&format!(
            "    \"filter_result_100k\": {:.3},\n",
            FILTER_THRESHOLD_MS
        ));
        json.push_str(&format!(
            "    \"keypress_to_frame_proxy\": {:.3}\n",
            KEYPRESS_PROXY_THRESHOLD_MS
        ));
        json.push_str("  },\n");
        json.push_str("  \"metrics\": [\n");
        for (index, metric) in self.metrics.iter().enumerate() {
            json.push_str("    {\n");
            json.push_str(&format!("      \"name\": {},\n", quote(metric.name)));
            json.push_str(&format!("      \"label\": {},\n", quote(metric.label)));
            json.push_str(&format!("      \"fixture\": {},\n", quote(metric.fixture)));
            json.push_str(&format!("      \"proxy\": {},\n", metric.proxy));
            json.push_str(&format!("      \"samples\": {},\n", metric.timing.runs));
            json.push_str(&format!("      \"p50_ms\": {:.3},\n", metric.timing.p50_ms));
            json.push_str(&format!("      \"p95_ms\": {:.3},\n", metric.timing.p95_ms));
            json.push_str(&format!("      \"p99_ms\": {:.3},\n", metric.timing.p99_ms));
            json.push_str(&format!("      \"min_ms\": {:.3},\n", metric.timing.min_ms));
            json.push_str(&format!("      \"max_ms\": {:.3},\n", metric.timing.max_ms));
            json.push_str(&format!(
                "      \"threshold_ms\": {:.3},\n",
                metric.threshold_ms
            ));
            json.push_str(&format!("      \"pass\": {},\n", metric.pass()));
            json.push_str(&format!("      \"detail\": {}\n", quote(&metric.detail)));
            json.push_str("    }");
            if index + 1 < self.metrics.len() {
                json.push(',');
            }
            json.push('\n');
        }
        json.push_str("  ],\n");
        json.push_str(&format!("  \"pass\": {}\n", self.pass()));
        json.push('}');
        json
    }

    pub fn to_human(&self) -> String {
        let mut text = String::new();
        text.push_str(&format!(
            "Stoa perf harness (platform {}, profile {})\n",
            self.platform, self.profile
        ));
        if let Some(root) = &self.fixture_root {
            text.push_str(&format!("fixture root: {root}\n"));
        }
        text.push_str(&format!(
            "runs: {}, warmup: {}, percentiles: p50 / p95 / p99\n\n",
            self.runs, self.warmup
        ));
        for metric in &self.metrics {
            let status = if metric.pass() { "PASS" } else { "FAIL" };
            text.push_str(&format!(
                "{:<36} {:>5}  p50 {:>9.3}  p95 {:>9.3}  p99 {:>9.3} ms / {:>7.3} ms  {:<4}  {}\n",
                metric.label,
                metric.fixture,
                metric.timing.p50_ms,
                metric.timing.p95_ms,
                metric.timing.p99_ms,
                metric.threshold_ms,
                status,
                metric.detail
            ));
        }
        if let Some(error) = &self.error {
            text.push_str(&format!("error: {error}\n"));
        }
        text.push_str(
            "proxy note: keypress-to-frame is CPU-only; cached core listing, core sort options,\n",
        );
        text.push_str("            and selection mutation; no GPUI frame or UI event loop yet.\n");
        if self.profile == "debug" {
            text.push_str("warning: debug profile; rerun with --release for valid timings.\n");
        }
        text.push_str(&format!(
            "overall: {}\n",
            if self.pass() { "PASS" } else { "FAIL" }
        ));
        text
    }
}

fn quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            control if control.is_control() => {
                quoted.push_str(&format!("\\u{:04x}", u32::from(control)));
            }
            ordinary => quoted.push(ordinary),
        }
    }
    quoted.push('"');
    quoted
}
