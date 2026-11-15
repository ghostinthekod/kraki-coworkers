//! Sign-in: admin accounts, password hashes, sessions.

use super::{esc, page};
use crate::App;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) const COOKIE: &str = "auditor_session";
pub(super) const SESSION: Duration = Duration::from_secs(8 * 3600);

/// `admin:<salt hex>:<argon2id hash hex>,...` from AUDITOR_ADMINS (written by cargo xtask bootstrap).
pub fn parse_admins(spec: &str) -> HashMap<String, (Vec<u8>, Vec<u8>)> {
    spec.split(',')
        .filter_map(|e| {
            let mut p = e.trim().splitn(3, ':');
            let (user, salt, hash) = (p.next()?, p.next()?, p.next()?);
            Some((user.to_string(), (hex::decode(salt).ok()?, hex::decode(hash).ok()?)))
        })
        .collect()
}

pub fn hash_password(password: &str, salt: &[u8]) -> Vec<u8> {
    let mut out = [0u8; 32];
    argon2::Argon2::default().hash_password_into(password.as_bytes(), salt, &mut out).expect("argon2 accepts a 16-byte salt");
    out.to_vec()
}

pub(super) fn check_password(app: &App, user: &str, password: &str) -> bool {
    let Some((salt, want)) = app.admins.get(user) else { return false };
    let got = hash_password(password, salt);
    got.len() == want.len() && got.iter().zip(want).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

/// The signed-in admin, if the session cookie is valid.
pub(super) async fn admin(app: &App, headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    let sid = cookie.split(';').find_map(|c| c.trim().strip_prefix(&format!("{COOKIE}=")))?;
    let mut sessions = app.sessions.write().await;
    sessions.retain(|_, (_, t)| t.elapsed() < SESSION);
    sessions.get(sid).map(|(u, _)| u.clone())
}

pub(super) fn to_login() -> Response {
    Redirect::to("/login").into_response()
}

pub(super) async fn login_page() -> Html<String> {
    page("Sign in", None, false, &login_form(""))
}

pub(super) fn login_form(error: &str) -> String {
    format!(
        "<form method=\"post\" action=\"/login\" class=\"card login\"><h1>Sign in</h1><p class=\"muted\">Platform admins only. This page names people.</p>{}<label>User<input name=\"user\" autocomplete=\"username\" required></label><label>Password<input name=\"password\" type=\"password\" autocomplete=\"current-password\" required></label><button class=\"primary\">Sign in</button></form>",
        if error.is_empty() { String::new() } else { format!("<p class=\"error\">{}</p>", esc(error)) }
    )
}

#[derive(Deserialize)]
pub(super) struct LoginForm {
    pub(super) user: String,
    pub(super) password: String,
}

pub(super) async fn login(State(app): State<Arc<App>>, Form(f): Form<LoginForm>) -> Response {
    if !check_password(&app, &f.user, &f.password) {
        tracing::warn!(user = %f.user, "alerts page: sign-in refused");
        return (StatusCode::UNAUTHORIZED, page("Sign in", None, false, &login_form("Wrong user or password."))).into_response();
    }
    let sid = uuid::Uuid::new_v4().simple().to_string() + &uuid::Uuid::new_v4().simple().to_string();
    app.sessions.write().await.insert(sid.clone(), (f.user.clone(), Instant::now()));
    tracing::info!(user = %f.user, "alerts page: signed in");
    (
        [(header::SET_COOKIE, format!("{COOKIE}={sid}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", SESSION.as_secs()))],
        Redirect::to("/alerts"),
    )
        .into_response()
}

pub(super) async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(cookie) = headers.get(header::COOKIE).and_then(|c| c.to_str().ok())
        && let Some(sid) = cookie.split(';').find_map(|c| c.trim().strip_prefix(&format!("{COOKIE}="))) {
            app.sessions.write().await.remove(sid);
        }
    ([(header::SET_COOKIE, format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"))], Redirect::to("/login")).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_passwords_are_checked_against_their_hash() {
        let salt = [7u8; 16];
        let spec = format!("admin:{}:{}", hex::encode(salt), hex::encode(hash_password("Foo-Admin-2026!", &salt)));
        let admins = parse_admins(&spec);
        let (s, h) = &admins["admin"];
        assert_eq!(&hash_password("Foo-Admin-2026!", s), h);
        assert_ne!(&hash_password("wrong", s), h);
    }
}
