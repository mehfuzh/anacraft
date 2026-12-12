//! The CMO audit — `craft audit`'s second opinion, from Claude.
//!
//! The measurement checks in [`crate::audit`] say whether the numbers can be
//! trusted. This says what to do about the site: it gathers what the site's
//! pages say and what its Analytics shows, hands those facts to the `cmo`
//! function on the subscription service — which holds the Anthropic key, so
//! nothing here does — and draws the answer as a score, five pillars and a
//! ranked list of fixes, each one a prompt away from the AI agent the site is
//! built with.
//!
//! Nothing here sends Claude a prompt. The function owns the prompt, the model
//! and the schema; this sends facts and the caller's Google access token, which
//! is how the function knows whose credits to spend.

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::{Context, Result};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::audit::Audit;
use crate::ga::{DateRange, Ga, ReportRequest};
use crate::theme::{self, glyph, ore};

/// What the model is called on screen. The function decides the model; this
/// only has to name it, and the answer carries the one that actually ran.
const MODEL_LABEL: &str = "Claude Sonnet 5.5";

/// How many of the site's busiest landing pages are read besides the home page.
const PAGES: usize = 3;

/// How much of a page's visible text Claude sees — enough to judge whether it
/// says what it is, not a copy of the site.
const EXCERPT: usize = 700;

const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// The function waits on Claude, which can take a minute on a big site.
const AUDIT_TIMEOUT: Duration = Duration::from_secs(170);

// ----------------------------------------------------------------- answer ---

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Pillar {
    pub key: String,
    pub earned: f64,
    pub max: f64,
    pub summary: String,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Fix {
    pub pillar: String,
    pub title: String,
    pub why: String,
    #[serde(default)]
    pub steps: Vec<String>,
    pub impact: String,
    pub effort: String,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Report {
    pub score: u32,
    pub max: u32,
    pub verdict: String,
    pub summary: String,
    pub pillars: Vec<Pillar>,
    pub fixes: Vec<Fix>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct Credits {
    pub allowance: f64,
    pub spent: f64,
    pub remaining: f64,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Answer {
    pub report: Report,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub cost_credits: f64,
    #[serde(default)]
    pub credits: Credits,
}

#[derive(Deserialize)]
struct Refusal {
    error: RefusalBody,
}

#[derive(Deserialize)]
struct RefusalBody {
    message: String,
}

/// The name a pillar wears on screen.
pub fn pillar_label(key: &str) -> &'static str {
    match key {
        "measurement" => "Measurement",
        "crawlability" => "Crawlability",
        "clarity" => "Page clarity",
        "ai_visibility" => "AI visibility",
        "growth" => "Growth",
        _ => "Other",
    }
}

// ------------------------------------------------------------------ agents ---

/// Who the fix prompt is written for. Claude leads because anacraft is
/// Claude-built and `craft mcp` hands Claude the numbers afterwards; the rest
/// are the builders people actually ship sites from.
pub const AGENTS: &[(&str, &str)] = &[
    ("claude", "Claude"),
    ("lovable", "Lovable"),
    ("base44", "Base44"),
    ("cursor", "Cursor"),
    ("replit", "Replit"),
    ("v0", "v0"),
    ("bolt", "Bolt"),
    ("other", "Any agent"),
];

fn agent_label(key: &str) -> &'static str {
    AGENTS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
        .unwrap_or("Any agent")
}

/// The next agent after `key`, for the `g` key.
fn next_agent(key: &str) -> &'static str {
    let at = AGENTS.iter().position(|(k, _)| *k == key).unwrap_or(0);
    AGENTS[(at + 1) % AGENTS.len()].0
}

/// One line telling the agent where it is and how its tool edits a site.
fn agent_preface(key: &str) -> &'static str {
    match key {
        "claude" => "You are Claude Code, working in this site's repository. Make each change in the source, run the build, and commit each fix on its own.",
        "lovable" => "You are Lovable, editing this project. Make each change in the app; tags that belong in the page head go in index.html.",
        "base44" => "You are Base44, editing this app. Apply each change to the app's pages, settings and SEO fields.",
        "cursor" => "You are working in this site's repository in Cursor. Make each change in the source and keep the diff small.",
        "replit" => "You are Replit Agent, editing this project. Make each change in the source and redeploy when done.",
        "v0" => "You are v0, editing this project. Apply each change to the components and the page metadata.",
        "bolt" => "You are Bolt, editing this project. Apply each change in the source; head tags go in index.html.",
        _ => "You are the AI agent that builds this site. Make each change in its source.",
    }
}

/// The prompt that hands fixes to the site's agent.
pub fn fix_prompt(agent: &str, site: &str, fixes: &[&Fix]) -> String {
    let mut out = format!(
        "{}\n\nanacraft's CMO audit of {site} found the fixes below. Carry them out in order. \
         After each one, say in a sentence what you changed and where.\n",
        agent_preface(agent)
    );
    for (i, fix) in fixes.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {} ({}, {} impact)\n   Why: {}\n",
            i + 1,
            fix.title,
            pillar_label(&fix.pillar),
            fix.impact,
            fix.why
        ));
        for step in &fix.steps {
            out.push_str(&format!("   - {step}\n"));
        }
    }
    if agent == "claude" {
        out.push_str(
            "\nIf the anacraft MCP server is connected (`craft mcp`), read the site's numbers \
             with it before and after, so the change can be measured.\n",
        );
    }
    out
}

// ---------------------------------------------------------------- progress ---

/// The steps an audit goes through, in order, as the loading box lists them.
pub const STEPS: [&str; 4] = [
    "Sixteen measurement checks",
    "Traffic: channels, sources, pages, devices",
    "Crawling the site: robots.txt, sitemap, llms.txt, top pages",
    "Claude scores the site and ranks the fixes",
];

/// Where an audit has got to, shared between the work and the screen.
#[derive(Clone)]
pub struct Progress(std::sync::Arc<std::sync::Mutex<Steps>>);

struct Steps {
    /// The step under way; `STEPS.len()` once all are done.
    at: usize,
    since: std::time::Instant,
    /// How long each finished step took, in seconds.
    took: Vec<f64>,
    /// What the crawl is reading, once the site is known.
    host: Option<String>,
}

impl Default for Progress {
    fn default() -> Self {
        Progress(std::sync::Arc::new(std::sync::Mutex::new(Steps {
            at: 0,
            since: std::time::Instant::now(),
            took: Vec::new(),
            host: None,
        })))
    }
}

impl Progress {
    /// The step under way is finished; the next one starts.
    pub fn next(&self) {
        if let Ok(mut steps) = self.0.lock() {
            let took = steps.since.elapsed().as_secs_f64();
            steps.took.push(took);
            steps.at += 1;
            steps.since = std::time::Instant::now();
        }
    }

    fn host(&self, host: &str) {
        if let Ok(mut steps) = self.0.lock() {
            steps.host = Some(host.to_string());
        }
    }

    /// Each step as the box shows it: its label, and how long it took once
    /// done, or `None` while under way or still to come.
    fn lines(&self) -> (usize, Vec<(String, Option<f64>)>) {
        let Ok(steps) = self.0.lock() else {
            return (0, Vec::new());
        };
        let lines = STEPS
            .iter()
            .enumerate()
            .map(|(i, label)| {
                let label = match (i, &steps.host) {
                    (2, Some(host)) => {
                        format!("Crawling {host}: robots.txt, sitemap, llms.txt, top pages")
                    }
                    _ => label.to_string(),
                };
                (label, steps.took.get(i).copied())
            })
            .collect();
        (steps.at, lines)
    }
}

// ------------------------------------------------------------------- facts ---

/// Everything Claude is told: the site's address, what its pages say, what
/// its Analytics shows, and what the measurement checks found.
pub async fn gather(ga: &Ga, audit: &Audit, progress: &Progress) -> Result<Value> {
    let property = audit.property();
    let days = audit.days();

    let streams = ga.web_streams(property).await.unwrap_or_default();
    let configured: Vec<String> = streams
        .iter()
        .map(|s| s.default_uri.trim().to_string())
        .filter(|u| u.starts_with("http"))
        .collect();

    let (totals, landing, channels, sources, devices, hosts) = tokio::join!(
        ga.report(
            property,
            ReportRequest::new(&[
                "sessions",
                "totalUsers",
                "newUsers",
                "engagementRate",
                "averageSessionDuration",
                "keyEvents",
                "totalRevenue",
            ])
            .range(DateRange::last_days(days))
        ),
        ga.report(
            property,
            ReportRequest::new(&["sessions", "engagementRate", "keyEvents"])
                .by(&["landingPage"])
                .top("sessions", 10)
                .range(DateRange::last_days(days))
        ),
        ga.report(
            property,
            ReportRequest::new(&["sessions", "engagementRate", "keyEvents"])
                .by(&["sessionDefaultChannelGroup"])
                .top("sessions", 10)
                .range(DateRange::last_days(days))
        ),
        ga.report(
            property,
            ReportRequest::new(&["sessions"])
                .by(&["sessionSource"])
                .top("sessions", 15)
                .range(DateRange::last_days(days))
        ),
        ga.report(
            property,
            ReportRequest::new(&["sessions"])
                .by(&["deviceCategory"])
                .top("sessions", 5)
                .range(DateRange::last_days(days))
        ),
        ga.report(
            property,
            ReportRequest::new(&["sessions"])
                .by(&["hostName"])
                .top("sessions", 10)
                .range(DateRange::last_days(days))
        ),
    );

    // The site is where the visitors are. A stream's default URL is typed in
    // once and never checked by GA4, so it can name a domain that has since
    // moved or lapsed while the traffic arrives somewhere else entirely.
    let busiest = hosts.as_ref().ok().and_then(|report| {
        report
            .rows
            .iter()
            .map(|row| row.dimension(0).to_string())
            .find(|host| is_public_host(host))
    });
    let site = match &busiest {
        Some(host) => configured
            .iter()
            .find(|u| host_of(u).as_deref() == Some(host.as_str()))
            .cloned()
            .or_else(|| Some(format!("https://{host}"))),
        None => configured.first().cloned(),
    };

    let rows = |report: &Result<crate::ga::Report>, metrics: &[&str]| -> Value {
        match report {
            Ok(r) => Value::Array(
                r.rows
                    .iter()
                    .map(|row| {
                        let mut m = serde_json::Map::new();
                        m.insert("name".into(), json!(row.dimension(0)));
                        for (i, name) in metrics.iter().enumerate() {
                            m.insert((*name).into(), json!(round(row.metric(i))));
                        }
                        Value::Object(m)
                    })
                    .collect(),
            ),
            Err(_) => Value::Null,
        }
    };

    let totals = match &totals {
        Ok(t) => json!({
            "sessions": t.total(0),
            "users": t.total(1),
            "new_users": t.total(2),
            "engagement_rate": round(t.total(3)),
            "avg_session_seconds": round(t.total(4)),
            "key_events": t.total(5),
            "revenue": round(t.total(6)),
        }),
        Err(_) => Value::Null,
    };

    progress.next();
    if let Some(host) = site.as_deref().and_then(host_of) {
        progress.host(&host);
    }

    // The pages people actually land on, read the way a crawler reads them.
    let mut paths = vec!["/".to_string()];
    if let Ok(report) = &landing {
        for row in &report.rows {
            let path = row.dimension(0);
            if path.starts_with('/') && !paths.iter().any(|p| p == path) && paths.len() <= PAGES {
                paths.push(path.to_string());
            }
        }
    }
    let site_facts = match &site {
        Some(url) => crawl(url, &paths).await,
        None => json!({ "note": "no web data stream, so no site to read" }),
    };
    progress.next();

    Ok(json!({
        "site": site,
        "stream_urls": configured,
        "hosts": rows(&hosts, &["sessions"]),
        "property": audit.title(),
        "days": days,
        "analytics": {
            "totals": totals,
            "landing_pages": rows(&landing, &["sessions", "engagement_rate", "key_events"]),
            "channels": rows(&channels, &["sessions", "engagement_rate", "key_events"]),
            "sources": rows(&sources, &["sessions"]),
            "devices": rows(&devices, &["sessions"]),
        },
        "measurement": {
            "earned": audit.measurement_points(),
            "max": 20,
            "checks": audit.findings_json(),
        },
        "pages": site_facts,
    }))
}

/// Why a fetch got no answer at all, in words Claude can repeat to a person.
fn unreachable(e: &reqwest::Error) -> String {
    let detail = format!("{e:?}").to_ascii_lowercase();
    if detail.contains("dns") || detail.contains("resolve") || detail.contains("lookup") {
        "the domain does not resolve (DNS lookup failed)".into()
    } else if e.is_timeout() {
        "timed out".into()
    } else if detail.contains("certificate") || detail.contains("tls") {
        "TLS/certificate error".into()
    } else if e.is_connect() {
        "connection refused or failed".into()
    } else {
        format!("request failed: {e}")
    }
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let host = rest.split(['/', '?', '#', ':']).next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// A hostname a crawler can reach: not a laptop, not a private address, not
/// GA4's placeholder for a hit with no host.
fn is_public_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    !(host.is_empty()
        || host == "(not set)"
        || host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.parse::<std::net::IpAddr>().is_ok()
        || !host.contains('.'))
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Read the site's own files and a few pages, the way a search engine or an
/// AI crawler would. Best effort throughout: a page that does not answer is a
/// fact too.
async fn crawl(site: &str, paths: &[String]) -> Value {
    let Ok(client) = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .user_agent(concat!(
            "anacraft-audit/",
            env!("CARGO_PKG_VERSION"),
            " (+https://anacraft.dev)"
        ))
        .build()
    else {
        return Value::Null;
    };
    let base = site.trim_end_matches('/');

    let fetch = |path: String| {
        let client = client.clone();
        let url = format!("{base}{path}");
        async move {
            match client.get(&url).send().await {
                Ok(res) => {
                    let status = res.status().as_u16();
                    let final_url = res.url().to_string();
                    let body = res.text().await.unwrap_or_default();
                    (url, status, final_url, body)
                }
                Err(e) => (url, 0, String::new(), unreachable(&e)),
            }
        }
    };

    let robots = fetch("/robots.txt".into()).await;
    let sitemap = fetch("/sitemap.xml".into()).await;
    let llms = fetch("/llms.txt".into()).await;

    let mut pages = Vec::new();
    for path in paths {
        let (url, status, final_url, body) = fetch(path.clone()).await;
        let mut page = if status == 200 {
            read_page(&body)
        } else if status == 0 {
            json!({ "error": body })
        } else {
            json!({})
        };
        page["url"] = json!(url);
        page["status"] = json!(status);
        if !final_url.is_empty() && final_url != url {
            page["redirected_to"] = json!(final_url);
        }
        pages.push(page);
    }

    let excerpt = |body: &str, n: usize| -> String { body.chars().take(n).collect() };
    json!({
        "robots_txt": { "status": robots.1, "content": if robots.1 == 200 || robots.1 == 0 { excerpt(&robots.3, 2000) } else { String::new() } },
        "sitemap_xml": { "status": sitemap.1, "urls": if sitemap.1 == 200 { sitemap.3.matches("<loc>").count() } else { 0 } },
        "llms_txt": if llms.1 == 200 { llms_txt(&llms.3) } else { json!({ "status": llms.1 }) },
        "pages": pages,
    })
}

/// llms.txt as the model sees it. It used to be the first 400 characters
/// alone, and Claude read a file cut off mid-list as a truncated one, telling
/// every site with a real llms.txt to fix it. So it gets a longer excerpt, the
/// file's full length, whether the excerpt stops short of it, and every link
/// in it, which are what the file is for.
fn llms_txt(body: &str) -> Value {
    const SHOWN: usize = 4000;
    let chars = body.chars().count();
    let links: Vec<&str> = body
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .filter(|url| !url.is_empty())
        .collect();
    json!({
        "status": 200,
        "chars": chars,
        "excerpt_cut_at": if chars > SHOWN { Some(SHOWN) } else { None },
        "links": links,
        "content": body.chars().take(SHOWN).collect::<String>(),
    })
}

/// What a page says about itself: the tags a crawler reads and the words a
/// person does.
fn read_page(html: &str) -> Value {
    let lower = html.to_ascii_lowercase();
    let mut meta = serde_json::Map::new();
    for tag in tags(html, &lower, "meta") {
        let key = attr(&tag, "name").or_else(|| attr(&tag, "property"));
        if let (Some(key), Some(content)) = (key, attr(&tag, "content")) {
            let key = key.to_ascii_lowercase();
            if matches!(
                key.as_str(),
                "description"
                    | "robots"
                    | "author"
                    | "og:title"
                    | "og:description"
                    | "og:type"
                    | "og:image"
                    | "twitter:card"
            ) {
                meta.insert(key, json!(content));
            }
        }
    }
    let canonical = tags(html, &lower, "link")
        .into_iter()
        .find(|t| attr(t, "rel").is_some_and(|r| r.eq_ignore_ascii_case("canonical")))
        .and_then(|t| attr(&t, "href"));
    let lang = tags(html, &lower, "html")
        .first()
        .and_then(|t| attr(t, "lang"));
    let images = tags(html, &lower, "img");
    let missing_alt = images.iter().filter(|t| attr(t, "alt").is_none()).count();

    let mut structured = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find("application/ld+json") {
        let start = from + at;
        let Some(open) = lower[start..].find('>') else {
            break;
        };
        let body_start = start + open + 1;
        let Some(close) = lower[body_start..].find("</script") else {
            break;
        };
        let body = &html[body_start..body_start + close];
        if let Ok(value) = serde_json::from_str::<Value>(body) {
            collect_types(&value, &mut structured);
        }
        from = body_start + close;
    }
    structured.sort();
    structured.dedup();

    let text = visible_text(html, &lower);
    json!({
        "title": inner(html, &lower, "title").first(),
        "meta": meta,
        "canonical": canonical,
        "lang": lang,
        "h1": inner(html, &lower, "h1"),
        "h2": inner(html, &lower, "h2").into_iter().take(8).collect::<Vec<_>>(),
        "structured_data": structured,
        "images": images.len(),
        "images_without_alt": missing_alt,
        "words": text.split_whitespace().count(),
        "text_excerpt": text.chars().take(EXCERPT).collect::<String>(),
    })
}

/// Every `@type` in a JSON-LD block, however it is nested.
fn collect_types(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            match map.get("@type") {
                Some(Value::String(t)) => out.push(t.clone()),
                Some(Value::Array(ts)) => {
                    out.extend(ts.iter().filter_map(|t| t.as_str().map(String::from)))
                }
                _ => {}
            }
            for v in map.values() {
                collect_types(v, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_types(v, out)),
        _ => {}
    }
}

/// The opening tags named `name`, as written.
fn tags(html: &str, lower: &str, name: &str) -> Vec<String> {
    let needle = format!("<{name}");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find(&needle) {
        let start = from + at;
        let after = lower.as_bytes().get(start + needle.len()).copied();
        // `<meta` but not `<metadata`.
        if !matches!(after, Some(b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) {
            from = start + needle.len();
            continue;
        }
        let end = lower[start..]
            .find('>')
            .map(|e| start + e + 1)
            .unwrap_or(lower.len());
        out.push(html[start..end].to_string());
        from = end;
    }
    out
}

/// The text inside every `<name>…</name>`, tags stripped and whitespace
/// collapsed.
fn inner(html: &str, lower: &str, name: &str) -> Vec<String> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find(&open) {
        let start = from + at;
        let Some(gt) = lower[start..].find('>') else {
            break;
        };
        let body_start = start + gt + 1;
        let Some(end) = lower[body_start..].find(&close) else {
            break;
        };
        let text = strip_tags(&html[body_start..body_start + end]);
        if !text.is_empty() {
            out.push(text);
        }
        from = body_start + end + close.len();
    }
    out
}

fn strip_tags(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    let mut in_tag = false;
    for c in fragment.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode(&out.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn decode(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// The body's words, without scripts, styles or markup.
fn visible_text(html: &str, lower: &str) -> String {
    let start = lower.find("<body").unwrap_or(0);
    let mut out = String::new();
    let mut i = start;
    while i < html.len() {
        let rest = &lower[i..];
        let skip = ["<script", "<style", "<noscript", "<svg"]
            .iter()
            .find(|t| rest.starts_with(**t))
            .map(|t| &t[1..]);
        if let Some(name) = skip {
            let close = format!("</{name}");
            match rest.find(&close) {
                Some(e) => {
                    i += e + close.len();
                    continue;
                }
                None => break,
            }
        }
        let next = rest[1..].find(['<']).map(|n| n + 1).unwrap_or(rest.len());
        out.push_str(&html[i..i + next]);
        out.push(' ');
        i += next;
    }
    strip_tags(&out)
}

/// One attribute's value from an opening tag, quoted or not.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(name) {
        let start = from + at;
        let before = lower.as_bytes().get(start.wrapping_sub(1)).copied();
        let rest = lower[start + name.len()..].trim_start();
        if matches!(before, Some(b' ' | b'\t' | b'\n' | b'\r')) && rest.starts_with('=') {
            let value_at = tag.len() - rest.len() + 1;
            let value = tag[value_at..].trim_start();
            let parsed = match value.chars().next() {
                Some(q @ ('"' | '\'')) => value[1..].split(q).next().map(String::from),
                Some(_) => value
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .map(String::from),
                None => None,
            };
            return parsed.map(|v| decode(&v));
        }
        from = start + name.len();
    }
    None
}

// -------------------------------------------------------------- the service ---

fn endpoint() -> Result<(String, String)> {
    let (url, key) = crate::license::project()
        .context("this build has no subscription service, so the CMO audit has nowhere to run")?;
    Ok((format!("{url}/functions/v1/cmo"), key))
}

async fn post(token: &str, body: Value) -> Result<Value> {
    let (url, key) = endpoint()?;
    let res = reqwest::Client::builder()
        .timeout(AUDIT_TIMEOUT)
        .build()?
        .post(&url)
        .header("apikey", key)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .context("reaching the CMO audit")?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let message = serde_json::from_str::<Refusal>(&text)
            .map(|r| r.error.message)
            .unwrap_or_else(|_| format!("the CMO audit answered {status}: {text}"));
        anyhow::bail!(message);
    }
    serde_json::from_str(&text).context("reading the CMO audit's answer")
}

/// Ask Claude. Spends credits.
pub async fn ask(ga: &Ga, facts: Value) -> Result<Answer> {
    let token = ga.auth().access_token().await?;
    let value = post(&token, json!({ "facts": facts })).await?;
    serde_json::from_value(value).context("reading the CMO audit's answer")
}

/// This month's credits, without spending any: the service answers a balance
/// check without calling Claude.
pub async fn balance(ga: &Ga) -> Result<Credits> {
    let token = ga.auth().access_token().await?;
    let value = post(&token, json!({ "balance": true })).await?;
    serde_json::from_value(value["credits"].clone()).context("reading the credit balance")
}

// ------------------------------------------------------------------- demo ---

/// A synthetic answer in the shape a real one has, for `--demo`.
pub fn demo() -> Answer {
    let fix =
        |pillar: &str, title: &str, why: &str, steps: &[&str], impact: &str, effort: &str| Fix {
            pillar: pillar.into(),
            title: title.into(),
            why: why.into(),
            steps: steps.iter().map(|s| s.to_string()).collect(),
            impact: impact.into(),
            effort: effort.into(),
        };
    let pillar = |key: &str, earned: f64, summary: &str| Pillar {
        key: key.into(),
        earned,
        max: 20.0,
        summary: summary.into(),
    };
    Answer {
        report: Report {
            score: 64,
            max: 100,
            verdict: "Needs work".into(),
            summary: "Contoso Labs gets steady organic traffic, but sign-ups are never marked as \
                      key events, so nothing that works can be told from what does not. Mark \
                      sign_up first; then give the pricing page a description and an FAQ that AI \
                      assistants can quote."
                .into(),
            pillars: vec![
                pillar("measurement", 11.0, "Sign-ups arrive but are not key events, and two streams double-count page views."),
                pillar("crawlability", 17.0, "robots.txt and the sitemap are in order; /docs/legacy returns 404 from three internal links."),
                pillar("clarity", 13.5, "The home page says what Contoso does, but /pricing has no meta description and two H1s."),
                pillar("ai_visibility", 8.0, "No llms.txt and no Organization or FAQ structured data, so assistants have little to cite."),
                pillar("growth", 14.5, "Organic search brings 58% of sessions; paid social engages at half the site's rate."),
            ],
            fixes: vec![
                fix("measurement", "Mark sign_up as a key event", "1,240 sign_up events arrived this month and none count as an outcome, so no channel or page is credited with a sign-up.", &["Run `craft audit --fix` to mark sign_up", "Check the next day's report shows key events by channel"], "high", "minutes"),
                fix("ai_visibility", "Publish llms.txt and Organization data", "AI assistants answer questions about Contoso from third-party pages because the site gives them nothing structured to cite.", &["Add /llms.txt listing the product, pricing and docs pages with one line each", "Add Organization JSON-LD with name, logo, sameAs links to the home page head"], "high", "hours"),
                fix("clarity", "Give /pricing one H1 and a description", "/pricing is the third landing page and has two H1s and no meta description, so search shows an arbitrary snippet.", &["Keep a single H1: 'Contoso pricing'", "Add a 150-character meta description naming the plans and the free tier"], "medium", "minutes"),
                fix("ai_visibility", "Add an FAQ to /pricing", "Pricing questions are what people ask assistants, and a marked-up FAQ is what they quote.", &["Write five questions buyers ask, with two-sentence answers", "Mark them up as FAQPage JSON-LD"], "medium", "hours"),
                fix("growth", "Move paid social budget to search", "Paid social engages at 31% against 62% site-wide and drove no sign-ups in the period.", &["Cut the paid social campaign by half for two weeks", "Compare sign-ups per session by channel with `craft report`"], "medium", "days"),
                fix("crawlability", "Fix the links to /docs/legacy", "Three internal links return 404, which wastes crawl budget and loses visitors.", &["Redirect /docs/legacy to /docs", "Update the three links in the footer and the changelog"], "low", "minutes"),
            ],
        },
        model: "claude-sonnet-5-5".into(),
        cost_credits: 0.0,
        credits: Credits {
            allowance: 150.0,
            spent: 28.4,
            remaining: 121.6,
        },
    }
}

// --------------------------------------------------------------------- TUI ---

/// Over ssh, or with no clipboard to reach, the copy went out as OSC 52 and
/// nothing can say whether the terminal took it.
const NOT_COPIED: &str = "sent to the terminal's clipboard — if paste is empty, it ignores OSC 52";

/// What the screen shows.
pub struct View {
    pub site: String,
    /// The property's name, as the dashboard shows it.
    pub title: String,
    /// The saved properties, for the site list, and which of them this is.
    pub sites: Vec<Site>,
    pub position: usize,
    /// When this audit was made, Unix seconds; `None` for the demo.
    pub at: Option<u64>,
    pub days: u32,
    pub answer: Answer,
    pub agent: String,
    pub demo: bool,
    /// The GA4 property id, for saving a palette chosen here.
    pub property: String,
    /// Something to say as the screen opens, such as why Tab did not move.
    pub notice: Option<String>,
    /// Opened from the dashboard with `a`: `q` goes back there, and says so.
    pub back: bool,
    /// Opened as the CMO home, bare `craft`: what moved, and when it is
    /// checked again. `None` everywhere else.
    pub home: Option<Home>,
}

/// What the CMO home adds to the audit: the watch beside the fixes, checked
/// again on a timer while the screen is up.
#[derive(Clone, Debug)]
pub struct Home {
    pub moved: Option<crate::watch::Moved>,
    /// When the screen hands back for the next watch pass.
    pub due: std::time::Instant,
    /// Where alerts and new audits are posted, if Slack is installed.
    pub slack: Option<String>,
    /// A sample audit on screen in place of one of the person's own, and why.
    pub sample: Option<String>,
    /// The account's CMO audit credits, as of the last time they were read.
    pub credits: Option<Credits>,
}

/// What the person asked for when they left the screen.
pub enum Exit {
    Quit,
    Rerun,
    /// The CMO home's timer ran out: check what moved, then show again.
    Tick,
    /// A key only the CMO home answers: `u` subscribe, `n` a new site, `d`
    /// the dashboard.
    Home(char),
    /// `d` on a site in the CMO home's site list: delete it, in GA4 too.
    Remove(usize),
    /// A site chosen from the list, by its place in `View::sites`.
    Pick(usize),
}

/// One saved property as the site list shows it.
#[derive(Clone, Debug)]
pub struct Site {
    pub title: String,
    /// The last audit's score and when it was made, if there is one.
    pub last: Option<(u32, u64)>,
}

/// An audit kept on disk, so opening the site again shows it without spending
/// credits. `r` replaces it.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Saved {
    pub at: u64,
    pub title: String,
    pub site: String,
    pub days: u32,
    pub answer: Answer,
}

fn saved_path(property: &str) -> Option<std::path::PathBuf> {
    // Only digits reach a file name: a property id is a number, and anything
    // else is not one to be writing paths from.
    if property.is_empty() || !property.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(
        crate::config::home()
            .ok()?
            .join("cmo")
            .join(format!("{property}.json")),
    )
}

/// The last audit of a property, if one was kept.
pub fn saved(property: &str) -> Option<Saved> {
    let text = std::fs::read_to_string(saved_path(property)?).ok()?;
    serde_json::from_str(&text).ok()
}

/// Keep an audit for next time. A failure to write costs only the shortcut.
pub fn keep(property: &str, saved: &Saved) {
    let Some(path) = saved_path(property) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(saved) {
        let _ = std::fs::write(path, text);
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "just now", "5 minutes ago", "3 days ago".
pub fn ago(at: u64) -> String {
    let secs = now().saturating_sub(at);
    let (n, unit) = match secs {
        0..=59 => return "just now".into(),
        60..=3599 => (secs / 60, "minute"),
        3600..=86_399 => (secs / 3600, "hour"),
        _ => (secs / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

pub fn interactive() -> bool {
    std::io::stdout().is_terminal() && std::io::stdin().is_terminal()
}

/// Draw the report until the person leaves it.
/// The terminal is the caller's: it stays open between sites, so Tab to one
/// not yet audited shows its progress here instead of dropping to the shell.
pub fn show(terminal: &mut ratatui::DefaultTerminal, view: &mut View) -> Result<Exit> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind};

    let mut list = ListState::default().with_selected(Some(0));
    let mut toast: Option<(String, std::time::Instant)> = view
        .notice
        .take()
        .map(|message| (message, std::time::Instant::now()));
    let fixes = view.answer.report.fixes.len();
    // The site list, when it is open: which row is picked.
    let mut picker: Option<ListState> = None;
    // The pillars box, when it is open.
    let mut pillars = false;

    let exit = loop {
        if toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(3))
        {
            toast = None;
        }
        terminal.draw(|frame| {
            draw(frame, view, &mut list, toast.as_ref().map(|t| t.0.as_str()));
            if pillars {
                draw_pillars(frame, view);
            }
            if let Some(state) = picker.as_mut() {
                draw_sites(frame, view, state);
            }
        })?;

        if picker.is_none()
            && !pillars
            && view
                .home
                .as_ref()
                .is_some_and(|home| std::time::Instant::now() >= home.due)
        {
            break Exit::Tick;
        }
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if pillars {
            pillars = false;
            continue;
        }
        if let Some(state) = picker.as_mut() {
            let n = view.sites.len();
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('s') => picker = None,
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                    state.select(state.selected().map(|i| (i + 1) % n));
                }
                KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                    state.select(state.selected().map(|i| (i + n - 1) % n));
                }
                KeyCode::Enter => match state.selected() {
                    Some(i) if i != view.position => break Exit::Pick(i),
                    _ => picker = None,
                },
                KeyCode::Char('d') if view.home.is_some() => {
                    if let Some(i) = state.selected() {
                        break Exit::Remove(i);
                    }
                }
                _ => {}
            }
            continue;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break Exit::Quit,
            KeyCode::Char('p') => pillars = true,
            KeyCode::Down | KeyCode::Char('j') if fixes > 0 => {
                let next = list.selected().map(|i| (i + 1) % fixes).unwrap_or(0);
                list.select(Some(next));
            }
            KeyCode::Up | KeyCode::Char('k') if fixes > 0 => {
                let prev = list
                    .selected()
                    .map(|i| (i + fixes - 1) % fixes)
                    .unwrap_or(0);
                list.select(Some(prev));
            }
            KeyCode::Char('c') => {
                if let Some(fix) = list
                    .selected()
                    .and_then(|i| view.answer.report.fixes.get(i))
                {
                    let copied =
                        crate::ui::to_clipboard(&fix_prompt(&view.agent, &view.site, &[fix]));
                    toast = Some((
                        if copied {
                            format!("fix prompt for {} copied", agent_label(&view.agent))
                        } else {
                            NOT_COPIED.to_string()
                        },
                        std::time::Instant::now(),
                    ));
                }
            }
            KeyCode::Char('a') => {
                let all: Vec<&Fix> = view.answer.report.fixes.iter().collect();
                let copied = crate::ui::to_clipboard(&fix_prompt(&view.agent, &view.site, &all));
                toast = Some((
                    if copied {
                        format!(
                            "all {} fixes copied for {}",
                            all.len(),
                            agent_label(&view.agent)
                        )
                    } else {
                        NOT_COPIED.to_string()
                    },
                    std::time::Instant::now(),
                ));
            }
            KeyCode::Char('g') => {
                view.agent = next_agent(&view.agent).to_string();
                if let Ok(mut cfg) = crate::config::Config::load() {
                    cfg.agent = Some(view.agent.clone());
                    let _ = cfg.save();
                }
            }
            KeyCode::Char(c @ ('u' | 'n' | 'd'))
                if view.home.is_some() && !view.property.is_empty() =>
            {
                break Exit::Home(c)
            }
            KeyCode::Char('r')
                if !view.demo
                    || (!view.property.is_empty()
                        && view.home.as_ref().is_some_and(|h| h.sample.is_some())) =>
            {
                break Exit::Rerun
            }
            KeyCode::Char('s') | KeyCode::Tab if view.sites.len() > 1 || view.home.is_some() => {
                picker = Some(ListState::default().with_selected(Some(view.position)));
            }
            // The dashboard's palette key, saved the same way: on the
            // property when it is a saved one, so the dashboard opens in it.
            KeyCode::Char('t') => {
                let name = theme::cycle();
                if let Ok(mut cfg) = crate::config::Config::load() {
                    match cfg.properties.iter_mut().find(|p| p.id == view.property) {
                        Some(p) => p.theme = Some(name.to_string()),
                        None => cfg.theme = Some(name.to_string()),
                    }
                    let _ = cfg.save();
                }
            }
            _ => {}
        }
    };

    Ok(exit)
}

/// The site list over the audit: every saved property, its last score and
/// when, or that it has not been audited and what one costs.
fn draw_sites(frame: &mut Frame, view: &View, state: &mut ListState) {
    let title = if view.home.is_some() {
        "SITES · d deletes one, here and in GA4"
    } else {
        "SITES"
    };
    draw_site_list(frame, &view.sites, view.position, title, state);
}

fn draw_site_list(
    frame: &mut Frame,
    sites: &[Site],
    position: usize,
    heading: &str,
    state: &mut ListState,
) {
    let area = frame.area();
    let width = 72.min(area.width);
    let height = (sites.len() as u16 + 4)
        .min(area.height)
        .max(5.min(area.height));
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(ratatui::widgets::Clear, rect);
    let name_cells = (width as usize).saturating_sub(36).max(12);
    let items: Vec<ListItem> = sites
        .iter()
        .enumerate()
        .map(|(i, site)| {
            let mut name: String = site.title.to_uppercase().chars().take(name_cells).collect();
            while name.chars().count() < name_cells {
                name.push(' ');
            }
            let mut spans = vec![Span::styled(
                name,
                Style::default()
                    .fg(if i == position {
                        theme::accent()
                    } else {
                        ore::diamond()
                    })
                    .add_modifier(Modifier::BOLD),
            )];
            match site.last {
                Some((score, at)) => {
                    spans.push(Span::styled(
                        format!(" {score:>3}"),
                        Style::default()
                            .fg(score_color(score as f64, 100.0))
                            .add_modifier(Modifier::BOLD),
                    ));
                    spans.push(Span::styled(
                        format!(" / 100 · {}", ago(at)),
                        Style::default().fg(ore::stone()),
                    ));
                }
                None => spans.push(Span::styled(
                    "   — not audited yet",
                    Style::default().fg(ore::stone()),
                )),
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let title = format!("{heading} · {}", sites.len());
    let list = List::new(items)
        .block(
            crate::ui::framed(&title, "", theme::accent())
                .style(Style::default().bg(theme::bg_lift()))
                .title_bottom(Line::from(vec![
                    Span::styled(
                        " [↑↓]",
                        Style::default()
                            .fg(ore::gold())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("choose ", Style::default().fg(ore::stone())),
                    Span::styled(
                        "[enter]",
                        Style::default()
                            .fg(ore::gold())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("open ", Style::default().fg(ore::stone())),
                    Span::styled(
                        "[esc]",
                        Style::default()
                            .fg(ore::gold())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("back ", Style::default().fg(ore::stone())),
                ]))
                .padding(ratatui::widgets::Padding::new(1, 1, 1, 0)),
        )
        .highlight_style(
            Style::default()
                .bg(theme::bg())
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");
    frame.render_stateful_widget(list, rect, state);
}

/// Before any audit: the saved sites, to choose which one. `None` is Esc —
/// nothing audited, nothing spent.
/// The consent question, asked on the screen rather than at a prompt: the
/// dashboard's `a` reaches the audit without ever leaving the terminal UI.
/// `y` sends; anything else does not.
pub fn ask_consent(terminal: &mut ratatui::DefaultTerminal) -> Result<bool> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind};

    let key = Style::default()
        .fg(ore::gold())
        .add_modifier(Modifier::BOLD);
    let plain = Style::default().fg(theme::fg());
    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  The CMO audit asks Claude to score your site.",
            Style::default()
                .fg(theme::fg())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "  It sends a summary of this property's Google Analytics numbers",
            plain,
        )),
        Line::from(Span::styled(
            "  (totals and counts by page, channel, source and device, never",
            plain,
        )),
        Line::from(Span::styled(
            "  individual visitors) and the text of a few public pages, through",
            plain,
        )),
        Line::from(Span::styled(
            "  anacraft's service to Anthropic. None of it is kept.",
            plain,
        )),
        Line::from(""),
        Line::from(Span::styled(
            "  Details: anacraft.dev/privacy.html#cmo",
            Style::default().fg(ore::stone()),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  [y]", key),
            Span::styled("send it to Claude   ", plain),
            Span::styled("[n]", key),
            Span::styled("not now", plain),
        ]),
    ];
    loop {
        terminal.draw(|frame| {
            let area = frame.area();
            frame.render_widget(
                Block::default().style(Style::default().bg(theme::ink()).fg(theme::fg())),
                area,
            );
            let width = 72.min(area.width.saturating_sub(2));
            let height = (lines.len() as u16 + 3).min(area.height);
            let rect = Rect {
                x: area.x + area.width.saturating_sub(width) / 2,
                y: area.y + area.height.saturating_sub(height) / 2,
                width,
                height,
            };
            frame.render_widget(
                Paragraph::new(lines.clone()).block(crate::ui::framed(
                    "SEND TO CLAUDE? · CMO AUDIT",
                    "",
                    ore::gold(),
                )),
                rect,
            );
        })?;
        if let Event::Key(press) = event::read()? {
            if press.kind == KeyEventKind::Press {
                return Ok(matches!(
                    press.code,
                    KeyCode::Char('y') | KeyCode::Char('Y')
                ));
            }
        }
    }
}

pub fn choose_site(sites: &[Site], start: usize) -> Result<Option<usize>> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind};

    let mut terminal = ratatui::init();
    let mut state = ListState::default().with_selected(Some(start));
    let n = sites.len();
    let chosen = loop {
        let drawn = terminal.draw(|frame| {
            frame.render_widget(
                Block::default().style(Style::default().bg(theme::ink()).fg(theme::fg())),
                frame.area(),
            );
            draw_site_list(
                frame,
                sites,
                usize::MAX,
                "WHICH SITE? · CMO AUDIT",
                &mut state,
            );
        });
        if let Err(e) = drawn {
            ratatui::restore();
            return Err(e.into());
        }
        let key = match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => key,
            Ok(_) => continue,
            Err(e) => {
                ratatui::restore();
                return Err(e.into());
            }
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => break None,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                state.select(state.selected().map(|i| (i + 1) % n));
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                state.select(state.selected().map(|i| (i + n - 1) % n));
            }
            KeyCode::Enter => break state.selected(),
            _ => {}
        }
    };
    ratatui::restore();
    Ok(chosen)
}

/// One frame of an audit under way: its steps, ticked off as they finish,
/// over the audit being left — or over the bare ground when there is none
/// yet. Waits up to `wait` for a key and says whether it was Esc or q: leave
/// this site alone.
pub fn loading(
    terminal: &mut ratatui::DefaultTerminal,
    behind: Option<&View>,
    title: &str,
    progress: &Progress,
    started: std::time::Instant,
    wait: Duration,
) -> Result<bool> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind};

    let elapsed = started.elapsed().as_secs_f64();
    terminal.draw(|frame| draw_loading(frame, behind, title, progress, elapsed))?;

    if !event::poll(wait)? {
        return Ok(false);
    }
    Ok(matches!(
        event::read()?,
        Event::Key(key) if key.kind == KeyEventKind::Press
            && matches!(key.code, KeyCode::Esc | KeyCode::Char('q'))
    ))
}

fn draw_loading(
    frame: &mut Frame,
    behind: Option<&View>,
    title: &str,
    progress: &Progress,
    elapsed: f64,
) {
    match behind {
        Some(view) => {
            let mut list = ListState::default().with_selected(Some(0));
            draw(frame, view, &mut list, None);
        }
        None => frame.render_widget(
            Block::default().style(Style::default().bg(theme::ink()).fg(theme::fg())),
            frame.area(),
        ),
    }

    let (at, steps) = progress.lines();
    let area = frame.area();
    let width = 76.min(area.width);
    let height = (steps.len() as u16 + 6).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(ratatui::widgets::Clear, rect);

    let spin = glyph::SPINNER[((elapsed * 12.0) as usize) % glyph::SPINNER.len()];
    let mut lines: Vec<Line> = steps
        .into_iter()
        .enumerate()
        .map(|(i, (label, took))| {
            let (mark, mark_style, text_style) = if i < at {
                (
                    "✓".to_string(),
                    Style::default()
                        .fg(ore::emerald())
                        .add_modifier(Modifier::BOLD),
                    Style::default().fg(theme::fg()),
                )
            } else if i == at {
                (
                    spin.to_string(),
                    Style::default()
                        .fg(theme::bright())
                        .add_modifier(Modifier::BOLD),
                    Style::default()
                        .fg(ore::diamond())
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                (
                    "·".to_string(),
                    Style::default().fg(ore::netherite()),
                    Style::default().fg(ore::stone()),
                )
            };
            let mut spans = vec![
                Span::styled(format!("{mark} "), mark_style),
                Span::styled(label, text_style),
            ];
            if let Some(took) = took {
                spans.push(Span::styled(
                    format!("  {took:.1}s"),
                    Style::default().fg(ore::stone()),
                ));
            }
            Line::from(spans)
        })
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            format!("{:.0}s", elapsed.floor()),
            Style::default().fg(ore::xp()).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " · about a minute in all · ",
            Style::default().fg(ore::stone()),
        ),
        Span::styled(
            "[esc]",
            Style::default()
                .fg(ore::gold())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if behind.is_some() {
                "stay on this site"
            } else {
                "stop"
            },
            Style::default().fg(ore::stone()),
        ),
    ]));
    frame.render_widget(
        Paragraph::new(lines).block(
            crate::ui::framed(
                &format!("AUDITING {}", title.to_uppercase()),
                "",
                theme::accent(),
            )
            .style(Style::default().bg(theme::bg_lift()))
            .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
        ),
        rect,
    );
}

fn score_color(score: f64, max: f64) -> Color {
    let frac = if max > 0.0 { score / max } else { 0.0 };
    if frac >= 0.8 {
        ore::emerald()
    } else if frac >= 0.6 {
        ore::gold()
    } else {
        ore::redstone()
    }
}

fn impact_color(impact: &str) -> Color {
    match impact {
        "high" => ore::redstone(),
        "medium" => ore::gold(),
        _ => ore::stone(),
    }
}

fn draw(frame: &mut Frame, view: &View, list: &mut ListState, toast: Option<&str>) {
    use crate::ui::framed;
    let area = frame.area();
    // The dashboard's ground, gutters and frames, so the audit reads as one
    // more screen of the same tool rather than a different program.
    frame.render_widget(
        Block::default().style(Style::default().bg(theme::ink()).fg(theme::fg())),
        area,
    );

    let narrow = area.width < 100;
    // The home's watch panel: one row an alert, two when a channel is behind
    // it, and a single line saying all is normal when nothing moved.
    let moved_rows = view.home.as_ref().map(|home| match &home.moved {
        Some(moved) if !moved.quiet() => {
            let rows: usize = moved
                .lines
                .iter()
                .map(|l| 1 + l.detail.is_some() as usize)
                .sum::<usize>()
                + moved.dark as usize;
            rows.clamp(1, 6) as u16 + 2
        }
        _ => 3,
    });
    let [head, top, watch, bottom, foot] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(14),
        Constraint::Length(moved_rows.unwrap_or(0)),
        Constraint::Min(8),
        Constraint::Length(3),
    ])
    .margin(if narrow { 0 } else { 1 })
    .spacing(if moved_rows.is_some() { 0 } else { 1 })
    .areas(area);
    if let Some(home) = &view.home {
        draw_moved(frame, watch, home);
    }

    let report = &view.answer.report;
    // The account's balance when the CMO home has it: credits are spent by
    // the person, not the site, so every site shows the same number.
    let credits = view
        .home
        .as_ref()
        .and_then(|h| h.credits.as_ref())
        .unwrap_or(&view.answer.credits);
    let host = view
        .site
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let mut header = vec![
        Span::styled(
            format!(" {} ANACRAFT ", glyph::PICKAXE),
            Style::default()
                .fg(ore::grass())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if view.home.is_some() {
                "CMO · "
            } else {
                "CMO AUDIT · "
            },
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{} ", view.title.to_uppercase()),
            Style::default()
                .fg(ore::diamond())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("· {host} · last {} days ", view.days),
            Style::default().fg(ore::stone()),
        ),
    ];
    if let Some(at) = view.at {
        header.push(Span::styled(
            format!("· audited {} ", ago(at)),
            Style::default().fg(ore::stone()),
        ));
    }
    if let Some(why) = view.home.as_ref().and_then(|h| h.sample.as_deref()) {
        header.push(Span::styled(
            format!("· sample audit: {why}"),
            Style::default()
                .fg(ore::gold())
                .add_modifier(Modifier::BOLD),
        ));
    } else if view.demo {
        header.push(Span::styled(
            "· synthetic demo",
            Style::default()
                .fg(ore::gold())
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        header.push(Span::styled(
            format!(
                "· {:.0} of {:.0} credits left this month",
                credits.remaining.floor(),
                credits.allowance
            ),
            Style::default().fg(ore::xp()).add_modifier(Modifier::BOLD),
        ));
    }
    // The numbers are one key away: the dashboard's graph, map and lists.
    if view.home.is_some() && !view.property.is_empty() {
        header.push(Span::styled(
            "  [d]",
            Style::default()
                .fg(ore::gold())
                .add_modifier(Modifier::BOLD),
        ));
        header.push(Span::styled(
            "dashboard: map · pages · countries",
            Style::default().fg(theme::accent()),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(header)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ore::netherite()))
                .style(Style::default().bg(theme::bg_lift())),
        ),
        head,
    );

    // --- the score and the pillars -----------------------------------------
    let panel = framed(&format!("SITE SCORE · {MODEL_LABEL}"), "", ore::diamond());
    let inner = panel.inner(top);
    frame.render_widget(panel, top);

    let [ring_area, words_area] =
        Layout::horizontal([Constraint::Length(31), Constraint::Min(30)]).areas(inner);

    draw_wall(frame, ring_area, report.score as f64, report.max as f64);

    let color = score_color(report.score as f64, report.max as f64);
    let words = Text::from(vec![
        Line::from(vec![
            Span::styled(
                "Audit score  ",
                Style::default()
                    .fg(theme::fg())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {} ", report.verdict),
                Style::default()
                    .fg(theme::ink())
                    .bg(color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            report.summary.clone(),
            Style::default().fg(ore::stone()),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "[p]",
                Style::default()
                    .fg(ore::gold())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" the {} pillars behind the score", report.pillars.len()),
                Style::default().fg(theme::accent()),
            ),
        ]),
    ]);
    frame.render_widget(
        Paragraph::new(words).wrap(Wrap { trim: true }),
        pad(words_area, 1, 0),
    );

    // --- the fixes ---------------------------------------------------------
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
            .spacing(1)
            .areas(bottom);

    let items: Vec<ListItem> = report
        .fixes
        .iter()
        .map(|f| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{} {:<6} ", glyph::GEM, f.impact.to_uppercase()),
                    Style::default().fg(impact_color(&f.impact)),
                ),
                Span::styled(f.title.clone(), Style::default().fg(theme::fg())),
            ]))
        })
        .collect();
    let fixes = List::new(items)
        .block(framed(
            &format!("RECOMMENDED FIXES · {}", report.fixes.len()),
            "",
            ore::gold(),
        ))
        .highlight_style(
            Style::default()
                .bg(theme::bg_lift())
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");
    frame.render_stateful_widget(fixes, left, list);

    let detail = match list.selected().and_then(|i| report.fixes.get(i)) {
        Some(f) => {
            let mut lines = vec![
                Line::from(Span::styled(
                    f.title.clone(),
                    Style::default()
                        .fg(ore::diamond())
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!(
                        "{}  ·  {} impact  ·  takes {}",
                        pillar_label(&f.pillar),
                        f.impact,
                        f.effort
                    ),
                    Style::default().fg(ore::stone()),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    f.why.clone(),
                    Style::default().fg(theme::fg()),
                )),
                Line::from(""),
            ];
            for (i, step) in f.steps.iter().enumerate() {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{}. ", i + 1),
                        Style::default()
                            .fg(ore::gold())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(step.clone(), Style::default().fg(theme::fg())),
                ]));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(
                    "c copies this fix as a prompt for {} · g changes the agent",
                    agent_label(&view.agent)
                ),
                Style::default().fg(ore::stone()),
            )));
            Text::from(lines)
        }
        None => Text::from("No fixes — nothing to do."),
    };
    frame.render_widget(
        Paragraph::new(detail).wrap(Wrap { trim: false }).block(
            framed("THE FIX", "", ore::emerald()).padding(ratatui::widgets::Padding::horizontal(1)),
        ),
        right,
    );

    // --- keys: the dashboard's hotbar ---------------------------------------
    let wall = || Span::styled(" │ ", Style::default().fg(ore::netherite()));
    let slot = |k: &str, label: &str| -> Vec<Span<'static>> {
        vec![
            wall(),
            Span::styled(
                format!("[{k}]"),
                Style::default()
                    .fg(ore::gold())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(label.to_string(), Style::default().fg(ore::stone())),
        ]
    };
    let item = |text: String| {
        Span::styled(
            text,
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        )
    };
    let mut spans = vec![Span::raw(" ")];
    spans.extend(slot("q", if view.back { "dashboard" } else { "quit" }));
    spans.extend(slot("↑↓", "fix"));
    spans.extend(slot("c", "copy"));
    spans.extend(slot("a", "copy all"));
    if view.sites.len() > 1 || (view.home.is_some() && !view.property.is_empty()) {
        spans.extend(slot("s", &format!("sites · {}", view.sites.len())));
    }
    match view.home.as_ref().and_then(|h| h.sample.as_ref()) {
        Some(_) if !view.property.is_empty() => spans.extend(slot("r", "audit my site")),
        Some(_) => {}
        None if !view.demo => spans.extend(slot("r", "re-audit")),
        None => {}
    }
    if view.home.is_some() && !view.property.is_empty() {
        spans.extend(slot("n", "new site"));
    }
    if let Some(home) = &view.home {
        spans.extend(slot(
            "slack",
            &match &home.slack {
                Some(to) => format!(" → {to}"),
                None => " off · craft slack --install".into(),
            },
        ));
    }
    spans.extend(slot("g", ""));
    spans.push(item(agent_label(&view.agent).to_string()));
    spans.extend(slot("t", ""));
    spans.push(item(theme::palette().name.to_string()));
    if let Some(message) = toast {
        spans.push(wall());
        spans.push(Span::styled(
            format!("✓ {message}"),
            Style::default()
                .fg(ore::emerald())
                .add_modifier(Modifier::BOLD),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ore::netherite()))
                .style(Style::default().bg(theme::bg_lift())),
        ),
        foot,
    );
}

/// The five pillars, for the `p` box: each one's bar, points, open fixes,
/// and Claude's line on it.
fn pillar_lines(report: &Report) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = vec![Line::from(vec![Span::styled(
        format!(
            "{:<14} {:<22} {:>9}  {}",
            "Pillar", "Points earned", "Score", "Open fixes"
        ),
        Style::default().fg(ore::stone()),
    )])];
    let bar_cells = 22usize;
    for p in &report.pillars {
        let frac = if p.max > 0.0 { p.earned / p.max } else { 0.0 };
        let filled = ((frac * bar_cells as f64).round() as usize).min(bar_cells);
        let open = report.fixes.iter().filter(|f| f.pillar == p.key).count();
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:<14} ", pillar_label(&p.key)),
                Style::default()
                    .fg(theme::fg())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                glyph::FULL.to_string().repeat(filled),
                Style::default().fg(score_color(p.earned, p.max)),
            ),
            Span::styled(
                glyph::EMPTY.to_string().repeat(bar_cells - filled),
                Style::default().fg(ore::netherite()),
            ),
            Span::styled(
                format!(" {:>9}", format!("{} / {}", trim(p.earned), trim(p.max))),
                Style::default().fg(theme::fg()),
            ),
            Span::styled(
                format!(
                    "  {}",
                    match open {
                        0 => "—".to_string(),
                        1 => "1 fix".to_string(),
                        n => format!("{n} fixes"),
                    }
                ),
                Style::default().fg(ore::stone()),
            ),
        ]));
        lines.push(Line::from(Span::styled(
            format!("{:<15}{}", "", p.summary),
            Style::default().fg(ore::stone()),
        )));
    }
    lines
}

/// The `p` box over the audit.
fn draw_pillars(frame: &mut Frame, view: &View) {
    let lines = pillar_lines(&view.answer.report);
    let area = frame.area();
    let width = 110.min(area.width);
    let height = (lines.len() as u16 + 6).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(ratatui::widgets::Clear, rect);
    let mut lines = lines;
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "any key closes",
        Style::default().fg(ore::stone()),
    )));
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            crate::ui::framed(
                &format!(
                    "PILLARS · {} of {}",
                    view.answer.report.score, view.answer.report.max
                ),
                "",
                ore::diamond(),
            )
            .style(Style::default().bg(theme::bg_lift()))
            .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
        ),
        rect,
    );
}

/// What moved since the site's own normal, for the CMO home: the watch's
/// alerts on the most recent complete day, and when they are checked next.
fn draw_moved(frame: &mut Frame, area: Rect, home: &Home) {
    let next = home
        .due
        .saturating_duration_since(std::time::Instant::now())
        .as_secs()
        .div_ceil(60);
    let mut title = "WHAT MOVED".to_string();
    let mut lines: Vec<Line> = Vec::new();
    match &home.moved {
        None => lines.push(Line::from(Span::styled(
            "Checking the numbers against their normal…",
            Style::default().fg(ore::stone()),
        ))),
        Some(moved) => {
            if let Some(date) = &moved.date {
                title = format!(
                    "WHAT MOVED · {date} against a {}-day normal",
                    moved.baseline_days
                );
            }
            if moved.dark {
                lines.push(Line::from(Span::styled(
                    format!(
                        "· Nothing recorded in {} days: check the tag is on the site, or that this is the property it reports to",
                        moved.baseline_days
                    ),
                    Style::default()
                        .fg(ore::redstone())
                        .add_modifier(Modifier::BOLD),
                )));
            }
            for line in &moved.lines {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{} ", line.mark),
                        Style::default().fg(line.color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(line.headline.clone(), Style::default().fg(theme::fg())),
                ]));
                if let Some(detail) = &line.detail {
                    lines.push(Line::from(Span::styled(
                        format!("  {detail}"),
                        Style::default().fg(ore::stone()),
                    )));
                }
            }
            if moved.quiet() {
                lines.push(Line::from(Span::styled(
                    format!("{} Everything is within its normal range", glyph::GEM),
                    Style::default().fg(ore::emerald()),
                )));
            }
        }
    }
    let mut caption = format!("checks again in {next} min");
    if let Some(posted) = home.moved.as_ref().and_then(|m| m.posted.as_deref()) {
        caption = format!("{posted} · {caption}");
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            crate::ui::framed(&title, "", ore::redstone())
                .title_bottom(
                    Line::from(Span::styled(
                        format!(" {caption} "),
                        Style::default().fg(ore::stone()),
                    ))
                    .right_aligned(),
                )
                .padding(ratatui::widgets::Padding::horizontal(1)),
        ),
        area,
    );
}

/// A new audit as a Slack message: the score, the verdict, the summary and
/// the three fixes worth doing first.
pub fn as_slack(saved: &Saved) -> Value {
    let report = &saved.answer.report;
    let heading = format!(
        "⛏ {} · CMO audit {} / {} · {}",
        saved.title, report.score, report.max, report.verdict
    );
    let mut body = vec![json!({
        "type": "section",
        "text": { "type": "mrkdwn", "text": report.summary },
    })];
    for (i, fix) in report.fixes.iter().take(3).enumerate() {
        body.push(json!({
            "type": "section",
            "text": { "type": "mrkdwn", "text": format!(
                "*{}. {}* · {} impact, takes {}\n{}",
                i + 1, fix.title, fix.impact, fix.effort, fix.why
            )},
        }));
    }
    body.push(json!({
        "type": "context",
        "elements": [{ "type": "mrkdwn", "text": format!(
            "{} · {} more in `craft`",
            saved.site,
            report.fixes.len().saturating_sub(3)
        )}],
    }));
    let color = if report.score >= 80 {
        "#2eb67d"
    } else if report.score >= 60 {
        "#ecb22e"
    } else {
        "#e01e5a"
    };
    json!({
        "text": heading,
        "blocks": [{
            "type": "header",
            "text": { "type": "plain_text", "text": heading.chars().take(150).collect::<String>() },
        }],
        "attachments": [{ "color": color, "blocks": body }],
        "unfurl_links": false,
        "unfurl_media": false,
    })
}

/// The score as a wall of a hundred bricks, one a point, laid from the bottom
/// row up and left to right, with the number under it. Each band of twenty
/// is its own colour, red at the foot to green at the top, so how high the
/// wall got says how good the score is before the number does. The bricks are
/// seven-eighths blocks so a line of mortar shows between the rows, and a
/// space between each brick does the same across them.
fn draw_wall(frame: &mut Frame, area: Rect, score: f64, max: f64) {
    let lit = if max > 0.0 {
        ((score / max).clamp(0.0, 1.0) * 100.0).round() as usize
    } else {
        0
    };
    let color = score_color(score, max);
    let band = |row: usize| match row / 2 {
        0 => ore::redstone(),
        1 => ore::copper(),
        2 => ore::gold(),
        3 => ore::grass(),
        _ => ore::emerald(),
    };
    let mut lines: Vec<Line> = (0..10)
        .rev()
        .map(|row| {
            let spans: Vec<Span> = (0..10)
                .flat_map(|col| {
                    let brick = row * 10 + col;
                    let fill = if brick < lit {
                        band(row)
                    } else {
                        ore::netherite()
                    };
                    [
                        Span::styled(glyph::BRICK.to_string(), Style::default().fg(fill)),
                        Span::raw(if col < 9 { " " } else { "" }),
                    ]
                })
                .collect();
            Line::from(spans)
        })
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            format!("{}", score.round() as i64),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" of {}", max.round() as i64),
            Style::default().fg(ore::stone()),
        ),
    ]));
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn pad(area: Rect, x: u16, y: u16) -> Rect {
    Rect {
        x: area.x + x,
        y: area.y + y,
        width: area.width.saturating_sub(2 * x),
        height: area.height.saturating_sub(2 * y),
    }
}

/// `16.5`, `20`, never `20.0`.
fn trim(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

// ----------------------------------------------------------------- capture ---

/// The audit page's picture of this screen: the demo audit drawn once per
/// palette, as the dashboard's captures are, so the page can show whichever
/// palette the visitor picked. Used by `make capture`.
/// The CMO audit screen, or with `home` the screen bare `craft` opens: the
/// same audit with What moved under the score, for the home page.
pub fn capture(home: bool) -> Result<String> {
    use ratatui::{backend::TestBackend, Terminal};

    let sites = ["Contoso Labs", "Contoso Docs", "Contoso Shop"]
        .iter()
        .map(|title| Site {
            title: title.to_string(),
            last: None,
        })
        .collect();
    let view = View {
        site: "https://contoso.example".into(),
        title: "Contoso Labs (demo)".into(),
        sites,
        position: 0,
        at: None,
        days: 28,
        answer: demo(),
        agent: "claude".into(),
        demo: true,
        property: String::new(),
        notice: None,
        back: false,
        home: home.then(|| Home {
            moved: Some(crate::watch::demo_moved()),
            due: std::time::Instant::now() + Duration::from_secs(30 * 60),
            slack: Some("#marketing".into()),
            sample: None,
            credits: None,
        }),
    };
    let rows = if home { 48 } else { 40 };

    let mut out = String::from("<div class=\"plate\">");
    for palette in theme::THEMES.iter() {
        if !theme::select(palette.name) {
            anyhow::bail!("no palette named {}", palette.name);
        }
        let mut terminal = Terminal::new(TestBackend::new(132, rows))?;
        let mut list = ListState::default().with_selected(Some(0));
        terminal.draw(|frame| draw(frame, &view, &mut list, None))?;
        let buffer = terminal.backend().buffer();
        let hidden = if palette.name == "osaka-jade" {
            ""
        } else {
            " hidden"
        };
        out.push_str(&format!(
            "<pre class=\"dash\" data-theme=\"{}\"{hidden}>\
             <span class=\"lyr bgl\" aria-hidden=\"true\">{}</span>\
             <span class=\"lyr fgl\">{}</span></pre>",
            palette.name,
            crate::ui::plate(buffer, true),
            crate::ui::plate(buffer, false),
        ));
    }
    out.push_str("</div>\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llms_txt_is_sent_whole_with_its_links() {
        let body = format!(
            "# site\n\n- [MCP](https://x.dev/mcp.html): one\n- [Pricing](https://x.dev/pricing.html): two\n{}",
            "words ".repeat(200)
        );
        let v = llms_txt(&body);
        assert_eq!(v["chars"], body.chars().count());
        assert!(v["excerpt_cut_at"].is_null());
        assert_eq!(v["content"], body);
        assert_eq!(
            v["links"],
            json!(["https://x.dev/mcp.html", "https://x.dev/pricing.html"])
        );

        let long = "a".repeat(5000);
        let v = llms_txt(&long);
        assert_eq!(v["excerpt_cut_at"], 4000);
        assert_eq!(v["content"].as_str().unwrap().len(), 4000);
    }

    #[test]
    fn a_page_says_what_it_is() {
        let html = r#"<!doctype html><html lang="en"><head>
            <title>Contoso &amp; Co</title>
            <meta name="description" content="Tools for teams">
            <meta property="og:title" content='Contoso'>
            <link rel="canonical" href="https://contoso.test/">
            <script type="application/ld+json">{"@context":"https://schema.org","@graph":[{"@type":"Organization"},{"@type":"WebSite"}]}</script>
            </head><body><h1>Ship <em>faster</em></h1><h2>Why</h2>
            <script>var x = "<h1>not this</h1>";</script>
            <p>Five words of real text.</p><img src="a.png"><img src="b.png" alt="b"></body></html>"#;
        let page = read_page(html);
        assert_eq!(page["title"], "Contoso & Co");
        assert_eq!(page["meta"]["description"], "Tools for teams");
        assert_eq!(page["meta"]["og:title"], "Contoso");
        assert_eq!(page["canonical"], "https://contoso.test/");
        assert_eq!(page["lang"], "en");
        assert_eq!(page["h1"][0], "Ship faster");
        assert_eq!(page["images_without_alt"], 1);
        assert_eq!(page["structured_data"], json!(["Organization", "WebSite"]));
        assert!(!page["text_excerpt"].as_str().unwrap().contains("not this"));
    }

    #[test]
    fn the_fix_prompt_is_written_for_the_agent() {
        let answer = demo();
        let fixes: Vec<&Fix> = answer.report.fixes.iter().take(2).collect();
        let claude = fix_prompt("claude", "https://contoso.test", &fixes);
        assert!(claude.starts_with("You are Claude Code"));
        assert!(claude.contains("1. Mark sign_up as a key event"));
        assert!(claude.contains("craft mcp"));
        let lovable = fix_prompt("lovable", "https://contoso.test", &fixes);
        assert!(lovable.starts_with("You are Lovable"));
        assert!(!lovable.contains("craft mcp"));
    }

    #[test]
    fn the_site_is_a_host_a_crawler_can_reach() {
        assert!(is_public_host("smartloop.ai"));
        assert!(!is_public_host("localhost"));
        assert!(!is_public_host("192.168.1.4"));
        assert!(!is_public_host("(not set)"));
        assert_eq!(
            host_of("https://Smartloop.ai/pricing?x=1").as_deref(),
            Some("smartloop.ai")
        );
    }

    #[test]
    fn the_agents_go_round() {
        let mut key = AGENTS[0].0;
        for _ in 0..AGENTS.len() {
            key = next_agent(key);
        }
        assert_eq!(key, AGENTS[0].0);
    }

    #[test]
    fn the_demo_adds_up() {
        let report = demo().report;
        let sum: f64 = report.pillars.iter().map(|p| p.earned).sum();
        assert_eq!(sum.round() as u32, report.score);
    }
}
