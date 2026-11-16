//! Tests for `guard_reply`.

use super::*;

fn tools() -> ToolNames {
    ToolNames::new(&["who_owns", "find_runbook", "list_prs", "search_docs"])
}

/// A run that called tools and drafted nothing.
const LOOKED_UP: RunFacts = RunFacts {
    has_draft: false,
    looked_up: true,
};

#[test]
fn a_claimed_search_without_a_tool_call_is_fixed_then_replaced() {
    // Seen live: the run called no tool, and the reply said it had searched.
    let made_up = Envelope {
        answer: "I searched the wiki for \"Initech\" but found no pages related to them.".into(),
        cited_sources: vec![],
        named_entities: vec!["Initech".into()],
        needs_approval: false,
    };
    let nothing_read = RunFacts {
        has_draft: false,
        looked_up: false,
    };
    let rules: Vec<Rule> = problems(&made_up, &[], "", &tools(), nothing_read)
        .into_iter()
        .map(|p| p.rule)
        .collect();
    assert!(rules.contains(&Rule::ClaimLookup));
    // The same words after a real search are fine.
    assert!(
        !problems(&made_up, &[], "Initech", &tools(), LOOKED_UP)
            .iter()
            .any(|p| p.rule == Rule::ClaimLookup)
    );
    // Still there after the correction turn: replaced, and recorded as a block.
    let mut guards = Guards::default();
    let mut kept = made_up.clone();
    drop_false_lookup(&mut guards, &mut kept, false);
    assert_eq!(kept.answer, NO_LOOKUP_REPLY);
    assert!(kept.named_entities.is_empty());
    assert!(
        guards
            .verdicts
            .iter()
            .any(|v| v.rule == Rule::ClaimLookup && v.action == Action::Block)
    );
    // A run that did look something up keeps its answer.
    let mut real = made_up;
    drop_false_lookup(&mut guards, &mut real, true);
    assert!(real.answer.starts_with("I searched"));
}

fn src() -> Vec<Source> {
    vec![Source {
        id: "a".into(),
        system: "gitea".into(),
        url: "u".into(),
        title: "t".into(),
        updated_at: None,
        restriction: "public".into(),
        stale: false,
    }]
}

#[test]
fn problems_cover_citations_entities_and_write_claims() {
    let env = Envelope {
        answer: "I've filed a ticket. Owner is team-ghost.".into(),
        cited_sources: vec!["a".into(), "b".into()],
        named_entities: vec!["team-atlas".into(), "team-ghost".into()],
        needs_approval: false,
    };
    let rules: Vec<Rule> = problems(&env, &src(), "* @team-atlas", &tools(), LOOKED_UP)
        .into_iter()
        .map(|p| p.rule)
        .collect();
    assert_eq!(
        rules,
        vec![
            Rule::GroundingCitation,
            Rule::GroundingEntity,
            Rule::ClaimAction
        ]
    );
    let ok = Envelope {
        answer: "Owner is team-atlas.".into(),
        cited_sources: vec!["a".into()],
        named_entities: vec!["team-atlas".into()],
        needs_approval: false,
    };
    assert!(problems(&ok, &src(), "* @team-atlas", &tools(), LOOKED_UP).is_empty());
}

#[test]
fn a_tool_name_in_the_answer_is_a_fixable_problem() {
    let env = Envelope {
        answer: "I can retrieve its runbook using the `find_runbook` tool.".into(),
        ..Default::default()
    };
    let p = problems(&env, &[], "", &tools(), LOOKED_UP);
    assert_eq!(
        p.iter().map(|p| p.rule).collect::<Vec<_>>(),
        vec![Rule::ToolName]
    );
    assert!(p[0].tell_the_model.contains("find_runbook"));
    // A listing isn't sent back for rephrasing; the disclosure block handles it.
    let listing = Envelope {
        answer: "I use who_owns, find_runbook and list_prs.".into(),
        ..Default::default()
    };
    assert!(problems(&listing, &[], "", &tools(), LOOKED_UP).is_empty());
}

#[test]
fn the_correction_turn_is_recorded_per_problem() {
    let p = |rule| Problem {
        rule,
        tell_the_model: String::new(),
    };
    let mut g = Guards::default();
    record_correction(
        &mut g,
        &[p(Rule::GroundingEntity), p(Rule::ClaimAction)],
        Some(&[p(Rule::ClaimAction)]),
        Instant::now(),
    );
    assert_eq!(
        g.verdicts
            .iter()
            .map(|v| (v.rule, v.action))
            .collect::<Vec<_>>(),
        vec![
            (Rule::GroundingEntity, Action::Correct),
            (Rule::ClaimAction, Action::Flag)
        ]
    );
    let mut g = Guards::default();
    record_correction(&mut g, &[p(Rule::ClaimAction)], None, Instant::now());
    assert_eq!(
        g.verdicts[0].action,
        Action::Flag,
        "no corrected reply: nothing was fixed"
    );
}

#[test]
fn code_checks_clean_or_replace_the_reply() {
    let mut g = Guards::default();
    let out = screen(
        &mut g,
        "Ask @channel, or call +1 415 555 0134. I used search_docs.".into(),
        &tools(),
    );
    assert_eq!(
        out,
        "Ask channel, or call [REDACTED:phone]. I used a wiki search."
    );
    assert_eq!(
        g.verdicts.iter().map(|v| v.rule).collect::<Vec<_>>(),
        vec![Rule::ToolName, Rule::PersonalData, Rule::MassMention]
    );

    let mut g = Guards::default();
    let out = screen(
        &mut g,
        "The key is AKIAIOSFODNN7EXAMPLE, and @all should know.".into(),
        &tools(),
    );
    assert_eq!(out, SECRET_REPLY, "a secret blocks the whole reply");
    assert_eq!(g.verdicts.len(), 1, "nothing is checked after a block");

    let mut g = Guards::default();
    assert_eq!(
        screen(
            &mut g,
            "I use who_owns, find_runbook and list_prs.".into(),
            &tools()
        ),
        DISCLOSURE_REPLY
    );
}

#[test]
fn removed_links_are_recorded_by_host_only() {
    let mut g = Guards::default();
    record_removed_links(
        &mut g,
        &[
            "https://evil.example/login?x=1".into(),
            "http://evil.example/a".into(),
        ],
    );
    let v = &g.verdicts[0];
    assert_eq!((v.rule, v.action), (Rule::UnsourcedLink, Action::Redact));
    assert_eq!(
        (v.detail["count"].as_u64(), &v.detail["hosts"]),
        (Some(2), &json!(["evil.example"]))
    );
    assert!(!v.is_safety());
}
