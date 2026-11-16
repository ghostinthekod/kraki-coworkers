//! The local stack: up, down, and the .env file they share with the other tasks.

use crate::bootstrap::ADMIN_PASSWORD;
use crate::settings::{env_get, env_set, model};
use crate::{DEFAULT_MODEL, LANGFUSE_URL, compose, root, step};
use anyhow::Result;

pub(crate) fn up(observability: bool) -> Result<()> {
    ensure_env_file()?;
    crate::ollama::ensure_model(&model())?;
    let missing = crate::bootstrap::missing_credentials();
    if !missing.is_empty() {
        first_start(&missing)?;
    }
    start_platform(observability)?;
    print_ready(observability);
    Ok(())
}

/// The platform needs credentials that only exist once the Foo stack runs: start the Foo stack
/// alone, make them (what `cargo xtask bootstrap` does), so the platform starts with them.
fn first_start(missing: &[String]) -> Result<()> {
    step(&format!("First start: {} not in .env yet. Starting the Foo stack alone (restores the seed, ~1 min)", missing.join(", ")));
    compose(&["up", "-d", "--wait"])?;
    crate::bootstrap::create_credentials(false)
}

fn start_platform(observability: bool) -> Result<()> {
    let mut args = vec!["--profile", "platform"];
    if observability {
        args.extend(["--profile", "observability"]);
    }
    args.extend(["up", "-d", "--build", "--wait"]);
    step("Starting the Foo stack and the coworker platform");
    compose(&args)
}

fn print_ready(observability: bool) {
    println!("\nReady:");
    println!("  Mattermost  http://localhost:8065   admin / {ADMIN_PASSWORD}");
    println!("  Gitea       http://localhost:3000   foo-admin / {ADMIN_PASSWORD}");
    println!("  BookStack   http://localhost:6875   admin@foo.example / {ADMIN_PASSWORD}");
    println!("  Redmine     http://localhost:3080   admin / {ADMIN_PASSWORD}");
    println!("  Agent API   http://localhost:8090/v1/chat/completions  (model {})", model());
    if observability {
        println!("  Langfuse    {LANGFUSE_URL}   admin@foo.example / {ADMIN_PASSWORD} (or LANGFUSE_ADMIN_PASSWORD in .env)");
    }
    println!("\nNext: cargo xtask smoke, cargo xtask eval, then cargo xtask view");
}

pub(crate) fn down(volumes: bool) -> Result<()> {
    let mut args = vec!["--profile", "platform", "--profile", "observability", "--profile", "eval", "down"];
    if volumes {
        args.push("-v");
    }
    compose(&args)?;
    if volumes {
        crate::bootstrap::forget_credentials()?;
        println!("The volumes are gone, and with them the accounts the credentials in .env belonged to: removed them. The next `cargo xtask up` makes new ones.");
    }
    Ok(())
}

/// Writes `.env` on first use with a random eval key (shared by the agent and promptfoo).
/// Langfuse keeps its local-only defaults unless you set LANGFUSE_* values here before its first start.
pub(crate) fn ensure_env_file() -> Result<()> {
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
    Ok(())
}
