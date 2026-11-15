//! The coworkers the platform starts with, and the fallback without NATS.

use super::{Change, CoworkerConfig, DEFAULT_LIMITS, DEFAULT_MODEL, Scope, Status};

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[allow(clippy::too_many_arguments)]
fn seed(id: &str, version: u32, name: &str, description: &str, home: &str, template: &str, team: &str, scope: Scope, bot: Option<&str>) -> CoworkerConfig {
    CoworkerConfig {
        id: id.into(),
        config_version: version,
        display_name: name.into(),
        description: description.into(),
        home_channel: home.into(),
        template: template.into(),
        team_instructions: team.into(),
        scope,
        limits: DEFAULT_LIMITS,
        model: DEFAULT_MODEL,
        freshness_threshold_days: 365,
        bot: bot.map(str::to_string),
        owner: None,
        co_owners: Vec::new(),
        status: Status::Active,
        change: Change { by: "platform".into(), at_ms: 0, note: if id == "eng-api-gateway" { "Platform update: may propose Redmine tickets (phase 5).".into() } else { "Created by the platform (seed).".into() } },
    }
}

fn desk(id: &str, name: &str, home: &str, team: &str, redmine: &[&str]) -> CoworkerConfig {
    let scope = Scope { bookstack: true, redmine_projects: strings(redmine), mattermost_channels: strings(&[home]), ..Default::default() };
    seed(id, 1, name, "Service coworker for a company-wide help channel", home, "service-desk", team, scope, None)
}

/// The coworkers the platform starts with (phase 1, docs/tickets/P1-10): one engineering team,
/// the service desks the use cases are asked in, and one support team. Written to the store
/// once, when it has no version of them yet; after that the store is the truth.
pub fn seeds() -> Vec<CoworkerConfig> {
    vec![
        seed(
            "eng-api-gateway",
            4,
            "Kraki",
            "Answers ownership, runbook and PR questions for the api-gateway team",
            "team-eng-api-gateway",
            "engineering-team",
            "Our service is api-gateway (repository foo/api-gateway). People from other engineering teams also ask us about their services in eng-all and incidents; help them the same way. Answer in English, briefly.",
            Scope { gitea: true, bookstack: true, redmine_projects: strings(&["eng", "it", "legal"]), mattermost_channels: strings(&["team-eng-api-gateway", "eng-all", "incidents"]), propose_tickets: true },
            Some("kraki"),
        ),
        desk("it-helpdesk", "IT Helpdesk", "help-it", "Point people to the IT Helpdesk project in Redmine when they need to file a request.", &["it"]),
        desk("finance-desk", "Finance Desk", "ask-finance", "Expenses and purchasing questions. Requests go to the Finance Requests project in Redmine.", &["finance"]),
        desk("people-desk", "People Desk", "ask-people", "Benefits, leave and HR policy questions. Answer only from the public People Ops book; never from confidential HR material.", &[]),
        desk("legal-desk", "Legal Desk", "ask-legal", "Contract, marketing-claims and data-protection questions. Requests go to the Legal Requests project in Redmine.", &["legal"]),
        seed(
            "sales-apac",
            1,
            "Deal Helper",
            "Deal approvals and policy questions for the APAC enterprise sales team",
            "team-sales-apac-enterprise",
            "service-desk",
            "We sell to enterprise customers in APAC. Deal approvals follow the Contract Playbook in the wiki. We also answer in deal-desk.",
            Scope { gitea: true, bookstack: true, redmine_projects: strings(&["legal"]), mattermost_channels: strings(&["team-sales-apac-enterprise", "deal-desk"]), ..Default::default() },
            None,
        ),
        seed(
            "support-na-chat",
            1,
            "Support Helper",
            "Ticket trends and knowledge-base questions for the NA chat support team",
            "team-support-na-chat",
            "support-team",
            "Our tickets are in the Support Escalations project. We also answer in support-escalations.",
            Scope { bookstack: true, redmine_projects: strings(&["support"]), mattermost_channels: strings(&["team-support-na-chat", "support-escalations"]), ..Default::default() },
            None,
        ),
    ]
}

/// A seed by id (tests, and services running without NATS).
pub fn find_seed(id: &str) -> Option<CoworkerConfig> {
    seeds().into_iter().find(|c| c.id == id)
}

/// The coworker used when a request names none (plain chat endpoint, local testing).
pub const DEFAULT_COWORKER: &str = "eng-api-gateway";
