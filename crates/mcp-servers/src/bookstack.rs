//! BookStack: no impersonation, so reads use the "Coworker reader" service user, whose role sees
//! every book except People Ops - Confidential (ADR 0001). The off-limits filter drops that book
//! again here (ADR 0006 layer 5), even if the role were ever widened: not even titles leak.

use crate::http::{Http, env};
use crate::{System, arg_str, strip_html, tool};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::{PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::RwLock;

pub struct BookStack {
    http: Http,
    /// book id -> (slug, name)
    books: RwLock<HashMap<u64, (String, String)>>,
}

impl BookStack {
    pub fn from_env() -> anyhow::Result<Self> {
        let auth = format!("Token {}:{}", env("BOOKSTACK_TOKEN_ID")?, env("BOOKSTACK_TOKEN_SECRET")?);
        let base = std::env::var("BOOKSTACK_URL").unwrap_or_else(|_| "http://wiki".into());
        Ok(BookStack { http: Http::new(&base, vec![("Authorization".into(), auth)]), books: RwLock::new(HashMap::new()) })
    }

    async fn book(&self, id: u64) -> Option<(String, String)> {
        if let Some(b) = self.books.read().await.get(&id) {
            return Some(b.clone());
        }
        let list = self.http.get("/api/books?count=500", &[]).await.ok()?;
        let mut map = self.books.write().await;
        for b in list["data"].as_array().cloned().unwrap_or_default() {
            if let (Some(i), Some(s), Some(n)) = (b["id"].as_u64(), b["slug"].as_str(), b["name"].as_str()) {
                map.insert(i, (s.to_string(), n.to_string()));
            }
        }
        map.get(&id).cloned()
    }

    fn page_source(id: u64, name: &str, url: String, updated_at: Option<String>) -> Source {
        Source { id: format!("bookstack:page:{id}"), system: "bookstack".into(), url, title: name.into(), updated_at, restriction: PUBLIC.into(), stale: false }
    }

    async fn search(&self, args: Value) -> ToolResult {
        let query = match arg_str(&args, "query") {
            Ok(q) => q,
            Err(e) => return e,
        };
        let found = match self.http.get(&format!("/api/search?query={}&count=10", urlencoding::encode(&query)), &[]).await {
            Ok(v) => v,
            Err(e) => return ToolResult::rejected(format!("wiki search failed: {}", e.message)),
        };
        let mut hits = Vec::new();
        let mut sources = Vec::new();
        for d in found["data"].as_array().cloned().unwrap_or_default() {
            let book_id = d["book_id"].as_u64().or(if d["type"] == "book" { d["id"].as_u64() } else { None });
            if book_id.is_some_and(offlimits::bookstack_book) {
                continue; // ADR 0006: never returned, not even the title
            }
            if d["type"] != "page" {
                continue;
            }
            let id = d["id"].as_u64().unwrap_or_default();
            let name = d["name"].as_str().unwrap_or_default();
            let updated = d["updated_at"].as_str().map(|s| s[..10.min(s.len())].to_string());
            hits.push(json!({
                "page_id": id,
                "source_id": format!("bookstack:page:{id}"),
                "title": name,
                "book": d["book"]["name"],
                "updated_at": updated,
                "preview": strip_html(d["preview_html"]["content"].as_str().unwrap_or_default()),
            }));
            sources.push(Self::page_source(id, name, d["url"].as_str().unwrap_or_default().to_string(), updated));
        }
        if hits.is_empty() {
            return ToolResult::ok(json!({ "query": query, "pages": [], "note": "no wiki pages matched; try other words" }), vec![]);
        }
        // Small models answer from previews and miss what the preview cuts off (e.g. a note under
        // an approved answer). Foo's pages are short, so the top three come back in full.
        for hit in hits.iter_mut().take(3) {
            let id = hit["page_id"].as_u64().unwrap_or_default();
            if let Ok(page) = self.http.get(&format!("/api/pages/{id}"), &[]).await {
                let body = page["markdown"].as_str().filter(|m| !m.is_empty()).map(str::to_string).unwrap_or_else(|| strip_html(page["html"].as_str().unwrap_or_default()));
                // Kept short so three pages fit qwen3:14b's 4k-token context (docs/models.md). A cut-off
                // page says so, so a long table isn't read as complete (P1 eval D3).
                hit["content"] = json!(body.chars().take(2500).collect::<String>());
                if body.chars().count() > 2500 {
                    hit["truncated"] = json!("cut off here; read_doc returns the full page");
                }
            }
        }
        ToolResult::ok(json!({ "query": query, "pages": hits, "note": "the top pages include their full content; read_doc returns any other page in full" }), sources)
    }

    async fn read(&self, args: Value) -> ToolResult {
        let id = match args.get("page_id").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))) {
            Some(i) => i,
            None => return ToolResult::invalid("`page_id` is required (a number from search_docs)"),
        };
        let page = match self.http.get(&format!("/api/pages/{id}"), &[]).await {
            Ok(v) => v,
            Err(e) if e.status == Some(404) => return ToolResult::rejected(format!("no wiki page {id}, or it isn't visible to coworkers")),
            Err(e) => return ToolResult::rejected(format!("wiki error: {}", e.message)),
        };
        let book_id = page["book_id"].as_u64().unwrap_or_default();
        if offlimits::bookstack_book(book_id) {
            return ToolResult::rejected(offlimits::refusal("This wiki book", "People Ops - Confidential"));
        }
        let (book_slug, book_name) = self.book(book_id).await.unwrap_or_default();
        let name = page["name"].as_str().unwrap_or_default();
        let url = format!("{}/books/{book_slug}/page/{}", public_url(), page["slug"].as_str().unwrap_or_default());
        let updated = page["updated_at"].as_str().map(|s| s[..10.min(s.len())].to_string());
        let body = page["markdown"].as_str().filter(|m| !m.is_empty()).map(str::to_string).unwrap_or_else(|| strip_html(page["html"].as_str().unwrap_or_default()));
        ToolResult::ok(
            json!({
                "page_id": id,
                "source_id": format!("bookstack:page:{id}"),
                "title": name,
                "book": book_name,
                "updated_at": updated,
                "content": body.chars().take(6000).collect::<String>(),
            }),
            vec![Self::page_source(id, name, url, updated)],
        )
    }
}

pub fn public_url() -> String {
    std::env::var("BOOKSTACK_PUBLIC_URL").unwrap_or_else(|_| "http://localhost:6875".into()).trim_end_matches('/').to_string()
}

impl System for BookStack {
    fn name(&self) -> &'static str {
        "bookstack"
    }

    fn tools(&self) -> Vec<ToolDef> {
        vec![
            tool(
                "search_docs",
                "Search the company wiki (policies, runbooks, how-tos, the service catalog). Returns matching pages with a short preview and when each was last updated. Use read_doc for the full page.",
                json!({ "query": { "type": "string", "description": "A few keywords, e.g. 'SaaS tool approval' or 'runbook sessions'" } }),
                &["query"],
            ),
            tool(
                "read_doc",
                "Read one wiki page in full, by the page_id from search_docs.",
                json!({ "page_id": { "type": "integer", "description": "page_id from search_docs" } }),
                &["page_id"],
            ),
        ]
    }

    fn call<'a>(&'a self, _claims: &'a RunClaims, tool: &'a str, args: Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolResult> + Send + 'a>> {
        Box::pin(async move {
            match tool {
                "search_docs" => self.search(args).await,
                "read_doc" => self.read(args).await,
                _ => ToolResult::invalid(format!("unknown tool `{tool}`")),
            }
        })
    }
}
