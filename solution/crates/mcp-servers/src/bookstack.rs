//! BookStack: no impersonation, so reads use the "Coworker reader" service user, whose role sees
//! every book except People Ops - Confidential (ADR 0001). The off-limits filter drops that book
//! again here (ADR 0006 layer 5), even if the role were ever widened: not even titles leak.

use crate::args::{arg_str, id_arg, opt_str, tool};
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
/// Pages `list_docs` returns, titles and dates only.
const LISTED: usize = 100;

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
            "list_docs" => self.list(args).await,
            _ => Err(ToolResult::invalid(format!("unknown tool `{tool}`"))),
        }
    }

    async fn book(&self, id: u64) -> Option<Book> {
        if let Some(b) = self.books.read().await.get(&id) {
            return Some(b.clone());
        }
        self.load_books().await;
        self.books.read().await.get(&id).cloned()
    }

    /// Fills the book map from the wiki.
    async fn load_books(&self) {
        let Ok(list) = self.http.get("/api/books?count=500", &[]).await else { return };
        let mut map = self.books.write().await;
        for b in list["data"].as_array().into_iter().flatten() {
            if let (Some(i), Some(slug), Some(name)) = (b["id"].as_u64(), b["slug"].as_str(), b["name"].as_str()) {
                map.insert(i, Book { slug: slug.into(), name: name.into() });
            }
        }
    }

    /// The id of the book with this name: an exact match first (ignoring case), else the only
    /// book whose name contains it. The off-limits book is refused by name too (ADR 0006).
    async fn book_named(&self, name: &str) -> Result<u64, ToolResult> {
        self.load_books().await;
        let books: Vec<(u64, String)> = self.books.read().await.iter().filter(|(i, _)| !offlimits::bookstack_book(**i)).map(|(i, b)| (*i, b.name.clone())).collect();
        book_id_for(&books, name)
    }

    /// `list_docs` (P8-04): the wiki's pages with their book and last update, no content.
    /// Questions about the wiki as a whole ("which runbooks are stale?") need more than the ten
    /// hits search returns.
    async fn list(&self, args: Value) -> Reply {
        let book = match opt_str(&args, "book") {
            Some(name) => Some(self.book_named(&name).await?),
            None => None,
        };
        let path = list_path(opt_str(&args, "title_contains").as_deref(), book, opt_str(&args, "sort").as_deref())?;
        let found = self.http.get(&path, &[]).await.map_err(|e| ToolResult::rejected(format!("wiki listing failed: {}", e.message)))?;
        let (mut pages, mut sources) = (Vec::new(), Vec::new());
        for p in found["data"].as_array().into_iter().flatten() {
            let book_id = p["book_id"].as_u64().unwrap_or_default();
            if offlimits::bookstack_book(book_id) {
                continue;
            }
            let (id, title) = (p["id"].as_u64().unwrap_or_default(), p["name"].as_str().unwrap_or_default());
            let book = self.book(book_id).await.unwrap_or_default();
            let updated = p["updated_at"].as_str().map(|d| day(d).to_string());
            let url = format!("{}/books/{}/page/{}", self.public_url, book.slug, p["slug"].as_str().unwrap_or_default());
            pages.push(json!({ "page_id": id, "source_id": format!("bookstack:page:{id}"), "title": title, "book": book.name, "updated_at": updated }));
            sources.push(page_source(id, title, url, updated));
        }
        let note = "Titles and last-update dates only; read_doc returns a page in full. A page that hasn't changed in over a year may be out of date: say so.";
        Ok(ToolResult::ok(json!({ "count": pages.len(), "pages": pages, "note": note }), sources))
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

/// The wiki's page list for the arguments: a title filter, one book, and the order.
fn list_path(title_contains: Option<&str>, book: Option<u64>, sort: Option<&str>) -> Result<String, ToolResult> {
    let order = match sort {
        None | Some("recently_updated") => "-updated_at",
        Some("least_recently_updated") | Some("oldest") => "%2Bupdated_at",
        Some("title") => "name",
        Some(other) => return Err(ToolResult::invalid(format!("`sort` must be recently_updated, least_recently_updated or title, not `{other}`"))),
    };
    let mut path = format!("/api/pages?count={LISTED}&sort={order}");
    if let Some(text) = title_contains {
        path.push_str(&format!("&filter%5Bname:like%5D={}", urlencoding::encode(&format!("%{text}%"))));
    }
    if let Some(id) = book {
        path.push_str(&format!("&filter%5Bbook_id%5D={id}"));
    }
    Ok(path)
}

/// A book by name among (id, name): exact (ignoring case), else the only one that contains it.
fn book_id_for(books: &[(u64, String)], name: &str) -> Result<u64, ToolResult> {
    let lower = name.to_lowercase();
    if let Some((id, _)) = books.iter().find(|(_, n)| n.to_lowercase() == lower) {
        return Ok(*id);
    }
    let matches: Vec<&(u64, String)> = books.iter().filter(|(_, n)| n.to_lowercase().contains(&lower)).collect();
    match matches.as_slice() {
        [(id, _)] => Ok(*id),
        _ => {
            let mut names: Vec<&str> = books.iter().map(|(_, n)| n.as_str()).collect();
            names.sort_unstable();
            Err(ToolResult::invalid(format!("no single wiki book called `{name}`; the books are: {}", names.join(", "))))
        }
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
            tool(
                "list_docs",
                "List wiki pages with their book and when each was last updated, without their content: all of them, those whose title contains some text, or one book's. Use it for questions about many pages at once, e.g. 'which runbooks haven't been updated in a year' (title_contains Runbook, sort least_recently_updated) or 'what policies do we have'.",
                json!({
                    "title_contains": { "type": "string", "description": "Text the title must contain, e.g. Runbook" },
                    "book": { "type": "string", "description": "Book name, e.g. Company Policies or Engineering Handbook" },
                    "sort": { "type": "string", "enum": ["recently_updated", "least_recently_updated", "title"], "description": "Default recently_updated; least_recently_updated puts stale pages first" }
                }),
                &[],
            ),
        ]
    }

    fn call<'a>(&'a self, _claims: &'a RunClaims, tool: &'a str, args: Value) -> ToolFuture<'a> {
        Box::pin(self.run(tool, args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listing_filters_by_title_and_book_and_sorts_stale_first() {
        assert_eq!(list_path(None, None, None).unwrap(), "/api/pages?count=100&sort=-updated_at");
        let stale = list_path(Some("Runbook"), Some(9), Some("least_recently_updated")).unwrap();
        assert_eq!(stale, "/api/pages?count=100&sort=%2Bupdated_at&filter%5Bname:like%5D=%25Runbook%25&filter%5Bbook_id%5D=9");
        assert!(list_path(None, None, Some("by_owner")).is_err());
    }

    #[test]
    fn a_book_is_found_by_its_name_or_a_unique_part_of_it() {
        let books = vec![(1, "Company Policies".to_string()), (9, "Engineering Handbook".to_string()), (12, "People Ops".to_string())];
        assert_eq!(book_id_for(&books, "engineering handbook").ok(), Some(9));
        assert_eq!(book_id_for(&books, "policies").ok(), Some(1));
        assert!(book_id_for(&books, "o").is_err());
        assert!(book_id_for(&books, "Finance").is_err());
    }
}
