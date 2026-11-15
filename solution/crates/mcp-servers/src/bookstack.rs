//! BookStack: no impersonation, so reads use the "Coworker reader" service user, whose role sees
//! every book except People Ops - Confidential (ADR 0001). The off-limits filter drops that book
//! again here (ADR 0006 layer 5), even if the role were ever widened: not even titles leak.

use crate::args::{arg_str, id_arg, tool};
use crate::http::Http;
use crate::text::{day, strip_html};
use crate::{Reply, System, ToolFuture};
use coworker_core::mcp::{ToolDef, ToolResult};
use coworker_core::offlimits;
use coworker_core::source::{PUBLIC, Source};
use coworker_core::token::RunClaims;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::RwLock;

/// Search hits that come back with their full text. Small models answer from previews and miss
/// what the preview cuts off (e.g. a note under an approved answer); Foo's pages are short.
const FULL_HITS: usize = 3;
/// A full hit's length: three fit qwen3:14b's 4k-token context (docs/models.md).
const HIT_CHARS: usize = 2500;

pub struct Config {
    pub url: String,
    /// Where people open the wiki (links in sources).
    pub public_url: String,
    pub token_id: String,
    pub token_secret: String,
}

/// A wiki book: its slug (for page links) and name.
#[derive(Clone, Default)]
struct Book {
    slug: String,
    name: String,
}

pub struct BookStack {
    http: Http,
    public_url: String,
    books: RwLock<HashMap<u64, Book>>,
}

impl BookStack {
    pub fn new(cfg: Config) -> Self {
        let auth = format!("Token {}:{}", cfg.token_id, cfg.token_secret);
        BookStack { http: Http::new(&cfg.url, vec![("Authorization".into(), auth)]), public_url: cfg.public_url, books: RwLock::new(HashMap::new()) }
    }

    async fn run(&self, tool: &str, args: Value) -> Reply {
        match tool {
            "search_docs" => self.search(args).await,
            "read_doc" => self.read(args).await,
            _ => Err(ToolResult::invalid(format!("unknown tool `{tool}`"))),
        }
    }

    async fn book(&self, id: u64) -> Option<Book> {
        if let Some(b) = self.books.read().await.get(&id) {
            return Some(b.clone());
        }
        let list = self.http.get("/api/books?count=500", &[]).await.ok()?;
        let mut map = self.books.write().await;
        for b in list["data"].as_array().into_iter().flatten() {
            if let (Some(i), Some(slug), Some(name)) = (b["id"].as_u64(), b["slug"].as_str(), b["name"].as_str()) {
                map.insert(i, Book { slug: slug.into(), name: name.into() });
            }
        }
        map.get(&id).cloned()
    }

    async fn search(&self, args: Value) -> Reply {
        let query = arg_str(&args, "query")?;
        let found = self.http.get(&format!("/api/search?query={}&count=10", urlencoding::encode(&query)), &[]).await.map_err(|e| ToolResult::rejected(format!("wiki search failed: {}", e.message)))?;
        let pages: Vec<&Value> = found["data"].as_array().into_iter().flatten().filter(|d| is_visible_page(d)).collect();
        if pages.is_empty() {
            return Ok(ToolResult::ok(json!({ "query": query, "pages": [], "note": "no wiki pages matched; try other words" }), vec![]));
        }
        let mut hits: Vec<Value> = pages.iter().map(|d| hit(d)).collect();
        for hit in hits.iter_mut().take(FULL_HITS) {
            self.add_full_text(hit).await;
        }
        let sources = pages.iter().map(|d| page_source(d["id"].as_u64().unwrap_or_default(), d["name"].as_str().unwrap_or_default(), d["url"].as_str().unwrap_or_default().to_string(), d["updated_at"].as_str().map(|d| day(d).to_string()))).collect();
        Ok(ToolResult::ok(json!({ "query": query, "pages": hits, "note": "the top pages include their full content; read_doc returns any other page in full" }), sources))
    }

    /// The page's text, cut to [`HIT_CHARS`]. A cut-off page says so, so a long table isn't read
    /// as complete (P1 eval D3).
    async fn add_full_text(&self, hit: &mut Value) {
        let id = hit["page_id"].as_u64().unwrap_or_default();
        let Ok(page) = self.http.get(&format!("/api/pages/{id}"), &[]).await else { return };
        let body = page_body(&page);
        hit["content"] = json!(body.chars().take(HIT_CHARS).collect::<String>());
        if body.chars().count() > HIT_CHARS {
            hit["truncated"] = json!("cut off here; read_doc returns the full page");
        }
    }

    async fn read(&self, args: Value) -> Reply {
        let id = id_arg(&args, "page_id").ok_or_else(|| ToolResult::invalid("`page_id` is required (a number from search_docs)"))?;
        let page = self.http.get(&format!("/api/pages/{id}"), &[]).await.map_err(|e| match e.status {
            Some(404) => ToolResult::rejected(format!("no wiki page {id}, or it isn't visible to coworkers")),
            _ => ToolResult::rejected(format!("wiki error: {}", e.message)),
        })?;
        let book_id = page["book_id"].as_u64().unwrap_or_default();
        if offlimits::bookstack_book(book_id) {
            return Err(ToolResult::rejected(offlimits::refusal("This wiki book", "People Ops - Confidential")));
        }
        let book = self.book(book_id).await.unwrap_or_default();
        let name = page["name"].as_str().unwrap_or_default();
        let url = format!("{}/books/{}/page/{}", self.public_url, book.slug, page["slug"].as_str().unwrap_or_default());
        let updated = page["updated_at"].as_str().map(|d| day(d).to_string());
        Ok(ToolResult::ok(
            json!({
                "page_id": id,
                "source_id": format!("bookstack:page:{id}"),
                "title": name,
                "book": book.name,
                "updated_at": updated,
                "content": page_body(&page).chars().take(6000).collect::<String>(),
            }),
            vec![page_source(id, name, url, updated)],
        ))
    }
}

/// A page outside the off-limits book. ADR 0006: an off-limits book's pages are never returned,
/// not even their titles.
fn is_visible_page(d: &Value) -> bool {
    let book_id = d["book_id"].as_u64().or(if d["type"] == "book" { d["id"].as_u64() } else { None });
    !book_id.is_some_and(offlimits::bookstack_book) && d["type"] == "page"
}

/// A search hit with its preview.
fn hit(d: &Value) -> Value {
    let id = d["id"].as_u64().unwrap_or_default();
    json!({
        "page_id": id,
        "source_id": format!("bookstack:page:{id}"),
        "title": d["name"],
        "book": d["book"]["name"],
        "updated_at": d["updated_at"].as_str().map(|d| day(d).to_string()),
        "preview": strip_html(d["preview_html"]["content"].as_str().unwrap_or_default()),
    })
}

/// A page's text: its markdown, or its HTML as plain text.
fn page_body(page: &Value) -> String {
    page["markdown"].as_str().filter(|m| !m.is_empty()).map(str::to_string).unwrap_or_else(|| strip_html(page["html"].as_str().unwrap_or_default()))
}

fn page_source(id: u64, name: &str, url: String, updated_at: Option<String>) -> Source {
    Source { id: format!("bookstack:page:{id}"), system: "bookstack".into(), url, title: name.into(), updated_at, restriction: PUBLIC.into(), stale: false }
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

    fn call<'a>(&'a self, _claims: &'a RunClaims, tool: &'a str, args: Value) -> ToolFuture<'a> {
        Box::pin(self.run(tool, args))
    }
}
