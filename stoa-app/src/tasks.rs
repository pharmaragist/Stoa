//! Zed-mirrored task runner configured via `tasks.toml`.
//!
//! Resolution order:
//! 1. Nearest ancestor containing `.stoa/tasks.toml` (replaces global config).
//! 2. Global config at `$XDG_CONFIG_HOME/stoa/tasks.toml` (`~/.config/stoa/tasks.toml`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

const TASKS_FILE: &str = "tasks.toml";
const LOCAL_CONFIG_DIR: &str = ".stoa";
const APP_DIR: &str = "stoa";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskSource {
    Global,
    Local,
}

impl TaskSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Local => ".stoa",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevealStrategy {
    #[default]
    Always,
    NoFocus,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HideStrategy {
    #[default]
    Never,
    Always,
    OnSuccess,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ShellConfig {
    #[default]
    System,
    Named(String),
    Program {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TaskDefinition {
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default = "default_true")]
    pub use_new_terminal: bool,
    #[serde(default = "default_true")]
    pub allow_concurrent_runs: bool,
    #[serde(default)]
    pub reveal: RevealStrategy,
    #[serde(default)]
    pub hide: HideStrategy,
    #[serde(default)]
    pub shell: ShellConfig,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
struct TasksFile {
    #[serde(default, alias = "tasks")]
    task: Vec<TaskDefinition>,
}

#[derive(Clone, Debug)]
pub struct TaskContext {
    pub dir: PathBuf,
    pub selected: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTask {
    pub label: String,
    pub source: TaskSource,
    pub source_path: PathBuf,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    pub use_new_terminal: bool,
    pub allow_concurrent_runs: bool,
    pub reveal: RevealStrategy,
    pub hide: HideStrategy,
    pub shell: ShellConfig,
    pub tags: Vec<String>,
}

pub fn global_tasks_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(APP_DIR).join(TASKS_FILE))
}

/// Walks upward from `dir` to find the nearest `.stoa/tasks.toml`.
pub fn find_local_tasks_path(dir: &Path) -> Option<PathBuf> {
    for ancestor in dir.ancestors() {
        let candidate = ancestor.join(LOCAL_CONFIG_DIR).join(TASKS_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Resolves the active `tasks.toml`. A local `.stoa/tasks.toml` completely
/// overrides the global config for tasks.
pub fn resolve_tasks_path(dir: &Path) -> Option<(PathBuf, TaskSource)> {
    resolve_tasks_path_with_global(dir, global_tasks_path().as_deref())
}

fn resolve_tasks_path_with_global(
    dir: &Path,
    global: Option<&Path>,
) -> Option<(PathBuf, TaskSource)> {
    if let Some(local) = find_local_tasks_path(dir) {
        return Some((local, TaskSource::Local));
    }
    global
        .filter(|path| path.is_file())
        .map(|path| (path.to_path_buf(), TaskSource::Global))
}

pub fn load_tasks_for_context(ctx: &TaskContext) -> Result<Vec<ResolvedTask>, String> {
    let Some((path, source)) = resolve_tasks_path(&ctx.dir) else {
        return Ok(Vec::new());
    };
    load_tasks_from_file(&path, source, ctx)
}

fn load_tasks_from_file(
    path: &Path,
    source: TaskSource,
    ctx: &TaskContext,
) -> Result<Vec<ResolvedTask>, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    let parsed: TasksFile = toml::from_str(&content)
        .map_err(|err| format!("invalid {}: {err}", path.display()))?;
    let project_root = if source == TaskSource::Local {
        path.parent()
            .and_then(Path::parent)
            .unwrap_or(&ctx.dir)
            .to_path_buf()
    } else {
        ctx.dir.clone()
    };
    let vars = build_vars(ctx, &project_root);
    let tasks = parsed
        .task
        .into_iter()
        .filter(|def| !def.label.trim().is_empty() && !def.command.trim().is_empty())
        .map(|def| resolve_task(def, source, path, &ctx.dir, &vars))
        .collect();
    Ok(tasks)
}

fn build_vars(ctx: &TaskContext, project_root: &Path) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    let dir_str = ctx.dir.to_string_lossy().into_owned();
    let root_str = project_root.to_string_lossy().into_owned();
    vars.insert("STOA_DIR".to_owned(), dir_str.clone());
    vars.insert("STOA_PROJECT_ROOT".to_owned(), root_str.clone());
    vars.insert("ZED_WORKTREE_ROOT".to_owned(), root_str);
    if let Some(name) = ctx.dir.file_name() {
        vars.insert(
            "STOA_DIR_NAME".to_owned(),
            name.to_string_lossy().into_owned(),
        );
    }
    if let Some(first) = ctx.selected.first() {
        let full = first.to_string_lossy().into_owned();
        vars.insert("STOA_FILE".to_owned(), full.clone());
        vars.insert("ZED_FILE".to_owned(), full);
        if let Some(name) = first.file_name() {
            let name = name.to_string_lossy().into_owned();
            vars.insert("STOA_FILENAME".to_owned(), name.clone());
            vars.insert("ZED_FILENAME".to_owned(), name);
        }
        if let Some(stem) = first.file_stem() {
            let stem = stem.to_string_lossy().into_owned();
            vars.insert("STOA_STEM".to_owned(), stem.clone());
            vars.insert("ZED_STEM".to_owned(), stem);
        }
    }
    if !ctx.selected.is_empty() {
        let joined = ctx
            .selected
            .iter()
            .map(|p| shell_quote(&p.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");
        vars.insert("STOA_SELECTED_FILES".to_owned(), joined.clone());
        vars.insert("ZED_SELECTED_FILES".to_owned(), joined);
    }
    if let Some(home) = dirs::home_dir() {
        vars.insert("HOME".to_owned(), home.to_string_lossy().into_owned());
    }
    vars
}

fn resolve_task(
    def: TaskDefinition,
    source: TaskSource,
    source_path: &Path,
    fallback_dir: &Path,
    vars: &BTreeMap<String, String>,
) -> ResolvedTask {
    let cwd = def
        .cwd
        .as_deref()
        .map(|raw| expand_vars(raw, vars))
        .map(PathBuf::from)
        .map(|p| {
            if p.is_absolute() {
                p
            } else {
                fallback_dir.join(p)
            }
        })
        .unwrap_or_else(|| fallback_dir.to_path_buf());
    let mut env = BTreeMap::new();
    for key in [
        "STOA_DIR",
        "STOA_PROJECT_ROOT",
        "STOA_FILE",
        "STOA_FILENAME",
        "STOA_STEM",
        "ZED_WORKTREE_ROOT",
        "ZED_FILE",
    ] {
        if let Some(val) = vars.get(key) {
            env.insert(key.to_owned(), val.clone());
        }
    }
    for (k, v) in def.env {
        env.insert(k, expand_vars(&v, vars));
    }
    ResolvedTask {
        label: expand_vars(&def.label, vars),
        source,
        source_path: source_path.to_path_buf(),
        command: expand_vars(&def.command, vars),
        args: def.args.into_iter().map(|a| expand_vars(&a, vars)).collect(),
        env,
        cwd,
        use_new_terminal: def.use_new_terminal,
        allow_concurrent_runs: def.allow_concurrent_runs,
        reveal: def.reveal,
        hide: def.hide,
        shell: def.shell,
        tags: def.tags,
    }
}

/// Expands `$VAR` and `${VAR}` placeholders for known task variables, leaving
/// unknown variables intact for the shell.
pub fn expand_vars(input: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                if let Some(rel_end) = input[i + 2..].find('}') {
                    let name = &input[i + 2..i + 2 + rel_end];
                    if let Some(val) = vars.get(name) {
                        out.push_str(val);
                    } else {
                        out.push_str(&input[i..i + 3 + rel_end]);
                    }
                    i += 3 + rel_end;
                    continue;
                }
            } else {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start {
                    let name = &input[start..end];
                    if let Some(val) = vars.get(name) {
                        out.push_str(val);
                    } else {
                        out.push_str(&input[i..end]);
                    }
                    i = end;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_owned();
    }
    if value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_./:=@".contains(&b))
    {
        return value.to_owned();
    }
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// Ordered list of terminal emulator binaries to try. Shared with `platform::open_terminal`.
pub fn terminal_candidates() -> Vec<String> {
    let mut candidates = Vec::new();
    if let Ok(term) = std::env::var("TERMINAL") {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            candidates.push(trimmed.to_owned());
        }
    }
    if let Some(term) = crate::kde::value("General", "TerminalApplication") {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            candidates.push(trimmed.to_owned());
        }
    }
    for fallback in ["konsole", "kitty", "foot", "alacritty", "ghostty", "wezterm"] {
        candidates.push(fallback.to_owned());
    }
    candidates
}

fn shell_program_and_args(shell: &ShellConfig) -> (String, Vec<String>) {
    match shell {
        ShellConfig::Program { program, args } => (program.clone(), args.clone()),
        ShellConfig::Named(name) if name != "system" && !name.is_empty() => {
            (name.clone(), Vec::new())
        }
        _ => (
            std::env::var("SHELL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/bin/sh".to_owned()),
            Vec::new(),
        ),
    }
}

/// Runs a resolved task either headless (`reveal = "never"`) or in a terminal.
/// Returns `Ok(Some(msg))` when a background task completes with a status note.
pub fn run_task(task: &ResolvedTask) -> Result<Option<String>, String> {
    let cwd = if task.cwd.is_dir() {
        task.cwd.as_path()
    } else {
        task.cwd.parent().unwrap_or(Path::new("/"))
    };
    if task.reveal == RevealStrategy::Never {
        let (shell_prog, mut shell_args) = shell_program_and_args(&task.shell);
        let mut command = if task.args.is_empty() {
            let mut cmd = Command::new(&shell_prog);
            cmd.args(shell_args.drain(..)).arg("-c").arg(&task.command);
            cmd
        } else {
            let mut cmd = Command::new(&task.command);
            cmd.args(&task.args);
            cmd
        };
        command.current_dir(cwd).envs(&task.env);
        let output = command
            .output()
            .map_err(|err| format!("Task \"{}\" failed to start: {err}", task.label))?;
        if output.status.success() {
            return Ok(Some(format!("Task \"{}\" finished", task.label)));
        }
        let detail = String::from_utf8_lossy(&output.stderr)
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("exited with {}", output.status));
        return Err(format!("Task \"{}\" failed: {detail}", task.label));
    }

    let (shell_prog, shell_args) = shell_program_and_args(&task.shell);
    let pause = match task.hide {
        HideStrategy::Always => "",
        HideStrategy::OnSuccess => {
            "\nif [ \"$__stoa_ec\" -ne 0 ]; then printf '\\n[exit %s] Press Enter to close... ' \"$__stoa_ec\"; read -r _; fi"
        }
        HideStrategy::Never => {
            "\nprintf '\\n[exit %s] Press Enter to close... ' \"$__stoa_ec\"; read -r _"
        }
    };
    let mut inner_args: Vec<String> = shell_args;
    let script = if task.args.is_empty() {
        format!("{}\n__stoa_ec=$?{pause}\nexit \"$__stoa_ec\"", task.command)
    } else {
        format!("\"$@\"\n__stoa_ec=$?{pause}\nexit \"$__stoa_ec\"")
    };
    inner_args.push("-c".to_owned());
    inner_args.push(script);
    if !task.args.is_empty() {
        inner_args.push("--".to_owned());
        inner_args.push(task.command.clone());
        inner_args.extend(task.args.iter().cloned());
    }

    for terminal in terminal_candidates() {
        let mut cmd = Command::new(&terminal);
        cmd.current_dir(cwd).envs(&task.env);
        let base = Path::new(&terminal)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&terminal);
        match base {
            "wezterm" => {
                cmd.args(["start", "--"]).arg(&shell_prog).args(&inner_args);
            }
            "kitty" | "foot" => {
                cmd.arg(&shell_prog).args(&inner_args);
            }
            _ => {
                cmd.arg("-e").arg(&shell_prog).args(&inner_args);
            }
        }
        match cmd.spawn() {
            Ok(_) => return Ok(None),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(format!(
                    "Task \"{}\" failed to launch terminal {terminal}: {err}",
                    task.label
                ));
            }
        }
    }
    Err("No terminal emulator found".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn local_stoa_tasks_override_global_and_walk_ancestors() {
        let root = TempDir::new().expect("tempdir");
        let global = root.path().join("global-tasks.toml");
        std::fs::write(&global, "[[task]]\nlabel = \"Global\"\ncommand = \"echo g\"\n").unwrap();

        let project = root.path().join("proj");
        let nested = project.join("src/sub");
        std::fs::create_dir_all(&nested).unwrap();

        // Without local `.stoa/tasks.toml`, global config applies.
        assert_eq!(
            resolve_tasks_path_with_global(&nested, Some(&global)),
            Some((global.clone(), TaskSource::Global))
        );

        // `.stoa/` without `tasks.toml` does not hide global config.
        std::fs::create_dir_all(project.join(".stoa")).unwrap();
        assert_eq!(
            resolve_tasks_path_with_global(&nested, Some(&global)),
            Some((global.clone(), TaskSource::Global))
        );

        // `.stoa/tasks.toml` replaces global config for project and subfolders.
        let local = project.join(".stoa/tasks.toml");
        std::fs::write(&local, "[[task]]\nlabel = \"Local\"\ncommand = \"echo l\"\n").unwrap();
        assert_eq!(
            resolve_tasks_path_with_global(&nested, Some(&global)),
            Some((local, TaskSource::Local))
        );
    }

    #[test]
    fn expands_known_vars_and_preserves_unknown() {
        let ctx = TaskContext {
            dir: PathBuf::from("/work/app"),
            selected: vec![PathBuf::from("/work/app/main.rs")],
        };
        let vars = build_vars(&ctx, Path::new("/work"));
        assert_eq!(
            expand_vars("echo $STOA_FILE ${ZED_WORKTREE_ROOT} $UNKNOWN ${OTHER}", &vars),
            "echo /work/app/main.rs /work $UNKNOWN ${OTHER}"
        );
    }

    #[test]
    fn parses_zed_style_toml_tasks() {
        let dir = TempDir::new().expect("tempdir");
        let file = dir.path().join("tasks.toml");
        std::fs::write(
            &file,
            r#"
[[tasks]]
label = "Check"
command = "cargo"
args = ["check", "-p", "$STOA_DIR_NAME"]
cwd = "$STOA_PROJECT_ROOT"
reveal = "never"
hide = "on_success"
tags = ["rust", "check"]
[tasks.env]
RUST_LOG = "info"
"#,
        )
        .unwrap();
        let ctx = TaskContext {
            dir: dir.path().to_path_buf(),
            selected: Vec::new(),
        };
        let tasks = load_tasks_from_file(&file, TaskSource::Local, &ctx).expect("parse");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].label, "Check");
        assert_eq!(tasks[0].reveal, RevealStrategy::Never);
        assert_eq!(tasks[0].hide, HideStrategy::OnSuccess);
        assert_eq!(tasks[0].env.get("RUST_LOG").map(String::as_str), Some("info"));
    }
}
