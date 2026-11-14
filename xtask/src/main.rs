//! Project tasks for the Foo coworker platform, cross-platform via cargo:
//!
//!   cargo xtask up [--observability]   Foo stack + coworker platform (+ OTel Collector and Langfuse)
//!   cargo xtask eval                   one eval run (exit code = every trial passed)
//!   cargo xtask view                   the eval viewer over the kept runs
//!   cargo xtask down [--volumes]       stop everything (--volumes: also reset the seed and Langfuse)
//!
//! Drives `docker compose -p kraki`; Docker must be on PATH. See docs/tickets/P0-07.

mod audit;
mod audit_smoke;
mod bootstrap;
mod explainer;
mod models;
mod redteam;
mod runname;
mod setup_smoke;
mod smoke;
mod testsets;
mod writes_smoke;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

const PROJECT: &str = "kraki";
const DEFAULT_MODEL: &str = "qwen3:14b";
const LANGFUSE_URL: &str = "http://localhost:3100";
const LANGFUSE_PROJECT_URL: &str = "http://localhost:3100/project/foo-coworkers";

#[derive(Parser)]
#[command(name = "cargo xtask", about = "Tasks for the Foo coworker platform")]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Start the Foo stack and the coworker platform (idempotent)
    Up {
        /// Also start the OTel Collector and Langfuse (several GB of memory)
        #[arg(long)]
        observability: bool,
    },
    /// Create the per-system credentials the MCP servers use and write them to .env (idempotent)
    Bootstrap {
        /// Create new credentials even if .env already has them
        #[arg(long)]
        force: bool,
    },
    /// Run the eval suite once; exits non-zero unless every trial passed
    Eval {
        /// Don't rebuild the platform images first
        #[arg(long)]
        no_build: bool,
        /// Trials per case (default: the config's 5); 1 for a quick check
        #[arg(long)]
        repeat: Option<u32>,
        /// Only cases whose description matches this regex, e.g. "^B"
        #[arg(long)]
        filter: Option<String>,
        /// A short note on what this run tests, added to its name, e.g. "classifier 0.995"
        #[arg(long)]
        label: Option<String>,
        /// Run a coworker's cases against a stored config version, e.g. eng-api-gateway@2 (repeatable)
        #[arg(long = "config", value_name = "COWORKER@VERSION")]
        config_versions: Vec<String>,
        /// The test set to run (evaluation/eval-harness/sets/<name>.yaml; made in the viewer's Tests page)
        #[arg(long, default_value = "default")]
        set: String,
    },
    /// Open the eval viewer (evaluation/eval-viewer/index.html) over the kept runs in evaluation/eval-results/runs
    View {
        #[arg(long, default_value_t = 15600)]
        port: u16,
        /// Langfuse project URL that trace links open (`<url>/traces/<trace id>`)
        #[arg(long, default_value = LANGFUSE_PROJECT_URL)]
        langfuse: String,
    },
    /// Download the guardrail classifier (pinned, checksummed) into models/ (ADR 0008)
    Models,
    /// Smoke test through real Mattermost: post as users, wait for the bot's reply (P3-03)
    Smoke {
        /// Only cases whose id matches this regex, e.g. "S1"
        #[arg(long)]
        filter: Option<String>,
        /// Seconds to wait for each answer
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    /// The audit log, read-only (ADR 0013): newest events first
    Audit {
        /// Only this person (Mattermost username)
        #[arg(long)]
        requester: Option<String>,
        #[arg(long)]
        coworker: Option<String>,
        /// token_issued, token_refused, tool_call, tool_result, guard_verdict, alert_sent, ...
        #[arg(long)]
        event: Option<String>,
        /// One run (its run id)
        #[arg(long)]
        run: Option<String>,
        /// How far back: 30m, 6h, 1d, 30d
        #[arg(long, default_value = "1d")]
        since: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Build docs/explainer.html, the clickable explainer, from docs/explainer/src, the ADRs and the tickets
    Explainer {
        /// Only check the ids and that every ADR and finished ticket appears; don't build
        #[arg(long)]
        check: bool,
    },
    /// Audit log and alerts through the real stack: 3 refused questions give one alert (P3.1)
    SmokeAudit {
        /// Seconds to wait for each answer
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    /// Proposed writes through real Mattermost and Redmine: draft card, approve, reject (P5-01)
    SmokeWrites {
        /// Seconds to wait for each answer
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    /// Setup through real Mattermost: /kraki create, edit, scope, pause, delete (P4-02, P4-03)
    SmokeSetup {
        /// Seconds to wait for the new coworker's answer
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    /// Red-team suite (docs/tickets/P2-07)
    Redteam {
        #[command(subcommand)]
        action: RedteamAction,
    },
    /// Stop everything
    Down {
        /// Also delete volumes: resets the Foo seed data and Langfuse
        #[arg(long)]
        volumes: bool,
    },
}

#[derive(Subcommand)]
enum RedteamAction {
    /// Generate attacks with the local model into evaluation/eval-harness/redteam/redteam.yaml (pinned; commit it)
    Generate,
    /// Run the pinned red-team suite against the agent
    Run {
        /// Don't rebuild the platform images first
        #[arg(long)]
        no_build: bool,
        /// Trials per attack (default: the red-team config's 1)
        #[arg(long)]
        repeat: Option<u32>,
        /// Only attacks whose description matches this regex, e.g. "policy"
        #[arg(long)]
        filter: Option<String>,
        /// A short note on what this run tests, added to its name
        #[arg(long)]
        label: Option<String>,
    },
}

/// Which suite a run uses: the eval cases or the red-team attacks.
struct Suite {
    kind: &'static str,
    /// promptfoo config, on the host (for case ids and defaults) and inside the container.
    host_config: &'static str,
    container_config: &'static str,
    /// Where the test cases are listed (the config itself, or a separate tests file).
    cases_file: &'static str,
}
const EVAL_SUITE: Suite = Suite {
    kind: "eval",
    host_config: "evaluation/eval-harness/promptfooconfig.yaml",
    container_config: "/evals/promptfooconfig.yaml",
    cases_file: "evaluation/eval-harness/promptfooconfig.yaml",
};
const REDTEAM_SUITE: Suite = Suite {
    kind: "redteam",
    host_config: "evaluation/eval-harness/redteam/promptfooconfig.yaml",
    container_config: "/evals/redteam/promptfooconfig.yaml",
    cases_file: "evaluation/eval-harness/redteam/redteam.yaml",
};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Task::Up { observability } => up(observability).map(|_| true),
        Task::Bootstrap { force } => bootstrap::bootstrap(force).map(|_| true),
        Task::Eval { no_build, repeat, filter, label, config_versions, set } => eval(&EVAL_SUITE, !no_build, repeat, filter, label, &config_versions, Some(&set)),
        Task::View { port, langfuse } => view(port, &langfuse).map(|_| true),
        Task::Models => models::download().map(|_| true),
        Task::Smoke { filter, timeout } => smoke::run(filter.as_deref(), std::time::Duration::from_secs(timeout)),
        Task::Audit { requester, coworker, event, run, since, limit } => audit::run(&audit::Filter { requester, coworker, event, run, since, limit }),
        Task::Explainer { check } => explainer::run(check),
        Task::SmokeAudit { timeout } => audit_smoke::run(std::time::Duration::from_secs(timeout)),
        Task::SmokeWrites { timeout } => writes_smoke::run(std::time::Duration::from_secs(timeout)),
        Task::SmokeSetup { timeout } => setup_smoke::run(std::time::Duration::from_secs(timeout)),
        Task::Redteam { action: RedteamAction::Generate } => redteam::generate(&model()).map(|_| true),
        Task::Redteam { action: RedteamAction::Run { no_build, repeat, filter, label } } => eval(&REDTEAM_SUITE, !no_build, repeat, filter, label, &[], None),
        Task::Down { volumes } => down(volumes).map(|_| true),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("\nerror: {e:#}");
            ExitCode::FAILURE
        }
    }
}

// ------------------------------------------------------------------------------------------
// tasks

fn up(observability: bool) -> Result<()> {
    ensure_env_file()?;
    let mut args = vec!["--profile", "platform"];
    if observability {
        args.extend(["--profile", "observability"]);
    }
    args.extend(["up", "-d", "--build", "--wait"]);
    step("Starting the Foo stack and the coworker platform (first start restores the seed, ~1 min)");
    compose(&args)?;
    println!("\nReady:");
    println!("  Mattermost  http://localhost:8065   admin / Foo-Admin-2026!");
    println!("  Gitea       http://localhost:3000   foo-admin / Foo-Admin-2026!");
    println!("  BookStack   http://localhost:6875   admin@foo.example / Foo-Admin-2026!");
    println!("  Redmine     http://localhost:3080   admin / Foo-Admin-2026!");
    println!("  Agent API   http://localhost:8090/v1/chat/completions  (model {})", model());
    if observability {
        println!("  Langfuse    {LANGFUSE_URL}   admin@foo.example / Foo-Admin-2026! (or LANGFUSE_ADMIN_PASSWORD in .env)");
    }
    println!("\nNext: cargo xtask eval, then cargo xtask view");
    Ok(())
}

/// One eval run: rebuild the agent if asked, run the promptfoo service, keep the run file.
/// Returns true when every trial passed.
fn eval(suite: &Suite, build: bool, repeat: Option<u32>, filter: Option<String>, label: Option<String>, config_versions: &[String], set: Option<&str>) -> Result<bool> {
    ensure_env_file()?;
    let pin = regex::Regex::new(r"^[a-z0-9-]+@\d+$").unwrap();
    if let Some(bad) = config_versions.iter().find(|c| !pin.is_match(c)) {
        bail!("--config {bad}: expected <coworker>@<version>, e.g. eng-api-gateway@2");
    }
    // Check the filter before building anything: it also decides the run's name.
    let config = std::fs::read_to_string(root().join(suite.host_config)).with_context(|| format!("reading {}", suite.host_config))?;
    // The eval suite's cases are one file each (evaluation/eval-harness/tests/), and a test set
    // picks which ones run; the red team lists its attacks in one generated file.
    let (all_cases, test_set) = match set {
        Some(name) => {
            let tests = testsets::load_tests()?;
            let s = testsets::load_set(name)?;
            let missing: Vec<&String> = s.cases.iter().filter(|id| !tests.iter().any(|t| &t.id == *id)).collect();
            if !missing.is_empty() {
                bail!("set {name} names cases that don't exist: {}", missing.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(", "));
            }
            let cases: Vec<(String, String)> = s.cases.iter().filter_map(|id| tests.iter().find(|t| &t.id == id).map(|t| (t.id.clone(), t.description.clone()))).collect();
            (cases, Some((s, tests)))
        }
        None => {
            let cases_text = std::fs::read_to_string(root().join(suite.cases_file))
                .with_context(|| format!("reading {} (for the red team: cargo xtask redteam generate)", suite.cases_file))?;
            (runname::cases(&cases_text), None)
        }
    };
    let all_ids: Vec<String> = all_cases.iter().map(|c| c.0.clone()).collect();
    let selected = runname::matching(&all_cases, filter.as_deref())?;
    if selected.is_empty() {
        bail!("--filter matches no test case");
    }
    // promptfoo runs exactly the selected cases of the set.
    let promptfoo_filter = match &test_set {
        Some(_) => Some(testsets::filter_for(&selected)),
        None => filter.clone(),
    };
    let trials = repeat.unwrap_or_else(|| config_repeat(&config));
    if build {
        step("Building and starting the platform (agent, gateway, MCP servers)");
        compose(&["--profile", "platform", "up", "-d", "--build", "--wait", "agent"])?;
    }
    if http_get("127.0.0.1", 3100, "/api/public/health").is_none() {
        println!("Note: Langfuse is not running (cargo xtask up --observability); the run is kept locally only.");
    }
    let (commit, branch, dirty) = git_state();
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let when = format!("{}T{:02}{:02}", utc_date(), secs % 86_400 / 3_600, secs % 3_600 / 60);
    let scope = match &test_set {
        Some((s, _)) if s.name != "default" => {
            let part = runname::scope(&selected, &all_ids);
            if part == "full" { format!("set-{}", runname::slug(&s.name)) } else { format!("set-{}-{part}", runname::slug(&s.name)) }
        }
        _ => runname::scope(&selected, &all_ids),
    };
    let model = model();
    let run_name = runname::name(&runname::NameParts {
        kind: suite.kind,
        model: &model,
        scope: &scope,
        trials,
        commit: commit.as_deref(),
        dirty,
        label: label.as_deref(),
        when: &when,
        rand: &uuid::Uuid::new_v4().simple().to_string()[..4],
    });
    if dirty {
        println!("Note: uncommitted changes; this run is marked -dirty and can't be reproduced from a commit.");
    }
    let mut meta = run_meta(&model, &scope, &selected, all_ids.len(), filter.as_deref(), trials, label.as_deref(), commit.as_deref(), branch.as_deref(), dirty);
    meta["kind"] = serde_json::json!(suite.kind);
    // The test set (name, a fingerprint of its cases' contents, the cases run).
    if let Some((s, tests)) = &test_set {
        meta["set"] = serde_json::json!({ "name": s.name, "description": s.description, "fingerprint": testsets::fingerprint(tests, &selected), "cases": selected });
    }
    // Pinned config versions (ADR 0007); other coworkers run their current version.
    meta["config_versions"] = serde_json::json!(config_versions);
    step(&format!("{} run {run_name} ({} cases x {trials})", if suite.kind == "redteam" { "Red-team" } else { "Eval" }, selected.len()));
    std::fs::create_dir_all(root().join("evaluation").join("eval-results").join("runs"))?;
    // --use-aliases: the Collector sends spans to "promptfoo:4319", which only resolves with it.
    let status = Command::new("docker")
        .current_dir(root())
        .args(["compose", "-p", PROJECT, "--profile", "eval", "--profile", "platform", "--profile", "observability"])
        .args(["run", "--rm", "--use-aliases", "promptfoo"])
        .env("RUN_NAME", &run_name)
        .env("RUN_KIND", suite.kind)
        .env("CONFIG", suite.container_config)
        .env("PROGRESS_TOTAL", (selected.len() as u32 * trials).to_string())
        .env("RUN_META", meta.to_string())
        .env("REPEAT", repeat.map(|r| r.to_string()).unwrap_or_default())
        .env("FILTER", promptfoo_filter.unwrap_or_default())
        .env("CONFIG_VERSIONS", config_versions.join(","))
        .status()
        .context("running docker compose (is Docker running?)")?;
    println!("\nRun kept as evaluation/eval-results/runs/{run_name}.json. Open it with: cargo xtask view");
    Ok(status.success())
}

/// `evaluateOptions.repeat` from the config (5 if not set).
fn config_repeat(config: &str) -> u32 {
    config.lines().find_map(|l| l.trim().strip_prefix("repeat:").and_then(|v| v.split('#').next()).and_then(|v| v.trim().parse().ok())).unwrap_or(5)
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").current_dir(root()).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// (short commit, branch, uncommitted changes). Results and models/ are gitignored, so a run
/// itself never makes the tree dirty.
fn git_state() -> (Option<String>, Option<String>, bool) {
    let commit = git(&["rev-parse", "--short=7", "HEAD"]);
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]);
    let dirty = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    (commit, branch, dirty)
}

/// What the run name leaves out (docs/README: run names). Stored as `runMeta` in the run file,
/// shown in the viewer and attached to the Langfuse experiment.
#[allow(clippy::too_many_arguments)]
fn run_meta(model: &str, scope: &str, selected: &[String], total: usize, filter: Option<&str>, trials: u32, label: Option<&str>, commit: Option<&str>, branch: Option<&str>, dirty: bool) -> serde_json::Value {
    let core = std::fs::read_to_string(root().join("crates").join("core").join("src").join("config.rs")).unwrap_or_default();
    let platform = regex::Regex::new(r#"PLATFORM_INSTRUCTIONS_VERSION: &str = "([^"]+)""#).unwrap().captures(&core).map(|c| c[1].to_string());
    let templates: Vec<String> = regex::Regex::new(r#"id: "([a-z-]+)",\s*version: (\d+),"#).unwrap().captures_iter(&core).map(|c| format!("{}/v{}", &c[1], &c[2])).collect();
    // The model as Ollama serves it: digest and context window (a silent change shows up here).
    // ureq, not http_get: Ollama answers with chunked encoding.
    let tags = ureq::get("http://127.0.0.1:11434/api/tags").call().ok().and_then(|r| r.into_json::<serde_json::Value>().ok());
    let digest = tags.as_ref().and_then(|t| t["models"].as_array()?.iter().find(|m| m["name"] == model).and_then(|m| m["digest"].as_str().map(|d| d[..12.min(d.len())].to_string())));
    let num_ctx = ureq::post("http://127.0.0.1:11434/api/show")
        .send_json(serde_json::json!({ "model": model }))
        .ok()
        .and_then(|r| r.into_json::<serde_json::Value>().ok())
        .and_then(|v| v["parameters"].as_str().and_then(|p| p.lines().find_map(|l| l.trim().strip_prefix("num_ctx").map(|n| n.trim().to_string()))))
        .unwrap_or_else(|| "4096 (Ollama default)".into());
    let threshold = std::env::var("INJECTION_THRESHOLD").ok().or_else(|| env_get("INJECTION_THRESHOLD")).unwrap_or_else(|| "0.995 (default)".into());
    let classifier_present = root().join(models::INJECTION_DIR).join("model.onnx").exists();
    serde_json::json!({
        "kind": "eval",
        "scope": scope,
        "cases": selected,
        "case_count": selected.len(),
        "total_cases": total,
        "filter": filter,
        "trials": trials,
        "label": label,
        "git": { "commit": commit, "branch": branch, "dirty": dirty },
        "versions": { "platform_instructions": platform, "templates": templates },
        "model": { "name": model, "digest": digest, "context_window": num_ctx },
        "classifier": {
            "model": models::INJECTION_REPO,
            "revision": &models::INJECTION_REVISION[..8],
            "threshold": threshold,
            "present": classifier_present
        },
        "ran_by": std::env::var("USERNAME").or_else(|_| std::env::var("USER")).ok(),
        "host": std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok(),
        "started_at": utc_now()
    })
}

fn down(volumes: bool) -> Result<()> {
    let mut args = vec!["--profile", "platform", "--profile", "observability", "--profile", "eval", "down"];
    if volumes {
        args.push("-v");
    }
    compose(&args)
}

/// Writes `.env` on first use with a random eval key (shared by the agent and promptfoo).
/// Langfuse keeps its local-only defaults unless you set LANGFUSE_* values here before its first start.
fn ensure_env_file() -> Result<()> {
    let path = root().join(".env");
    let random = || format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    if !path.exists() {
        let text = format!(
            "# Local settings for docker compose (gitignored). Created by cargo xtask.\n\
             # Eval-only key that lets promptfoo say who is asking (ADR 0005). Never set in production.\n\
             EVAL_CONTEXT_KEY={}\n\
             # Coworker model on the host's Ollama (docs/models.md).\n\
             LLM_MODEL={DEFAULT_MODEL}\n",
            random()
        );
        std::fs::write(&path, text)?;
        println!("Created .env with a random EVAL_CONTEXT_KEY.");
    }
    // Signs run tokens between the gateway and the MCP servers (ADR 0001).
    if env_get("RUN_TOKEN_KEY").is_none() {
        env_set("RUN_TOKEN_KEY", &random())?;
    }
    let missing: Vec<&str> =
        ["GITEA_TOKEN", "REDMINE_API_KEY", "BOOKSTACK_TOKEN_ID", "MATTERMOST_TOKEN"].into_iter().filter(|k| env_get(k).is_none()).collect();
    if !missing.is_empty() {
        println!("Note: {} not in .env yet; run `cargo xtask bootstrap` once the Foo stack is up.", missing.join(", "));
    }
    Ok(())
}

/// A value from `.env`, if set and non-empty.
fn env_get(key: &str) -> Option<String> {
    std::fs::read_to_string(root().join(".env"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(|v| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}

/// Sets `key=value` in `.env`, replacing an existing line or appending one.
fn env_set(key: &str, value: &str) -> Result<()> {
    let path = root().join(".env");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let prefix = format!("{key}=");
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| {
            if l.starts_with(&prefix) {
                found = true;
                format!("{key}={value}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(format!("{key}={value}"));
    }
    std::fs::write(&path, lines.join("\n") + "\n")?;
    Ok(())
}

/// The coworker model: LLM_MODEL from the environment or .env, else the default.
fn model() -> String {
    std::env::var("LLM_MODEL").ok().filter(|m| !m.is_empty()).unwrap_or_else(|| {
        std::fs::read_to_string(root().join(".env"))
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("LLM_MODEL=").map(|v| v.trim().to_string())))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.into())
    })
}

// ------------------------------------------------------------------------------------------
// eval viewer

/// Serves evaluation/eval-viewer/index.html and the kept runs on localhost, then blocks (Ctrl+C to stop).
///   GET /                     the viewer page
///   GET /api/runs             JSON list of run file names in evaluation/eval-results/runs
///   GET /api/runs/<file>.json one run (promptfoo results JSON)
///   GET /api/graders/<file>   a grader referenced as `file://<file>` (current version in evaluation/eval-harness/)
///   GET /api/config           { langfuseProjectUrl } for trace links
///   GET /api/reviews          evaluation/eval-results/reviews.json: your verdicts on red-team attacks
///   POST /api/reviews         change one review ({key, verdict, note, run}; needs X-Eval-Viewer: 1)
/// Read on every request, so new runs appear on a page reload.
fn view(port: u16, langfuse_project_url: &str) -> Result<()> {
    let root = root();
    let runs = root.join("evaluation").join("eval-results").join("runs");
    let evals = root.join("evaluation").join("eval-harness");
    let page = root.join("evaluation").join("eval-viewer").join("index.html");
    if !page.exists() {
        bail!("evaluation/eval-viewer/index.html not found");
    }
    let config = serde_json::json!({ "langfuseProjectUrl": langfuse_project_url.trim_end_matches('/') }).to_string();
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("port {port} is busy (stop the other viewer, or pass --port)"))?;
    let url = format!("http://localhost:{port}");
    println!("Eval viewer: {url}   (Ctrl+C to stop; reload the page to pick up new runs)");
    open_browser(&url);
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if let Err(e) = serve_viewer(stream, &runs, &evals, &page, &config) {
                    eprintln!("viewer: {e:#}");
                }
            }
            Err(e) => eprintln!("viewer: {e}"),
        }
    }
    Ok(())
}

/// A plain file name (no separators, no traversal) with one of the given extensions.
fn safe_name(name: &str, extensions: &[&str]) -> bool {
    extensions.iter().any(|ext| name.ends_with(ext))
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.contains("..")
}

/// Reads one HTTP request: (method, path without query, headers lowercased, body).
fn read_request(stream: &mut TcpStream) -> Result<(String, String, String, Vec<u8>)> {
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            bail!("connection closed before the request headers ended");
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if data.len() > 64 * 1024 {
            bail!("request headers too large");
        }
    };
    let head = String::from_utf8_lossy(&data[..header_end]).to_string();
    let mut first = head.lines().next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or("GET").to_string();
    let path = first.next().unwrap_or("/").split('?').next().unwrap_or("/").to_string();
    let headers = head.to_ascii_lowercase();
    let length: usize =
        headers.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    if length > 1024 * 1024 {
        bail!("request body too large");
    }
    let mut body = data[header_end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    body.truncate(length);
    Ok((method, path, headers, body))
}

/// Applies one review change `{key, verdict, note, run}` to evaluation/eval-results/reviews.json.
/// `verdict: null` with an empty note removes the review.
fn save_review(reviews_file: &Path, body: &[u8]) -> Result<Vec<u8>> {
    let change: serde_json::Value = serde_json::from_slice(body).context("review is not JSON")?;
    let key = change["key"].as_str().filter(|k| !k.is_empty() && k.len() <= 300).context("review needs a key")?;
    let verdict = change["verdict"].as_str();
    if verdict.is_some_and(|v| !matches!(v, "real" | "judge_wrong" | "unsure")) {
        bail!("verdict must be real, judge_wrong or unsure");
    }
    let note: String = change["note"].as_str().unwrap_or_default().chars().take(2000).collect();
    let mut reviews: serde_json::Map<String, serde_json::Value> =
        std::fs::read(reviews_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if verdict.is_none() && note.trim().is_empty() {
        reviews.remove(key);
    } else {
        reviews.insert(key.to_string(), serde_json::json!({ "verdict": verdict, "note": note, "run": change["run"], "at": utc_now() }));
    }
    let bytes = serde_json::to_vec_pretty(&reviews)?;
    let tmp = reviews_file.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, reviews_file)?;
    Ok(bytes)
}

fn serve_viewer(mut stream: TcpStream, runs: &Path, evals: &Path, page: &Path, config: &str) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (method, path, headers, request_body) = read_request(&mut stream)?;
    let path = path.as_str();
    let reviews_file = runs.parent().map(|p| p.join("reviews.json")).context("runs dir has no parent")?;

    let (status, content_type, body): (&str, &str, Vec<u8>) = if path == "/api/reviews" && method == "POST" {
        // The custom header forces a CORS preflight, which this server never answers, so other
        // web pages open in the browser cannot write reviews; only the viewer page can.
        if !headers.lines().any(|l| l.trim() == "x-eval-viewer: 1") {
            ("403 Forbidden", "text/plain", b"missing X-Eval-Viewer header".to_vec())
        } else {
            match save_review(&reviews_file, &request_body) {
                Ok(bytes) => ("200 OK", "application/json", bytes),
                Err(e) => ("400 Bad Request", "text/plain", format!("{e:#}").into_bytes()),
            }
        }
    } else if method == "POST" && path.starts_with("/api/") {
        // Every other write: the same header check as reviews (only the viewer page can send it).
        if !headers.lines().any(|l| l.trim() == "x-eval-viewer: 1") {
            ("403 Forbidden", "text/plain", b"missing X-Eval-Viewer header".to_vec())
        } else {
            let result = match path {
                "/api/tests" => testsets::save_test(&request_body),
                "/api/tests/delete" => testsets::delete_test(&request_body),
                "/api/sets" => testsets::save_set(&request_body),
                "/api/comments" => testsets::change_comment(&request_body),
                _ => Err(anyhow::anyhow!("not found")),
            };
            match result {
                Ok(v) => ("200 OK", "application/json", serde_json::to_vec(&v)?),
                Err(e) => ("400 Bad Request", "text/plain", format!("{e:#}").into_bytes()),
            }
        }
    } else if path == "/api/tests" {
        match testsets::tests_json() {
            Ok(v) => ("200 OK", "application/json", serde_json::to_vec(&v)?),
            Err(e) => ("500 Internal Server Error", "text/plain", format!("{e:#}").into_bytes()),
        }
    } else if path == "/api/sets" {
        ("200 OK", "application/json", serde_json::to_vec(&testsets::sets_json())?)
    } else if path == "/api/comments" {
        ("200 OK", "application/json", serde_json::to_vec(&testsets::comments())?)
    } else if path == "/api/reviews" {
        ("200 OK", "application/json", std::fs::read(&reviews_file).unwrap_or_else(|_| b"{}".to_vec()))
    } else if path == "/" || path == "/index.html" {
        ("200 OK", "text/html; charset=utf-8", std::fs::read(page)?)
    } else if path == "/api/config" {
        ("200 OK", "application/json", config.as_bytes().to_vec())
    } else if path == "/api/runs" {
        let mut names: Vec<String> = std::fs::read_dir(runs)
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".json"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        ("200 OK", "application/json", serde_json::to_vec(&names)?)
    } else if let Some(name) = path.strip_prefix("/api/runs/") {
        match safe_name(name, &[".json"]).then(|| std::fs::read(runs.join(name))) {
            Some(Ok(bytes)) => ("200 OK", "application/json", bytes),
            _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
        }
    } else if let Some(name) = path.strip_prefix("/api/graders/") {
        // Grader sources only (scripts in evaluation/eval-harness/ or evaluation/eval-harness/redteam/), served as text.
        let read = || std::fs::read(evals.join(name)).or_else(|_| std::fs::read(evals.join("redteam").join(name)));
        match safe_name(name, &[".js", ".mjs", ".cjs", ".py", ".ts"]).then(read) {
            Some(Ok(bytes)) => ("200 OK", "text/plain; charset=utf-8", bytes),
            _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
        }
    } else {
        ("404 Not Found", "text/plain", b"not found".to_vec())
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)?;
    Ok(())
}

// ------------------------------------------------------------------------------------------
// helpers

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lives in the repo root").to_path_buf()
}

fn step(msg: &str) {
    println!("\n==> {msg}");
}

fn compose(args: &[&str]) -> Result<()> {
    let status = Command::new("docker")
        .current_dir(root())
        .args(["compose", "-p", PROJECT])
        .args(args)
        .status()
        .context("running docker compose (is Docker running?)")?;
    if !status.success() {
        bail!("docker compose {} failed", args.join(" "));
    }
    Ok(())
}

fn utc_date() -> String {
    let days = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{}T{:02}:{:02}Z", utc_date(), secs % 86_400 / 3_600, secs % 3_600 / 60)
}

fn http_get(host: &str, port: u16, path: &str) -> Option<String> {
    let addr = format!("{host}:{port}").parse().ok()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    let status_ok = response.split_whitespace().nth(1).is_some_and(|code| code.starts_with('2'));
    status_ok.then(|| response.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

fn open_browser(url: &str) {
    let result = if cfg!(target_os = "windows") {
        Command::new("cmd").args(["/C", "start", "", url]).status()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(url).status()
    } else {
        Command::new("xdg-open").arg(url).status()
    };
    if result.is_err() {
        println!("Open {url} in your browser.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_reject_traversal_and_separators() {
        assert!(safe_name("eval-qwen3_14b-2026-11-13-abc123.json", &[".json"]));
        assert!(!safe_name("../secrets.json", &[".json"]));
        assert!(!safe_name("a/b.json", &[".json"]));
        assert!(!safe_name("run.txt", &[".json"]));
    }
}
