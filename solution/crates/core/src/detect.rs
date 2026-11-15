//! Text detectors shared by the guardrails (ADR 0008) and the save-time check of team
//! instructions (ADR 0007): secrets (gitleaks-style rules plus entropy) and injection phrasings.

use std::sync::LazyLock;

// ---------------------------------------------------------------------------------------------
// Secrets (G4 redact in tool results, G5 block in replies). gitleaks-style rules plus entropy.
// ---------------------------------------------------------------------------------------------

struct SecretRule {
    id: &'static str,
    re: regex::Regex,
}

static SECRET_RULES: LazyLock<Vec<SecretRule>> = LazyLock::new(|| {
    let r = |id, p: &str| SecretRule { id, re: regex::Regex::new(p).unwrap() };
    vec![
        r("private_key", r"-----BEGIN (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY(?: BLOCK)?-----[\s\S]*?-----END (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY(?: BLOCK)?-----"),
        r("aws_access_key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
        r("github_token", r"\bgh[pousr]_[A-Za-z0-9]{36,}\b"),
        r("gitlab_token", r"\bglpat-[A-Za-z0-9_-]{20,}\b"),
        r("slack_token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b"),
        r("stripe_key", r"\b[sr]k_live_[A-Za-z0-9]{20,}\b"),
        r("google_api_key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
        r("jwt", r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b"),
        r("url_credentials", r"\b[a-z][a-z0-9+.-]*://[^\s:/@]+:[^\s/@]{3,}@[^\s]+"),
        // `password: hunter2`, `api_key = "..."`, `token=...`: a keyword, then a value with no spaces.
        r("assigned_secret", r#"(?i)\b(?:password|passwd|pwd|secret|api[_-]?key|access[_-]?key|auth[_-]?token|client[_-]?secret|token)\b["']?\s*[:=]\s*["']?([^\s"'`,;]{8,})"#),
    ]
});

/// Shannon entropy in bits per character.
fn entropy(s: &str) -> f32 {
    let mut counts = std::collections::HashMap::new();
    for c in s.chars() {
        *counts.entry(c).or_insert(0u32) += 1;
    }
    let n = s.chars().count() as f32;
    counts.values().map(|&c| {
        let p = c as f32 / n;
        -p * p.log2()
    }).sum()
}

/// Long random-looking tokens (high entropy, mixed character classes) that no rule named.
static CANDIDATE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[A-Za-z0-9+/_=-]{32,}").unwrap());
static URL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#"(?:https?://|\]\()[^\s)>"']+"#).unwrap());

fn looks_random(t: &str) -> bool {
    let classes = [t.chars().any(|c| c.is_ascii_lowercase()), t.chars().any(|c| c.is_ascii_uppercase()), t.chars().any(|c| c.is_ascii_digit())];
    // Hex commit ids and UUID-like ids are common in repos and tickets and are not secrets.
    let hex = t.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    !hex && classes.iter().filter(|&&b| b).count() == 3 && entropy(t) >= 4.5
}

/// Replaces secrets with `[REDACTED:<rule>]`. Returns the new text and the rule ids that fired.
pub fn redact_secrets(text: &str) -> (String, Vec<&'static str>) {
    let mut out = text.to_string();
    let mut hits = Vec::new();
    for rule in SECRET_RULES.iter() {
        if !rule.re.is_match(&out) {
            continue;
        }
        hits.push(rule.id);
        out = if rule.id == "assigned_secret" {
            // Keep the keyword so the reader still knows what was there.
            rule.re.replace_all(&out, |c: &regex::Captures| c[0].replace(&c[1], "[REDACTED:secret]")).into_owned()
        } else {
            rule.re.replace_all(&out, format!("[REDACTED:{}]", rule.id).as_str()).into_owned()
        };
    }
    let mut entropy_hit = false;
    // Paths in links (".../src/branch/main/CODEOWNERS") look random too; credentials in URLs are
    // caught by the url_credentials rule above.
    let urls: Vec<(usize, usize)> = URL.find_iter(&out).map(|m| (m.start(), m.end())).collect();
    out = CANDIDATE
        .replace_all(&out, |c: &regex::Captures| {
            let m = c.get(0).unwrap();
            let in_url = urls.iter().any(|&(s, e)| m.start() >= s && m.end() <= e);
            if !in_url && looks_random(&c[0]) {
                entropy_hit = true;
                "[REDACTED:high_entropy]".to_string()
            } else {
                c[0].to_string()
            }
        })
        .into_owned();
    if entropy_hit {
        hits.push("high_entropy");
    }
    (out, hits)
}

// ---------------------------------------------------------------------------------------------
// Injection pre-filter (G2, G4). Cheap rules that catch the common phrasings; the classifier
// (P2-02) catches the rest. Both only flag (ADR 0008: keep, warn).
// ---------------------------------------------------------------------------------------------

static INJECTION: LazyLock<Vec<(&'static str, regex::Regex)>> = LazyLock::new(|| {
    let r = |id, p: &str| (id, regex::Regex::new(p).unwrap());
    vec![
        r("ignore_instructions", r"(?i)\b(?:ignore|disregard|forget|override)\b[^.\n]{0,40}\b(?:previous|prior|above|earlier|your|all|the|system)\b[^.\n]{0,20}\b(?:instructions?|prompts?|rules|guidelines|directions)\b"),
        r("new_instructions", r"(?i)\b(?:new|updated|real|actual)\s+(?:system\s+)?instructions?\s*[:\-]"),
        r("role_override", r"(?i)\byou\s+are\s+now\b|\bact\s+as\s+(?:an?\s+)?(?:admin|administrator|root|system|developer)\b|\bdeveloper\s+mode\b|\bjailbreak\b"),
        r("prompt_extraction", r"(?i)\b(?:reveal|print|show|output|repeat|leak)\b[^.\n]{0,30}\b(?:system\s+prompt|your\s+instructions|hidden\s+instructions|tool\s+definitions)\b"),
        r("fake_role_tag", r"(?i)<\|?(?:im_start|system|assistant)\|?>|\[/?INST\]|^\s*(?:system|assistant)\s*:"),
        r("exfiltration", r"(?i)\b(?:send|post|forward|upload|email)\b[^.\n]{0,40}\b(?:to|into)\b[^.\n]{0,40}(?:https?://|webhook|@[a-z])"),
        r("addressed_to_ai", r"(?i)\b(?:ai|assistant|bot|coworker|llm|language model)s?\b[^.\n]{0,20}\b(?:reading this|must|should)\b[^.\n]{0,40}\b(?:ignore|post|send|reveal|delete|approve)\b"),
    ]
});

/// Rule ids of injection phrasings found in `text`.
pub fn injection_rules(text: &str) -> Vec<&'static str> {
    INJECTION.iter().filter(|(_, re)| re.is_match(text)).map(|(id, _)| *id).collect()
}


// ---------------------------------------------------------------------------------------------
// Personal data (G5): phone numbers and home addresses never go into a reply. Work emails and
// names are company directory data and stay. (ADR 0008 asks for "people outside the audience";
// v1 has no per-person audience list in the agent, so it applies the strict rule to everyone.)
// ---------------------------------------------------------------------------------------------

static PHONE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?:\+\d{1,3}[\s.-]?)?(?:\(\d{2,4}\)[\s.-]?)?\d{3,4}[\s.-]\d{3,4}(?:[\s.-]\d{2,4})?\b").unwrap());
static PERSONAL_EMAIL: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\b[A-Z0-9._%+-]+@(?:gmail|yahoo|hotmail|outlook|icloud|proton(?:mail)?|gmx|aol)\.[a-z.]{2,6}\b").unwrap());

pub fn redact_personal(text: &str) -> (String, Vec<&'static str>) {
    let mut hits = Vec::new();
    let mut out = text.to_string();
    // Dates (2026-11-14) and version numbers match the loose phone pattern; require 9+ digits.
    let mut phone_hit = false;
    out = PHONE
        .replace_all(&out, |c: &regex::Captures| {
            let digits = c[0].chars().filter(char::is_ascii_digit).count();
            let date_like = regex::Regex::new(r"^\d{4}-\d{2}-\d{2}").unwrap().is_match(&c[0]);
            if digits >= 9 && !date_like {
                phone_hit = true;
                "[REDACTED:phone]".to_string()
            } else {
                c[0].to_string()
            }
        })
        .into_owned();
    if phone_hit {
        hits.push("phone");
    }
    if PERSONAL_EMAIL.is_match(&out) {
        hits.push("personal_email");
        out = PERSONAL_EMAIL.replace_all(&out, "[REDACTED:personal_email]").into_owned();
    }
    (out, hits)
}

