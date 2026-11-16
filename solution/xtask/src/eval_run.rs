//! One eval or red-team run: the cases, the run's name and metadata, then promptfoo in Docker.

use crate::settings::{injection_threshold, model, ran_by};
use crate::stack::ensure_env_file;
use crate::{PROJECT, compose, http_get, models, root, runname, step, testsets, utc_date, utc_now};
use anyhow::{Context, Result, bail};
use std::process::Command;

/// Which suite a run uses: the eval cases or the red-team attacks.
pub(crate) struct Suite {
    kind: &'static str,
    /// promptfoo config, on the host (for case ids and defaults) and inside the container.
    host_config: &'static str,
    container_config: &'static str,
    /// Where the test cases are listed (the config itself, or a separate tests file).
    cases_file: &'static str,
}
pub(crate) const EVAL_SUITE: Suite = Suite {
    kind: "eval",
    host_config: "evaluation/eval-harness/promptfooconfig.yaml",
    container_config: "/evals/promptfooconfig.yaml",
    cases_file: "evaluation/eval-harness/promptfooconfig.yaml",
};
pub(crate) const REDTEAM_SUITE: Suite = Suite {
    kind: "redteam",
    host_config: "evaluation/eval-harness/redteam/promptfooconfig.yaml",
    container_config: "/evals/redteam/promptfooconfig.yaml",
    cases_file: "evaluation/eval-harness/redteam/redteam.yaml",
};

/// What `cargo xtask eval` and `cargo xtask redteam run` were asked for.
pub(crate) struct EvalArgs<'a> {
    pub build: bool,
    pub repeat: Option<u32>,
    pub filter: Option<String>,
    pub label: Option<String>,
    /// Pinned config versions (ADR 0007): `<coworker>@<version>`.
    pub config_versions: &'a [String],
    /// The test set; None for the red team, which lists its attacks in one generated file.
    pub set: Option<&'a str>,
}

/// One eval run: rebuild the agent if asked, run the promptfoo service, keep the run file.
/// Returns true when every trial passed.
pub(crate) fn eval(suite: &Suite, args: &EvalArgs) -> Result<bool> {
    ensure_env_file()?;
    let missing = crate::bootstrap::missing_credentials();
    if !missing.is_empty() {
        anyhow::bail!("{} not in .env yet: start the stack once with `cargo xtask up`, which creates them", missing.join(", "));
    }
    check_pins(args.config_versions)?;
    // Check the filter before building anything: it also decides the run's name.
    let config = std::fs::read_to_string(root().join(suite.host_config)).with_context(|| format!("reading {}", suite.host_config))?;
    let cases = Cases::load(suite, args.set)?;
    let selected = runname::matching(&cases.all, args.filter.as_deref())?;
    if selected.is_empty() {
        bail!("--filter matches no test case");
    }
    let trials = args.repeat.unwrap_or_else(|| config_repeat(&config));
    if args.build {
        step("Building and starting the platform (agent, gateway, MCP servers)");
        compose(&["--profile", "platform", "up", "-d", "--build", "--wait", "agent"])?;
    }
    if http_get("127.0.0.1", 3100, "/api/public/health").is_none() {
        println!("Note: Langfuse is not running (cargo xtask up --observability); the run is kept locally only.");
    }
    let git = GitState::now();
    if git.dirty {
        println!("Note: uncommitted changes; this run is marked -dirty and can't be reproduced from a commit.");
    }
    let model = model();
    let scope = cases.scope(&selected);
    let run_name = run_name(suite, &model, &scope, trials, &git, args.label.as_deref());
    let info = RunInfo { model: &model, scope: &scope, selected: &selected, total: cases.all.len(), filter: args.filter.as_deref(), trials, label: args.label.as_deref(), git: &git };
    let meta = cases.add_to_meta(run_meta(suite, &info, args.config_versions), &selected);
    step(&format!("{} run {run_name} ({} cases x {trials})", if suite.kind == "redteam" { "Red-team" } else { "Eval" }, selected.len()));
    let passed = run_promptfoo(suite, &run_name, &meta, (selected.len() as u32) * trials, args, cases.promptfoo_filter(&selected, args.filter.as_deref()))?;
    println!("\nRun kept as evaluation/eval-results/runs/{run_name}.json. Open it with: cargo xtask view");
    Ok(passed)
}

fn check_pins(config_versions: &[String]) -> Result<()> {
    let pin = regex::Regex::new(r"^[a-z0-9-]+@\d+$").unwrap();
    match config_versions.iter().find(|c| !pin.is_match(c)) {
        Some(bad) => bail!("--config {bad}: expected <coworker>@<version>, e.g. eng-api-gateway@2"),
        None => Ok(()),
    }
}

/// The cases a run can pick from: a test set's (one file per case in
/// evaluation/eval-harness/tests/), or the suite's own list.
struct Cases {
    /// (id, description)
    all: Vec<(String, String)>,
    set: Option<(testsets::TestSet, Vec<testsets::TestCase>)>,
}

impl Cases {
    fn load(suite: &Suite, set: Option<&str>) -> Result<Self> {
        let Some(name) = set else {
            let text = std::fs::read_to_string(root().join(suite.cases_file)).with_context(|| format!("reading {} (for the red team: cargo xtask redteam generate)", suite.cases_file))?;
            return Ok(Cases { all: runname::cases(&text), set: None });
        };
        let tests = testsets::load_tests()?;
        let s = testsets::load_set(name)?;
        let missing: Vec<&str> = s.cases.iter().filter(|id| !tests.iter().any(|t| &t.id == *id)).map(String::as_str).collect();
        if !missing.is_empty() {
            bail!("set {name} names cases that don't exist: {}", missing.join(", "));
        }
        let all = s.cases.iter().filter_map(|id| tests.iter().find(|t| &t.id == id).map(|t| (t.id.clone(), t.description.clone()))).collect();
        Ok(Cases { all, set: Some((s, tests)) })
    }

    fn ids(&self) -> Vec<String> {
        self.all.iter().map(|c| c.0.clone()).collect()
    }

    /// The run name's scope part: `full`, the cases run, and the set unless it is the default.
    fn scope(&self, selected: &[String]) -> String {
        let part = runname::scope(selected, &self.ids());
        match &self.set {
            Some((s, _)) if s.name != "default" && part == "full" => format!("set-{}", runname::slug(&s.name)),
            Some((s, _)) if s.name != "default" => format!("set-{}-{part}", runname::slug(&s.name)),
            _ => part,
        }
    }

    /// promptfoo runs exactly the selected cases of a set; otherwise the user's filter.
    fn promptfoo_filter(&self, selected: &[String], filter: Option<&str>) -> Option<String> {
        match &self.set {
            Some(_) => Some(testsets::filter_for(selected)),
            None => filter.map(str::to_string),
        }
    }

    /// The test set (name, a fingerprint of its cases' contents, the cases run).
    fn add_to_meta(&self, mut meta: serde_json::Value, selected: &[String]) -> serde_json::Value {
        if let Some((s, tests)) = &self.set {
            meta["set"] = serde_json::json!({ "name": s.name, "description": s.description, "fingerprint": testsets::fingerprint(tests, selected), "cases": selected });
        }
        meta
    }
}

/// The run's name (docs/README: run names).
fn run_name(suite: &Suite, model: &str, scope: &str, trials: u32, git: &GitState, label: Option<&str>) -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let when = format!("{}T{:02}{:02}", utc_date(), secs % 86_400 / 3_600, secs % 3_600 / 60);
    runname::name(&runname::NameParts {
        kind: suite.kind,
        model,
        scope,
        trials,
        commit: git.commit.as_deref(),
        dirty: git.dirty,
        label,
        when: &when,
        rand: &uuid::Uuid::new_v4().simple().to_string()[..4],
    })
}

/// promptfoo in Docker. `--use-aliases`: the Collector sends spans to "promptfoo:4319", which
/// only resolves with it. True when every trial passed.
fn run_promptfoo(suite: &Suite, run_name: &str, meta: &serde_json::Value, trials_total: u32, args: &EvalArgs, filter: Option<String>) -> Result<bool> {
    std::fs::create_dir_all(root().join("evaluation").join("eval-results").join("runs"))?;
    let status = Command::new("docker")
        .current_dir(root())
        .args(["compose", "-p", PROJECT, "--profile", "eval", "--profile", "platform", "--profile", "observability"])
        .args(["run", "--rm", "--use-aliases", "promptfoo"])
        .env("RUN_NAME", run_name)
        .env("RUN_KIND", suite.kind)
        .env("CONFIG", suite.container_config)
        .env("PROGRESS_TOTAL", trials_total.to_string())
        .env("RUN_META", meta.to_string())
        .env("REPEAT", args.repeat.map(|r| r.to_string()).unwrap_or_default())
        .env("FILTER", filter.unwrap_or_default())
        .env("CONFIG_VERSIONS", args.config_versions.join(","))
        .status()
        .context("running docker compose (is Docker running?)")?;
    Ok(status.success())
}

/// `evaluateOptions.repeat` from the config (5 if not set).
fn config_repeat(config: &str) -> u32 {
    config.lines().find_map(|l| l.trim().strip_prefix("repeat:").and_then(|v| v.split('#').next()).and_then(|v| v.trim().parse().ok())).unwrap_or(5)
}

/// The repository's state when the run started. Results and models/ are gitignored, so a run
/// itself never makes the tree dirty.
struct GitState {
    /// Short commit.
    commit: Option<String>,
    branch: Option<String>,
    /// Uncommitted changes.
    dirty: bool,
}

impl GitState {
    fn now() -> Self {
        GitState { commit: git(&["rev-parse", "--short=7", "HEAD"]), branch: git(&["rev-parse", "--abbrev-ref", "HEAD"]), dirty: git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty()) }
    }
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").current_dir(root()).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// What a run is, for its metadata.
struct RunInfo<'a> {
    model: &'a str,
    scope: &'a str,
    selected: &'a [String],
    total: usize,
    filter: Option<&'a str>,
    trials: u32,
    label: Option<&'a str>,
    git: &'a GitState,
}

/// What the run name leaves out (docs/README: run names). Stored as `runMeta` in the run file,
/// shown in the viewer and attached to the Langfuse experiment.
fn run_meta(suite: &Suite, run: &RunInfo, config_versions: &[String]) -> serde_json::Value {
    serde_json::json!({
        "kind": suite.kind,
        "scope": run.scope,
        "cases": run.selected,
        "case_count": run.selected.len(),
        "total_cases": run.total,
        "filter": run.filter,
        "trials": run.trials,
        "label": run.label,
        "git": { "commit": run.git.commit, "branch": run.git.branch, "dirty": run.git.dirty },
        "versions": instruction_versions(),
        "model": served_model(run.model),
        "classifier": classifier(),
        // Pinned config versions (ADR 0007); other coworkers run their current version.
        "config_versions": config_versions,
        "ran_by": ran_by().0,
        "host": ran_by().1,
        "started_at": utc_now()
    })
}

/// The platform instructions' version and each template's, read from crates/core/src/config/templates.rs.
fn instruction_versions() -> serde_json::Value {
    let core = std::fs::read_to_string(root().join("crates").join("core").join("src").join("config").join("templates.rs")).unwrap_or_default();
    let platform = regex::Regex::new(r#"PLATFORM_INSTRUCTIONS_VERSION: &str = "([^"]+)""#).unwrap().captures(&core).map(|c| c[1].to_string());
    let templates: Vec<String> = regex::Regex::new(r#"id: "([a-z-]+)",\s*version: (\d+),"#).unwrap().captures_iter(&core).map(|c| format!("{}/v{}", &c[1], &c[2])).collect();
    serde_json::json!({ "platform_instructions": platform, "templates": templates })
}

/// The model as Ollama serves it: digest and context window (a silent change shows up here).
/// ureq, not http_get: Ollama answers with chunked encoding.
fn served_model(model: &str) -> serde_json::Value {
    let tags = ureq::get("http://127.0.0.1:11434/api/tags").call().ok().and_then(|r| r.into_json::<serde_json::Value>().ok());
    let digest = tags.as_ref().and_then(|t| t["models"].as_array()?.iter().find(|m| m["name"] == model).and_then(|m| m["digest"].as_str().map(|d| d[..12.min(d.len())].to_string())));
    let num_ctx = ureq::post("http://127.0.0.1:11434/api/show")
        .send_json(serde_json::json!({ "model": model }))
        .ok()
        .and_then(|r| r.into_json::<serde_json::Value>().ok())
        .and_then(|v| v["parameters"].as_str().and_then(|p| p.lines().find_map(|l| l.trim().strip_prefix("num_ctx").map(|n| n.trim().to_string()))))
        .unwrap_or_else(|| "4096 (Ollama default)".into());
    serde_json::json!({ "name": model, "digest": digest, "context_window": num_ctx })
}

/// The injection classifier: which model, at which threshold, and whether it is downloaded.
fn classifier() -> serde_json::Value {
    let threshold = injection_threshold();
    serde_json::json!({
        "model": models::INJECTION_REPO,
        "revision": &models::INJECTION_REVISION[..8],
        "threshold": threshold,
        "present": root().join(models::INJECTION_DIR).join("model.onnx").exists()
    })
}
