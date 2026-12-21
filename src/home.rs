//! The CMO home — what bare `craft` opens.
//!
//! One screen for somebody who runs marketing rather than the site: sign in,
//! choose the site (or set a new one up), say yes to Claude once, and from
//! then on the same screen shows the site's score, what is missing, what to
//! do about it, and what moved since its normal. While it is up it checks the
//! numbers again every half hour and re-audits once a week. It posts both to
//! Slack when `m` is pressed and `craft slack --install` has given it
//! somewhere to post: it never posts on its own.
//!
//! The steps that need a browser (Google's sign-in, Stripe, Google's
//! permission to create a property) leave the screen for the terminal they
//! print to, and come back to it when they are done.

use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::DefaultTerminal;

use crate::auth::Tokens;
use crate::cmo::{Exit, Home, Site, View};
use crate::config::Config;
use crate::ga::Ga;
use crate::theme::{self, glyph, ore};

/// How often the screen checks the numbers against their normal.
const WATCH_EVERY: Duration = Duration::from_secs(30 * 60);
/// How old a kept audit may get before the screen runs a new one by itself.
const AUDIT_EVERY: u64 = 7 * 86_400;

/// Bare `craft`.
pub async fn run(property: Option<&str>) -> Result<()> {
    if !crate::cmo::interactive() {
        anyhow::bail!(
            "`craft` opens a full-screen view and needs a terminal. \
             For a script: `craft audit --format json` or `craft watch --format json`"
        );
    }
    let mut terminal = ratatui::init();
    let result = home(&mut terminal, property).await;
    ratatui::restore();
    result
}

async fn home(terminal: &mut DefaultTerminal, flag: Option<&str>) -> Result<()> {
    // --- 1. signed in ----------------------------------------------------------
    while Tokens::load()?.is_none() {
        let key = setup(
            terminal,
            0,
            "Sign in with Google to read your Analytics.",
            &[
                ("enter", "sign in"),
                ("d", "try it on sample data"),
                ("q", "quit"),
            ],
        )?;
        match sign_in_key(key) {
            Some(SignInKey::Login) => {
                let signed = working(
                    terminal,
                    "1 · SIGN IN",
                    "Sign in with Google in the browser that just opened. This screen goes on by itself.",
                    crate::cmd_login(),
                )
                .await?;
                if let Err(e) = signed {
                    message(terminal, "1 · SIGN IN", &format!("{e:#}"))?;
                }
            }
            Some(SignInKey::Demo) => return demo(terminal).await,
            Some(SignInKey::Quit) => return Ok(()),
            None => {}
        }
    }

    // --- 2. a site -------------------------------------------------------------
    let ga = Ga::new()?;
    let mut cfg = Config::load()?;
    if flag.is_none() && cfg.active_property().is_none() {
        if !choose_property(terminal, &ga).await? {
            return Ok(());
        }
        cfg = Config::load()?;
    }
    let start = cfg.resolve_property(flag)?;

    // --- 3. the plan and the consent --------------------------------------------
    let subscribed = crate::license::sync(&cfg).await.is_some();
    let mut cfg = Config::load()?;
    if subscribed && cfg.cmo_consent.is_none() {
        let yes = crate::cmo::ask_consent(terminal)?;
        cfg.cmo_consent = Some(yes);
        cfg.save()?;
    }

    watch_loop(terminal, &ga, start, subscribed).await
}

/// The screen itself, for as long as it is up.
async fn watch_loop(
    terminal: &mut DefaultTerminal,
    ga: &Ga,
    start: String,
    mut subscribed: bool,
) -> Result<()> {
    let cfg = Config::load()?;
    let days = crate::audit::DEFAULT_DAYS;
    let mut rotation: Vec<String> = cfg.properties.iter().map(|p| p.id.clone()).collect();
    if !rotation.contains(&start) {
        rotation.insert(0, start.clone());
    }
    let mut index = rotation.iter().position(|id| *id == start).unwrap_or(0);
    let mut agent = cfg.agent.clone().unwrap_or_else(|| "claude".into());
    let mut moved: std::collections::HashMap<String, (crate::watch::Moved, Instant)> =
        Default::default();
    let mut notice: Option<String> = None;
    let mut rerun = false;
    // The account's balance, read once and then taken from each new audit.
    let mut credits = if subscribed {
        crate::cmo::balance(ga).await.ok()
    } else {
        None
    };
    let mut last: Option<View> = None;

    loop {
        let cfg = Config::load().unwrap_or_default();
        let id = rotation[index].clone();
        let title = cfg
            .find(&id)
            .map(|p| p.display())
            .unwrap_or_else(|| format!("property {id}"));
        if let Some(name) = cfg.theme_for(&id) {
            theme::select(name);
        }

        // What moved: free, quick, and checked again when it falls due.
        let stale = moved
            .get(&id)
            .map_or(true, |(_, at)| at.elapsed() >= WATCH_EVERY);
        if stale {
            match crate::watch::moved(ga, &cfg, &id, &title).await {
                Ok(m) => {
                    moved.insert(id.clone(), (m, Instant::now()));
                }
                Err(e) => {
                    notice = Some(format!("could not check what moved: {e}"));
                    // Try again in a few minutes rather than every frame.
                    let retry = Instant::now() - WATCH_EVERY + Duration::from_secs(300);
                    moved.insert(id.clone(), (crate::watch::Moved::default(), retry));
                }
            }
        }
        let (this_moved, checked) = moved.get(&id).cloned().expect("inserted above");

        // The audit: a sample until there is a plan and a yes, otherwise the
        // kept one, re-made when it is a week old or `r` asked for it.
        let consented = cfg.cmo_consent == Some(true);
        let sample = if !subscribed {
            Some(format!(
                "yours is part of Anacrafter, {} · [u] subscribe",
                crate::license::Tier::Basic.monthly()
            ))
        } else if !consented {
            Some("[r] lets Claude audit your site".to_string())
        } else {
            None
        };

        let mut kept = crate::cmo::saved(&id).filter(|k| k.days == days);
        if sample.is_none() {
            let old = kept.as_ref().map_or(true, |k| {
                crate::cmo::now().saturating_sub(k.at) >= AUDIT_EVERY
            });
            if rerun || old {
                let changes = (!this_moved.facts.is_null()).then(|| this_moved.facts.clone());
                match crate::audit::fresh(terminal, ga, &id, &title, days, last.as_ref(), changes)
                    .await?
                {
                    Some(Ok(saved)) => {
                        crate::cmo::keep(&id, &saved);
                        credits = Some(saved.answer.credits.clone());
                        kept = Some(saved);
                    }
                    Some(Err(e)) => notice = Some(format!("{title}: {e}")),
                    None if kept.is_none() && last.is_none() => return Ok(()),
                    None => {}
                }
            }
        }
        rerun = false;

        let (answer, site, at, demo) = match (&sample, kept) {
            (None, Some(k)) => (k.answer, k.site, Some(k.at), false),
            // A sample, or an audit that could not be had yet.
            _ => (
                crate::cmo::demo(),
                "https://contoso.example".to_string(),
                None,
                true,
            ),
        };
        let sites = rotation
            .iter()
            .map(|id| Site {
                title: cfg
                    .find(id)
                    .map(|p| p.display())
                    .unwrap_or_else(|| format!("property {id}")),
                last: crate::cmo::saved(id)
                    .filter(|k| k.days == days)
                    .map(|k| (k.answer.report.score, k.at)),
            })
            .collect();
        let sample =
            sample.or_else(|| demo.then(|| "your audit has not run yet · [r] runs it".into()));
        let mut view = View {
            site,
            title: title.clone(),
            sites,
            position: index,
            at,
            days,
            answer,
            agent: agent.clone(),
            demo,
            property: id.clone(),
            notice: notice.take(),
            back: false,
            home: Some(Home {
                moved: Some(this_moved.clone()),
                due: checked + WATCH_EVERY,
                slack: crate::slack::Install::load().map(|i| i.destination()),
                sample,
                credits: credits.clone(),
            }),
        };

        let exit = show(terminal, &mut view, !subscribed)?;
        agent = view.agent.clone();
        last = Some(view);
        let consent_needed = Config::load()?.cmo_consent != Some(true);
        // Asking for an audit without the plan is asking for the plan.
        let exit = match exit {
            Leave::Rerun if !subscribed => Leave::Subscribe,
            other => other,
        };
        match exit {
            Leave::Quit => return Ok(()),
            Leave::Tick => {}
            Leave::Pick(i) => index = i.min(rotation.len() - 1),
            Leave::Rerun if consent_needed => {
                if crate::cmo::ask_consent(terminal)? {
                    let mut cfg = Config::load()?;
                    cfg.cmo_consent = Some(true);
                    cfg.save()?;
                    rerun = true;
                }
            }
            Leave::Rerun => rerun = true,
            Leave::Subscribe => {
                subscribe(terminal).await?;
                subscribed = crate::license::sync(&Config::load()?).await.is_some();
                if subscribed {
                    credits = crate::cmo::balance(ga).await.ok();
                }
                if subscribed && Config::load()?.cmo_consent != Some(true) {
                    let yes = crate::cmo::ask_consent(terminal)?;
                    let mut cfg = Config::load()?;
                    cfg.cmo_consent = Some(yes);
                    cfg.save()?;
                }
            }
            Leave::Remove(i) if i < rotation.len() => {
                let gone = rotation[i].clone();
                let name = Config::load()?
                    .find(&gone)
                    .map(|p| p.display())
                    .unwrap_or_else(|| format!("property {gone}"));
                let yes = type_to_confirm(
                    terminal,
                    "DELETE A SITE",
                    &format!(
                        "Delete {name} from craft and from Google Analytics? The property goes \
                         to your Analytics account's trash: restorable from the GA4 console for \
                         35 days, then deleted with all its data by Google."
                    ),
                    &name,
                )?;
                let yes = yes
                    && {
                        let deleted = working(
                        terminal,
                        "DELETE A SITE",
                        &format!("Moving {name} to the Analytics trash · approve it with Google if the browser asks"),
                        async {
                            ga.auth()
                                .ensure_scope(
                                    crate::auth::SCOPE_EDIT,
                                    &format!("deleting {name} needs permission to change your Analytics account"),
                                )
                                .await?
                                .show(&crate::auth::GRANTED);
                            ga.delete_property(&gone).await
                        },
                    )
                    .await?;
                        match deleted {
                            Ok(()) => true,
                            // Google first, then here: a site Google still has
                            // stays on the list.
                            Err(e) => {
                                message(
                                    terminal,
                                    "DELETE A SITE",
                                    &format!("{name} was not deleted: {e:#}"),
                                )?;
                                false
                            }
                        }
                    };
                if yes {
                    let mut cfg = Config::load()?;
                    cfg.remove(&gone);
                    cfg.save()?;
                    moved.remove(&gone);
                    rotation.remove(i);
                    last = None;
                    if rotation.is_empty() {
                        // Nothing left to show: back to choosing a site.
                        if !choose_property(terminal, ga).await? {
                            return Ok(());
                        }
                        let cfg = Config::load()?;
                        match cfg.active_property() {
                            Some(p) => rotation.push(p.id.clone()),
                            None => return Ok(()),
                        }
                        index = 0;
                    } else {
                        if index > i || index >= rotation.len() {
                            index = index.saturating_sub(1);
                        }
                        notice = Some(format!(
                            "{name} deleted · in the Analytics trash for 35 days"
                        ));
                    }
                }
            }
            Leave::Remove(_) => {}
            Leave::Post => {
                let audit = last.as_ref().is_some_and(|v| !v.demo);
                let said = working(
                    terminal,
                    "SLACK",
                    "Posting the audit and what moved",
                    async { Ok(post_now(&id, Some(&this_moved), audit).await) },
                )
                .await??;
                notice = Some(said);
            }
            // The dashboard takes the terminal over itself; q there comes back.
            Leave::Dashboard => {
                let cfg = Config::load()?;
                let saved = cfg.find(&id);
                let settings = crate::ui::Settings {
                    days: saved.and_then(|p| p.days).unwrap_or(7),
                    refresh: saved.and_then(|p| p.refresh).unwrap_or(30),
                    live_refresh: saved
                        .and_then(|p| p.live_refresh)
                        .unwrap_or(crate::ui::LIVE_EVERY),
                };
                ratatui::restore();
                let shown = crate::ui::run(&cfg, &id, settings).await;
                *terminal = ratatui::init();
                terminal.clear()?;
                if let Err(e) = shown {
                    notice = Some(format!("dashboard: {e}"));
                }
            }
            Leave::AddSite => {
                if choose_property(terminal, ga).await? {
                    let cfg = Config::load()?;
                    if let Some(active) = cfg.active_property() {
                        if !rotation.contains(&active.id) {
                            rotation.push(active.id.clone());
                        }
                        index = rotation.iter().position(|id| *id == active.id).unwrap_or(0);
                    }
                }
            }
        }
    }
}

enum Leave {
    Quit,
    Tick,
    Rerun,
    Pick(usize),
    Subscribe,
    AddSite,
    Remove(usize),
    Dashboard,
    Post,
}

/// The CMO screen, with the two keys only the home has: `u` to subscribe
/// when the audit on screen is a sample, `n` to add another site.
fn show(terminal: &mut DefaultTerminal, view: &mut View, can_subscribe: bool) -> Result<Leave> {
    loop {
        return Ok(match crate::cmo::show(terminal, view)? {
            Exit::Quit => Leave::Quit,
            Exit::Tick => Leave::Tick,
            Exit::Rerun => Leave::Rerun,
            Exit::Pick(i) => Leave::Pick(i),
            Exit::Home('u') if can_subscribe => Leave::Subscribe,
            Exit::Home('n') => Leave::AddSite,
            Exit::Home('d') => Leave::Dashboard,
            Exit::Home('m') => Leave::Post,
            Exit::Home(_) => continue,
            Exit::Remove(i) => Leave::Remove(i),
        });
    }
}

/// `craft demo`: the CMO view on sample data, and nothing else.
pub async fn run_demo() -> Result<()> {
    let mut terminal = ratatui::init();
    let result = demo(&mut terminal).await;
    ratatui::restore();
    result
}

/// The sample, for somebody who has not signed in yet.
async fn demo(terminal: &mut DefaultTerminal) -> Result<()> {
    let mut view = View {
        site: "https://contoso.example".into(),
        title: "Contoso Labs (demo)".into(),
        sites: Vec::new(),
        position: 0,
        at: None,
        days: crate::audit::DEFAULT_DAYS,
        answer: crate::cmo::demo(),
        agent: "claude".into(),
        demo: true,
        property: String::new(),
        notice: None,
        back: false,
        home: Some(Home {
            moved: Some(crate::watch::demo_moved()),
            due: Instant::now() + Duration::from_secs(24 * 3600),
            slack: None,
            sample: Some("sample data · run craft to sign in with your own".into()),
            credits: None,
        }),
    };
    crate::cmo::show(terminal, &mut view)?;
    Ok(())
}

/// `m`: post what is on the screen to Slack, the audit and what moved,
/// because somebody asked to. Nothing posts on its own. The answer is a
/// line for the screen.
async fn post_now(id: &str, moved: Option<&crate::watch::Moved>, audit: bool) -> String {
    let Some(install) = crate::slack::Install::load() else {
        return "Slack is off · craft slack --install sets it up".into();
    };
    let mut posts = Vec::new();
    if let Some(alerts) = moved.and_then(|m| m.slack.clone()) {
        posts.push(alerts);
    }
    if let Some(saved) = audit.then(|| crate::cmo::saved(id)).flatten() {
        posts.push(crate::cmo::as_slack(&saved));
    }
    if posts.is_empty() {
        return "nothing to post yet: no audit, and nothing moved".into();
    }
    for post in &posts {
        if let Err(e) = crate::watch::post(&install.webhook_url, post).await {
            return format!("Slack post failed: {e}");
        }
    }
    format!("posted to {}", install.destination())
}

/// Anacrafter, paid for in the browser while a box here waits for Stripe to
/// say so. Whatever it ends in, the caller asks the plan again.
async fn subscribe(terminal: &mut DefaultTerminal) -> Result<()> {
    let paid = working(
        terminal,
        "ANACRAFTER",
        "Finish subscribing in the browser that just opened. This screen picks it up when Stripe confirms.",
        crate::cmd_subscribe(false),
    )
    .await?;
    if let Err(e) = paid {
        message(terminal, "ANACRAFTER", &format!("{e:#}"))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ setup ---

const STEPS: [&str; 3] = [
    "Sign in with Google",
    "Choose the site to watch, or set a new one up",
    "Claude audits it: what is missing, and what to do next",
];

#[derive(Debug, PartialEq, Eq)]
enum SignInKey {
    Login,
    Demo,
    Quit,
}

/// Only the sign-in screen's keys act; arrows and other stray presses stay put.
fn sign_in_key(key: KeyEvent) -> Option<SignInKey> {
    match key.code {
        KeyCode::Enter => Some(SignInKey::Login),
        KeyCode::Char('d') => Some(SignInKey::Demo),
        KeyCode::Char('q') | KeyCode::Esc => Some(SignInKey::Quit),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(SignInKey::Quit)
        }
        _ => None,
    }
}

/// The setup checklist, with `done` steps ticked and the next one lit, a line
/// about it, and its keys. Returns the key pressed.
fn setup(
    terminal: &mut DefaultTerminal,
    done: usize,
    about: &str,
    keys: &[(&str, &str)],
) -> Result<KeyEvent> {
    loop {
        terminal.draw(|frame| {
            let area = frame.area();
            ground(frame);
            let mut lines = vec![
                Line::from(Span::styled(
                    "Your site's marketing, watched by Claude.",
                    Style::default()
                        .fg(theme::fg())
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            for (i, step) in STEPS.iter().enumerate() {
                let (mark, style) = if i < done {
                    ("✓", Style::default().fg(ore::emerald()))
                } else if i == done {
                    (
                        "▶",
                        Style::default()
                            .fg(ore::diamond())
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("·", Style::default().fg(ore::stone()))
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{mark} {}. ", i + 1), style),
                    Span::styled(step.to_string(), style),
                ]));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                about.to_string(),
                Style::default().fg(ore::stone()),
            )));
            lines.push(Line::from(""));
            lines.push(hotkeys(keys));
            let rect = centered(area, 70, lines.len() as u16 + 4);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                    crate::ui::framed(
                        &format!("{} ANACRAFT · CMO", glyph::PICKAXE),
                        "",
                        ore::gold(),
                    )
                    .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
                ),
                rect,
            );
        })?;
        if let Event::Key(key) = event::read()? {
            if key.kind == KeyEventKind::Press {
                return Ok(key);
            }
        }
    }
}

/// Step two: pick one of the account's properties, or set up a new site.
/// `false` is Esc.
async fn choose_property(terminal: &mut DefaultTerminal, ga: &Ga) -> Result<bool> {
    loop {
        let props = match ga.properties().await {
            Ok(props) => props,
            Err(e) => {
                let key = setup(
                    terminal,
                    1,
                    &format!("Could not list your Analytics properties: {e}"),
                    &[("enter", "try again"), ("q", "quit")],
                )?;
                if key.code == KeyCode::Enter {
                    continue;
                }
                return Ok(false);
            }
        };

        let mut state = ListState::default().with_selected(Some(0));
        let choice = loop {
            terminal.draw(|frame| {
                ground(frame);
                let mut items: Vec<ListItem> = vec![ListItem::new(Line::from(vec![
                    Span::styled(
                        "＋ Set up a new site ",
                        Style::default()
                            .fg(ore::emerald())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "creates the property and hands you the tag",
                        Style::default().fg(ore::stone()),
                    ),
                ]))];
                items.extend(props.iter().map(|p| {
                    ListItem::new(Line::from(vec![
                        Span::styled(p.name.clone(), Style::default().fg(theme::fg())),
                        Span::styled(format!("  {}", p.id), Style::default().fg(ore::stone())),
                    ]))
                }));
                let height = (items.len() as u16 + 4).min(frame.area().height);
                let rect = centered(frame.area(), 70, height);
                frame.render_widget(Clear, rect);
                let list = List::new(items)
                    .block(crate::ui::framed(
                        "2 · WHICH SITE?",
                        "↑↓ enter · esc",
                        ore::gold(),
                    ))
                    .highlight_style(
                        Style::default()
                            .bg(theme::bg_lift())
                            .add_modifier(Modifier::BOLD),
                    )
                    .highlight_symbol("▶ ");
                frame.render_stateful_widget(list, rect, &mut state);
            })?;
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            let n = props.len() + 1;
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

        match choice {
            None => return Ok(false),
            Some(0) => {
                if new_site(terminal, ga).await? {
                    return Ok(true);
                }
            }
            Some(i) => {
                let p = &props[i - 1];
                let mut cfg = Config::load()?;
                cfg.upsert(&p.id, Some(p.name.clone()));
                cfg.active = Some(p.id.clone());
                cfg.save()?;
                return Ok(true);
            }
        }
    }
}

/// "＋ Set up a new site", without leaving the screen: the address, the
/// plan, the Analytics account when there is more than one, Google's
/// permission in the browser while a box here waits, and then the tag, ready
/// to copy. `true` when the site is set up and saved as the default.
async fn new_site(terminal: &mut DefaultTerminal, ga: &Ga) -> Result<bool> {
    let Some(domain) = ask_domain(terminal)? else {
        return Ok(false);
    };
    let host = match crate::configure::host_of(&domain) {
        Ok(host) => host,
        Err(e) => return message(terminal, "2 · A NEW SITE", &e.to_string()).map(|_| false),
    };

    // Creating a property is Anacrafter's; paying is Stripe's page.
    if crate::license::sync(&Config::load()?).await.is_none() {
        let key = setup(
            terminal,
            1,
            &format!(
                "Setting up {host} is part of Anacrafter, {}. Subscribe in the browser; this screen waits.",
                crate::license::Tier::Basic.monthly()
            ),
            &[("u", "subscribe"), ("esc", "back")],
        )?;
        if key.code != KeyCode::Char('u') {
            return Ok(false);
        }
        subscribe(terminal).await?;
        if crate::license::sync(&Config::load()?).await.is_none() {
            return Ok(false);
        }
    }

    // Which Analytics account, when the login can see more than one.
    let title = format!("SETTING UP {}", host.to_uppercase());
    let accounts = working(
        terminal,
        &title,
        "Reading your Analytics accounts",
        ga.accounts(),
    )
    .await?;
    let account = match accounts {
        Err(e) => return message(terminal, "2 · A NEW SITE", &e.to_string()).map(|_| false),
        Ok(list) if list.len() > 1 => {
            let names: Vec<String> = list
                .iter()
                .map(|a| format!("{}  {}", a.name, a.id))
                .collect();
            match pick(terminal, "WHICH ANALYTICS ACCOUNT?", &names)? {
                Some(i) => Some(list[i].id.clone()),
                None => return Ok(false),
            }
        }
        Ok(_) => None,
    };

    let opts = crate::configure::Options {
        account,
        timezone: None,
        currency: "USD".into(),
    };
    let made = working(
        terminal,
        &title,
        "Creating the property and its web stream · approve it with Google in the browser",
        crate::configure::setup(ga, &host, opts, crate::configure::Consent::Ask),
    )
    .await?;
    let made = match made {
        Ok(made) => made,
        Err(e) => return message(terminal, "2 · A NEW SITE", &format!("{e:#}")).map(|_| false),
    };
    crate::configure::save(&made.property.id, &host)?;
    let mut cfg = Config::load()?;
    cfg.active = Some(made.property.id.clone());
    cfg.save()?;

    show_tag(terminal, &host, &made)?;
    Ok(true)
}

/// Run `work` with a box on screen saying what it is doing.
async fn working<T>(
    terminal: &mut DefaultTerminal,
    title: &str,
    what: &str,
    work: impl std::future::Future<Output = Result<T>>,
) -> Result<Result<T>> {
    // Google's sign-in waits for the browser without yielding, so the box is
    // drawn before the work starts, and the sign-in says nothing while the
    // screen is up.
    let started = Instant::now();
    working_box(terminal, title, what, started)?;
    crate::auth::quiet(true);
    tokio::pin!(work);
    // Stripe's wait prints a line or two as it starts and finishes. A full
    // repaint every two seconds, and one at the end, wipes them.
    let mut repainted = Instant::now();
    let done = loop {
        tokio::select! {
            done = &mut work => break done,
            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                if repainted.elapsed() >= Duration::from_secs(2) {
                    terminal.clear()?;
                    repainted = Instant::now();
                }
                working_box(terminal, title, what, started)?;
            }
        }
    };
    crate::auth::quiet(false);
    terminal.clear()?;
    Ok(done)
}

fn working_box(
    terminal: &mut DefaultTerminal,
    title: &str,
    what: &str,
    started: Instant,
) -> Result<()> {
    let spin = glyph::SPINNER[(started.elapsed().as_millis() / 80) as usize % glyph::SPINNER.len()];
    terminal.draw(|frame| {
        ground(frame);
        let lines = vec![Line::from(vec![
            Span::styled(
                format!("{spin} "),
                Style::default()
                    .fg(theme::bright())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(what.to_string(), Style::default().fg(theme::fg())),
        ])];
        let rect = centered(frame.area(), 76, 6);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                crate::ui::framed(title, "", theme::accent())
                    .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
            ),
            rect,
        );
    })?;
    Ok(())
}

/// The tag, on screen: `c` copies it, Enter goes on to the audit.
fn show_tag(
    terminal: &mut DefaultTerminal,
    host: &str,
    made: &crate::configure::Setup,
) -> Result<()> {
    let snippet = crate::configure::tag_snippet(&made.stream.measurement_id);
    let said = match made.action {
        crate::configure::SetupAction::Reused => format!(
            "{host} is already measured by {} ({}). Nothing was created; here is its tag again.",
            made.property.name, made.property.id
        ),
        _ => format!(
            "Created property {} and web stream {} for {host}.",
            made.property.id, made.stream.measurement_id
        ),
    };
    let mut copied: Option<bool> = None;
    loop {
        terminal.draw(|frame| {
            ground(frame);
            let mut lines = vec![
                Line::from(Span::styled(
                    said.clone(),
                    Style::default().fg(ore::emerald()),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "Paste this in the <head> of every page, once:",
                    Style::default()
                        .fg(theme::fg())
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            for l in snippet.lines() {
                lines.push(Line::from(Span::styled(
                    l.to_string(),
                    Style::default().fg(ore::gold()),
                )));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "The first visits show up within a minute; the audit reads what has arrived.",
                Style::default().fg(ore::stone()),
            )));
            lines.push(Line::from(""));
            let mut keys = hotkeys(&[("c", "copy the tag"), ("enter", "continue")]);
            match copied {
                Some(true) => keys.spans.push(Span::styled(
                    "✓ copied",
                    Style::default().fg(ore::emerald()),
                )),
                Some(false) => keys.spans.push(Span::styled(
                    "sent to the terminal's clipboard",
                    Style::default().fg(ore::stone()),
                )),
                None => {}
            }
            lines.push(keys);
            let rect = centered(frame.area(), 96, lines.len() as u16 + 4);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                    crate::ui::framed("YOUR TAG", "", ore::emerald())
                        .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
                ),
                rect,
            );
        })?;
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Char('c') => copied = Some(crate::ui::to_clipboard(&snippet)),
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
            _ => {}
        }
    }
}

/// A short list to choose from. `None` is Esc.
fn pick(terminal: &mut DefaultTerminal, title: &str, items: &[String]) -> Result<Option<usize>> {
    let mut state = ListState::default().with_selected(Some(0));
    let n = items.len();
    loop {
        terminal.draw(|frame| {
            ground(frame);
            let rows: Vec<ListItem> = items
                .iter()
                .map(|t| {
                    ListItem::new(Line::from(Span::styled(
                        t.clone(),
                        Style::default().fg(theme::fg()),
                    )))
                })
                .collect();
            let rect = centered(frame.area(), 70, n as u16 + 2);
            frame.render_widget(Clear, rect);
            let list = List::new(rows)
                .block(crate::ui::framed(title, "", ore::gold()))
                .highlight_style(
                    Style::default()
                        .bg(theme::bg_lift())
                        .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("▶ ");
            frame.render_stateful_widget(list, rect, &mut state);
        })?;
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Ok(None),
            KeyCode::Down | KeyCode::Char('j') => {
                state.select(state.selected().map(|i| (i + 1) % n))
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.select(state.selected().map(|i| (i + n - 1) % n))
            }
            KeyCode::Enter => return Ok(state.selected()),
            _ => {}
        }
    }
}

/// A destructive yes: the site's name, typed. Esc is no.
fn type_to_confirm(
    terminal: &mut DefaultTerminal,
    title: &str,
    text: &str,
    expected: &str,
) -> Result<bool> {
    let mut typed = String::new();
    let mut missed = false;
    loop {
        terminal.draw(|frame| {
            ground(frame);
            let mut lines = vec![
                Line::from(Span::styled(
                    text.to_string(),
                    Style::default().fg(theme::fg()),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    format!("Type {expected} to delete it:"),
                    Style::default().fg(ore::stone()),
                )),
                Line::from(vec![
                    Span::styled("› ", Style::default().fg(ore::redstone())),
                    Span::styled(
                        typed.clone(),
                        Style::default()
                            .fg(theme::fg())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("█", Style::default().fg(theme::accent())),
                ]),
                Line::from(""),
                hotkeys(&[("enter", "delete"), ("esc", "keep it")]),
            ];
            if missed {
                lines.insert(
                    4,
                    Line::from(Span::styled(
                        "That is not the name; nothing was deleted.",
                        Style::default().fg(ore::redstone()),
                    )),
                );
            }
            let rect = centered(frame.area(), 76, 14);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                    crate::ui::framed(title, "", ore::redstone())
                        .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
                ),
                rect,
            );
        })?;
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Esc => return Ok(false),
            KeyCode::Enter if typed.trim().eq_ignore_ascii_case(expected.trim()) => {
                return Ok(true);
            }
            KeyCode::Enter => {
                missed = true;
                typed.clear();
            }
            KeyCode::Backspace => {
                typed.pop();
            }
            KeyCode::Char(c) => typed.push(c),
            _ => {}
        }
    }
}

/// Say something and wait for a key.
fn message(terminal: &mut DefaultTerminal, title: &str, text: &str) -> Result<()> {
    terminal.draw(|frame| {
        ground(frame);
        let lines = vec![
            Line::from(Span::styled(
                text.to_string(),
                Style::default().fg(theme::fg()),
            )),
            Line::from(""),
            hotkeys(&[("any key", "back")]),
        ];
        let rect = centered(frame.area(), 76, 10);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                crate::ui::framed(title, "", ore::redstone())
                    .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
            ),
            rect,
        );
    })?;
    loop {
        if let Event::Key(key) = event::read()? {
            if key.kind == KeyEventKind::Press {
                return Ok(());
            }
        }
    }
}

/// The new site's address, typed on the screen. `None` is Esc.
fn ask_domain(terminal: &mut DefaultTerminal) -> Result<Option<String>> {
    let mut text = String::new();
    loop {
        terminal.draw(|frame| {
            ground(frame);
            let lines = vec![
                Line::from(Span::styled(
                    "The site to measure, e.g. example.com",
                    Style::default().fg(ore::stone()),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::styled("› ", Style::default().fg(ore::gold())),
                    Span::styled(
                        text.clone(),
                        Style::default()
                            .fg(theme::fg())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("█", Style::default().fg(theme::accent())),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "Google asks for permission in the browser; the tag shows up here.",
                    Style::default().fg(ore::stone()),
                )),
                Line::from(""),
                hotkeys(&[("enter", "set it up"), ("esc", "back")]),
            ];
            let rect = centered(frame.area(), 70, lines.len() as u16 + 4);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(lines).block(
                    crate::ui::framed("2 · A NEW SITE", "", ore::emerald())
                        .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
                ),
                rect,
            );
        })?;
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Esc => return Ok(None),
            KeyCode::Enter if !text.trim().is_empty() => return Ok(Some(text.trim().to_string())),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) if !c.is_whitespace() => text.push(c),
            _ => {}
        }
    }
}

fn ground(frame: &mut ratatui::Frame) {
    frame.render_widget(
        Block::default().style(Style::default().bg(theme::ink()).fg(theme::fg())),
        frame.area(),
    );
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn hotkeys(keys: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, label) in keys {
        spans.push(Span::styled(
            format!("[{key}]"),
            Style::default()
                .fg(ore::gold())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!("{label}   "),
            Style::default().fg(theme::fg()),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn sign_in_ignores_arrows_and_other_stray_keys() {
        for code in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Tab,
            KeyCode::Char(' '),
            KeyCode::Char('x'),
        ] {
            assert_eq!(
                sign_in_key(press(code)),
                None,
                "unexpected action for {code:?}"
            );
        }
    }

    #[test]
    fn sign_in_maps_its_own_keys_and_quit() {
        assert_eq!(sign_in_key(press(KeyCode::Enter)), Some(SignInKey::Login));
        assert_eq!(
            sign_in_key(press(KeyCode::Char('d'))),
            Some(SignInKey::Demo)
        );
        assert_eq!(
            sign_in_key(press(KeyCode::Char('q'))),
            Some(SignInKey::Quit)
        );
        assert_eq!(sign_in_key(press(KeyCode::Esc)), Some(SignInKey::Quit));
        assert_eq!(
            sign_in_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(SignInKey::Quit)
        );
        assert_eq!(sign_in_key(press(KeyCode::Char('c'))), None);
    }
}
