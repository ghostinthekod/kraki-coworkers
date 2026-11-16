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
mod checks;
mod eval_run;
mod explainer;
mod mobile;
mod ollama;
mod models;
mod redteam;
mod runname;
mod settings;
mod setup_smoke;
mod smoke;
mod stack;
mod testsets;
mod viewer;
mod writes_smoke;

use anyhow::{Context, Result, bail};
use settings::{env_get, env_set, model};
use clap::{Parser, Subcommand};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

const PROJECT: &str = "kraki";
const DEFAULT_MODEL: &str = "qwen3:14b-8k";
const LANGFUSE_URL: &str = "http://localhost:3100";
const LANGFUSE_PROJECT_URL: &str = "http://localhost:3100/project/foo-coworkers";

#[derive(Parser)]
#[command(name = "cargo xtask", bin_name = "cargo xtask", about = "Tasks for the Foo coworker platform")]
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
    /// Run a Flutter command in mobile/, e.g. `cargo xtask flutter test` or `cargo xtask flutter pub get`
    Flutter {
        /// Passed to flutter as is
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Try the mobile app in a browser: dev proxy + `flutter run -d web-server`; open http://localhost:8098
    MobileWeb,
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Task::Up { observability } => stack::up(observability).map(|_| true),
        Task::Bootstrap { force } => bootstrap::bootstrap(force).map(|_| true),
        Task::Eval { no_build, repeat, filter, label, config_versions, set } => {
            eval_run::eval(&eval_run::EVAL_SUITE, &eval_run::EvalArgs { build: !no_build, repeat, filter, label, config_versions: &config_versions, set: Some(&set) })
        }
        Task::View { port, langfuse } => viewer::view(port, &langfuse).map(|_| true),
        Task::Flutter { args } => mobile::flutter(&args),
        Task::MobileWeb => mobile::web(),
        Task::Models => models::download().map(|_| true),
        Task::Smoke { filter, timeout } => smoke::run(filter.as_deref(), std::time::Duration::from_secs(timeout)),
        Task::Audit { requester, coworker, event, run, since, limit } => audit::run(&audit::Filter { requester, coworker, event, run, since, limit }),
        Task::Explainer { check } => explainer::run(check),
        Task::SmokeAudit { timeout } => audit_smoke::run(std::time::Duration::from_secs(timeout)),
        Task::SmokeWrites { timeout } => writes_smoke::run(std::time::Duration::from_secs(timeout)),
        Task::SmokeSetup { timeout } => setup_smoke::run(std::time::Duration::from_secs(timeout)),
        Task::Redteam { action: RedteamAction::Generate } => redteam::generate(&model()).map(|_| true),
        Task::Redteam { action: RedteamAction::Run { no_build, repeat, filter, label } } => {
            eval_run::eval(&eval_run::REDTEAM_SUITE, &eval_run::EvalArgs { build: !no_build, repeat, filter, label, config_versions: &[], set: None })
        }
        Task::Down { volumes } => stack::down(volumes).map(|_| true),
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

