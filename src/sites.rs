//! The dashboard's site screens: switch to a site, or create one, without
//! leaving the terminal window.
//!
//! `s` on the dashboard opens the list of every GA4 property the signed-in
//! account can read, with "Create a new site" on top; `n` goes straight to
//! creating. Sign-in, the subscription and Google's permission happen in the
//! browser while a box here waits, and Esc gives up on any of them.
//!
//! [`open`] hands back the id of the property to show, already saved in the
//! config, or `None` when nothing was picked.

use std::future::Future;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};

use crate::auth::{Auth, Tokens};
use crate::config::Config;
use crate::configure::{self, Consent, Setup, SetupAction};
use crate::ga::{Ga, Property};
use crate::license;
use crate::theme::{self, glyph, ore};
use crate::ui::{framed, to_clipboard};

const PAYMENT_POLL: Duration = Duration::from_secs(3);

/// Which screen the dashboard asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Start {
    List,
    New,
}

/// Run the site screens. `current` is the property on the dashboard, if any.
pub async fn open(
    terminal: &mut DefaultTerminal,
    start: Start,
    current: Option<&str>,
) -> Result<Option<String>> {
    if Tokens::load()?.is_none() && !sign_in(terminal).await? {
        return Ok(None);
    }
    let ga = match Ga::new() {
        Ok(ga) => ga,
        Err(e) => {
            message(terminal, "SITES", &format!("{e:#}"))?;
            return Ok(None);
        }
    };
    match start {
        Start::New => create(terminal, &ga).await,
        Start::List => choose(terminal, &ga, current).await,
    }
}

// ---------------------------------------------------------------- sign in ---

async fn sign_in(terminal: &mut DefaultTerminal) -> Result<bool> {
    let go = ask(
        terminal,
        "SIGN IN",
        "Sign in with Google to see your own sites here.",
        &[("enter", "sign in"), ("esc", "back")],
    )?;
    if !go {
        return Ok(false);
    }
    let done = working(
        terminal,
        "SIGN IN",
        "Sign in with Google in the browser that just opened.",
        true,
        crate::sign_in(),
    )
    .await?;
    Ok(done.is_some())
}

// ----------------------------------------------------------------- switch ---

/// One row of the list, under the "Create a new site" row.
struct Row {
    id: String,
    name: String,
    account: String,
    /// In the config, so Tab reaches it.
    saved: bool,
    current: bool,
}

/// The account's properties as rows: the ones already on this machine first,
/// each group in the order Google and the config gave them.
fn rows(props: &[Property], cfg: &Config, current: Option<&str>) -> Vec<Row> {
    let mut rows: Vec<Row> = props
        .iter()
        .map(|p| {
            let saved = cfg.find(&p.id);
            Row {
                id: p.id.clone(),
                name: saved.map_or_else(|| p.name.clone(), |s| s.display()),
                account: p.account.clone(),
                saved: saved.is_some(),
                current: current == Some(p.id.as_str()),
            }
        })
        .collect();
    rows.sort_by_key(|row| !row.saved);
    rows
}

async fn choose(
    terminal: &mut DefaultTerminal,
    ga: &Ga,
    current: Option<&str>,
) -> Result<Option<String>> {
    let Some(props) = working(
        terminal,
        "SITES",
        "Reading your Google Analytics properties",
        true,
        ga.properties(),
    )
    .await?
    else {
        return Ok(None);
    };
    let rows = rows(&props, &Config::load()?, current);

    // Row 0 is "Create a new site"; open on the site already showing.
    let at = rows.iter().position(|r| r.current).map_or(0, |i| i + 1);
    let mut state = ListState::default().with_selected(Some(at));
    loop {
        match pick(terminal, &mut state, rows.len() + 1, |frame, state| {
            draw_sites(frame, &rows, state)
        })? {
            None => return Ok(None),
            Some(0) => {
                if let Some(id) = create(terminal, ga).await? {
                    return Ok(Some(id));
                }
            }
            Some(i) => {
                let row = &rows[i - 1];
                let name = props.iter().find(|p| p.id == row.id).map(|p| &p.name);
                let mut cfg = Config::load()?;
                cfg.upsert(&row.id, name.cloned());
                cfg.save()?;
                return Ok(Some(row.id.clone()));
            }
        }
    }
}

fn draw_sites(frame: &mut Frame, rows: &[Row], state: &mut ListState) {
    let dim = Style::default().fg(ore::stone());
    let mut items = vec![ListItem::new(Line::from(vec![
        Span::styled("+ Create a new site", bold(ore::emerald())),
        Span::styled(
            format!("   Anacrafter, {}", license::Tier::Basic.monthly()),
            dim,
        ),
    ]))];
    items.extend(rows.iter().map(|row| {
        let (mark, color) = match (row.current, row.saved) {
            (true, _) => ("● ", ore::emerald()),
            (_, true) => ("○ ", ore::gold()),
            _ => ("  ", ore::stone()),
        };
        ListItem::new(Line::from(vec![
            Span::styled(mark, Style::default().fg(color)),
            Span::styled(row.name.clone(), Style::default().fg(theme::fg())),
            Span::styled(format!("   {} · {}", row.account, row.id), dim),
        ]))
    }));
    draw_list(frame, "SITES", items, state);
}

// ----------------------------------------------------------------- create ---

/// Create the property and web stream for a domain, then show its tag.
async fn create(terminal: &mut DefaultTerminal, ga: &Ga) -> Result<Option<String>> {
    let Some(host) = ask_domain(terminal)? else {
        return Ok(None);
    };
    if !subscribed(terminal, &host).await? {
        return Ok(None);
    }

    let title = format!("CREATING {}", host.to_uppercase());
    let Some(accounts) = working(
        terminal,
        &title,
        "Reading your Analytics accounts",
        true,
        ga.accounts(),
    )
    .await?
    else {
        return Ok(None);
    };
    let account = if accounts.len() > 1 {
        let mut state = ListState::default().with_selected(Some(0));
        let picked = pick(terminal, &mut state, accounts.len(), |frame, state| {
            let items = accounts
                .iter()
                .map(|a| {
                    ListItem::new(Line::from(vec![
                        Span::styled(a.name.clone(), Style::default().fg(theme::fg())),
                        Span::styled(format!("   {}", a.id), Style::default().fg(ore::stone())),
                    ]))
                })
                .collect();
            draw_list(frame, "WHICH ANALYTICS ACCOUNT?", items, state);
        })?;
        match picked {
            Some(i) => Some(accounts[i].id.clone()),
            None => return Ok(None),
        }
    } else {
        None
    };

    // The permission is its own step so Esc can give up on the browser. The
    // writes after it cannot be cancelled half way.
    let why = format!("setting up {host} needs permission to add a property");
    let granted = working(
        terminal,
        &title,
        "Approve the permission with Google in the browser.",
        true,
        async {
            let consent = ga.auth().ensure_scope(crate::auth::SCOPE_EDIT, &why);
            consent.await?.show(&crate::auth::GRANTED);
            Ok(())
        },
    )
    .await?;
    if granted.is_none() {
        return Ok(None);
    }
    let opts = configure::Options {
        account,
        timezone: None,
        currency: "USD".into(),
    };
    let Some(made) = working(
        terminal,
        &title,
        "Creating the property and its web stream",
        false,
        configure::setup(ga, &host, opts, Consent::HeldOnly),
    )
    .await?
    else {
        return Ok(None);
    };
    configure::save(&made.property.id, &host)?;
    show_tag(terminal, &host, &made)?;
    Ok(Some(made.property.id))
}

/// Creating a property is what the plan pays for. `true` once it is active.
async fn subscribed(terminal: &mut DefaultTerminal, host: &str) -> Result<bool> {
    let known = working(
        terminal,
        "ANACRAFTER",
        "Checking your subscription",
        true,
        configure::already_an_anacrafter(),
    )
    .await?;
    match known {
        Some(true) => return Ok(true),
        Some(false) => {}
        None => return Ok(false),
    }
    if license::project().is_none() {
        message(
            terminal,
            "ANACRAFTER",
            &format!(
                "This build has no subscription service. Once a plan is active, set \
                 supporter = true in {}.",
                Config::path()?.display()
            ),
        )?;
        return Ok(false);
    }

    let go = ask(
        terminal,
        "ANACRAFTER",
        &format!(
            "Creating {host} in Google Analytics is part of Anacrafter, {}. Cancel any time. \
             Switching between and monitoring the sites you already have is free.",
            license::Tier::Basic.monthly()
        ),
        &[("enter", "subscribe"), ("esc", "back")],
    )?;
    if !go {
        return Ok(false);
    }

    let account = Auth::account()?;
    let token = license::mint_token();
    let email = account.as_ref().and_then(|a| a.email.as_deref());
    let checkout = license::checkout_url(crate::SUBSCRIBE_URL, &token, email);
    let paid = working(
        terminal,
        "ANACRAFTER",
        "Finish subscribing in the browser that just opened. This goes on by itself.",
        true,
        async {
            // Best-effort, as in `craft subscribe`: the webhook writes the row
            // from the token even when the claim did not go through.
            if let Some(account) = &account {
                let _ = license::claim(&token, account).await;
            }
            license::Record {
                token: Some(token.clone()),
                user_id: account.as_ref().map(|a| a.sub.clone()),
                ..Default::default()
            }
            .save()?;
            let _ = open::that(&checkout);
            loop {
                if let Some(status) = crate::payment(account.as_ref(), &token).await? {
                    license::set_plan(status.tier())?;
                    return Ok(());
                }
                tokio::time::sleep(PAYMENT_POLL).await;
            }
        },
    )
    .await?;
    Ok(paid.is_some())
}

/// The new site's address, typed. `None` is Esc.
fn ask_domain(terminal: &mut DefaultTerminal) -> Result<Option<String>> {
    let mut text = String::new();
    let mut wrong: Option<String> = None;
    loop {
        terminal.draw(|frame| draw_domain(frame, &text, wrong.as_deref()))?;
        let Some(key) = next_key()? else { continue };
        match key.code {
            _ if backs_out(key) => return Ok(None),
            KeyCode::Enter if !text.is_empty() => match configure::host_of(&text) {
                Ok(host) => return Ok(Some(host)),
                Err(e) => wrong = Some(e.to_string()),
            },
            KeyCode::Backspace => {
                text.pop();
                wrong = None;
            }
            KeyCode::Char(c) if !c.is_whitespace() && !c.is_control() => {
                text.push(c);
                wrong = None;
            }
            _ => {}
        }
    }
}

fn draw_domain(frame: &mut Frame, text: &str, wrong: Option<&str>) {
    let mut lines = vec![
        Line::from(Span::styled(
            "The site to measure, e.g. example.com",
            Style::default().fg(ore::stone()),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("› ", Style::default().fg(ore::gold())),
            Span::styled(text.to_string(), bold(theme::fg())),
            Span::styled("█", Style::default().fg(theme::accent())),
        ]),
        Line::from(""),
    ];
    if let Some(wrong) = wrong {
        lines.push(Line::from(Span::styled(
            wrong.to_string(),
            Style::default().fg(ore::redstone()),
        )));
        lines.push(Line::from(""));
    }
    lines.push(hotkeys(&[("enter", "create it"), ("esc", "back")]));
    boxed(frame, "CREATE A NEW SITE", ore::emerald(), 70, lines);
}

/// The tag to paste, until Enter goes on to the new site's dashboard.
fn show_tag(terminal: &mut DefaultTerminal, host: &str, made: &Setup) -> Result<()> {
    let snippet = configure::tag_snippet(&made.stream.measurement_id);
    let said = match made.action {
        SetupAction::Reused => format!(
            "{host} is already measured by {} ({}). Nothing was created; here is its tag.",
            made.property.name, made.property.id
        ),
        _ => format!(
            "Created property {} and web stream {} for {host}.",
            made.property.id, made.stream.measurement_id
        ),
    };
    let mut copied = None;
    loop {
        terminal.draw(|frame| draw_tag(frame, &said, &snippet, copied))?;
        let Some(key) = next_key()? else { continue };
        match key.code {
            _ if backs_out(key) => return Ok(()),
            KeyCode::Char('c') => copied = Some(to_clipboard(&snippet)),
            KeyCode::Enter => return Ok(()),
            _ => {}
        }
    }
}

fn draw_tag(frame: &mut Frame, said: &str, snippet: &str, copied: Option<bool>) {
    let mut lines = vec![
        Line::from(Span::styled(
            said.to_string(),
            Style::default().fg(ore::emerald()),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Paste this in the <head> of every page, once:",
            bold(theme::fg()),
        )),
        Line::from(""),
    ];
    lines.extend(snippet.lines().map(|l| {
        Line::from(Span::styled(
            l.to_string(),
            Style::default().fg(ore::gold()),
        ))
    }));
    lines.push(Line::from(""));
    let mut keys = hotkeys(&[("c", "copy the tag"), ("enter", "open its dashboard")]);
    match copied {
        Some(true) => keys.push_span(Span::styled("copied", Style::default().fg(ore::emerald()))),
        Some(false) => keys.push_span(Span::styled(
            "sent to the terminal's clipboard",
            Style::default().fg(ore::stone()),
        )),
        None => {}
    }
    lines.push(keys);
    boxed(frame, "YOUR TAG", ore::emerald(), 96, lines);
}

// ----------------------------------------------------------------- pieces ---

/// Run `work` behind a box saying what it is doing. `None` when Esc gave up on
/// it, or when it failed and the reason has been shown and dismissed.
async fn working<T>(
    terminal: &mut DefaultTerminal,
    title: &str,
    what: &str,
    can_cancel: bool,
    work: impl Future<Output = Result<T>>,
) -> Result<Option<T>> {
    // A sign-in prints its URL to stdout, which would land on top of this.
    let _quiet = crate::auth::Quiet::on();
    let started = Instant::now();
    tokio::pin!(work);
    let done = loop {
        terminal.draw(|frame| {
            let turn = (started.elapsed().as_millis() / 80) as usize;
            let mut lines = vec![Line::from(vec![
                Span::styled(
                    format!("{} ", glyph::SPINNER[turn % glyph::SPINNER.len()]),
                    bold(theme::bright()),
                ),
                Span::styled(what.to_string(), Style::default().fg(theme::fg())),
            ])];
            if can_cancel {
                lines.push(Line::from(""));
                lines.push(hotkeys(&[("esc", "cancel")]));
            }
            boxed(frame, title, theme::accent(), 76, lines);
        })?;
        tokio::select! {
            done = &mut work => break done,
            _ = tokio::time::sleep(Duration::from_millis(80)) => {}
        }
        while event::poll(Duration::ZERO)? {
            if next_key()?.is_some_and(|key| can_cancel && backs_out(key)) {
                return Ok(None);
            }
        }
    };
    match done {
        Ok(value) => Ok(Some(value)),
        Err(e) => {
            message(terminal, title, &format!("{e:#}"))?;
            Ok(None)
        }
    }
}

/// Say something with Enter to go on (`true`) and Esc to go back.
fn ask(
    terminal: &mut DefaultTerminal,
    title: &str,
    text: &str,
    keys: &[(&str, &str)],
) -> Result<bool> {
    loop {
        terminal.draw(|frame| {
            let mut lines: Vec<_> = text
                .lines()
                .map(|l| {
                    Line::from(Span::styled(
                        l.to_string(),
                        Style::default().fg(theme::fg()),
                    ))
                })
                .collect();
            lines.push(Line::from(""));
            lines.push(hotkeys(keys));
            boxed(frame, title, ore::gold(), 76, lines);
        })?;
        let Some(key) = next_key()? else { continue };
        if backs_out(key) {
            return Ok(false);
        }
        if key.code == KeyCode::Enter {
            return Ok(true);
        }
    }
}

fn message(terminal: &mut DefaultTerminal, title: &str, text: &str) -> Result<()> {
    ask(terminal, title, text, &[("enter", "back")]).map(|_| ())
}

/// Drive a list until Enter picks a row. `None` is Esc.
fn pick(
    terminal: &mut DefaultTerminal,
    state: &mut ListState,
    count: usize,
    draw: impl Fn(&mut Frame, &mut ListState),
) -> Result<Option<usize>> {
    loop {
        terminal.draw(|frame| draw(frame, state))?;
        let Some(key) = next_key()? else { continue };
        if backs_out(key) || key.code == KeyCode::Char('q') {
            return Ok(None);
        }
        let at = state.selected().unwrap_or(0);
        if key.code == KeyCode::Enter {
            return Ok(Some(at));
        }
        state.select(Some(step(key.code, at, count)));
    }
}

/// Where the list's highlight goes for a key; the ends wrap.
fn step(key: KeyCode, at: usize, count: usize) -> usize {
    match key {
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => (at + 1) % count,
        KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => (at + count - 1) % count,
        KeyCode::Home => 0,
        KeyCode::End => count - 1,
        _ => at,
    }
}

/// The next key press; `None` for anything else, such as a resize.
fn next_key() -> Result<Option<KeyEvent>> {
    Ok(match event::read()? {
        Event::Key(key) if key.kind == KeyEventKind::Press => Some(key),
        _ => None,
    })
}

/// Esc, or Ctrl+C: raw mode turns the interrupt into a key.
fn backs_out(key: KeyEvent) -> bool {
    key.code == KeyCode::Esc
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
}

fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

fn hotkeys(keys: &[(&str, &str)]) -> Line<'static> {
    let mut line = Line::default();
    for (key, label) in keys {
        line.push_span(Span::styled(format!("[{key}]"), bold(ore::gold())));
        line.push_span(Span::styled(
            format!("{label}   "),
            Style::default().fg(theme::fg()),
        ));
    }
    line
}

fn ground(frame: &mut Frame) {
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

/// A centered box, as tall as its text needs once wrapped.
fn boxed(frame: &mut Frame, title: &str, color: Color, width: u16, lines: Vec<Line<'static>>) {
    ground(frame);
    // Two for the border and four for the padding.
    let inner = width.min(frame.area().width).saturating_sub(6).max(1) as usize;
    // One spare row per wrapped line: words break earlier than the edge.
    let height: usize = lines
        .iter()
        .map(|l| match l.width() / inner {
            0 => 1,
            over => over + 2,
        })
        .sum();
    let rect = centered(frame.area(), width, height as u16 + 4);
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(framed(title, "", color).padding(Padding::new(2, 2, 1, 0))),
        rect,
    );
}

fn draw_list(frame: &mut Frame, title: &str, items: Vec<ListItem>, state: &mut ListState) {
    ground(frame);
    let rect = centered(frame.area(), 84, items.len() as u16 + 2);
    frame.render_widget(Clear, rect);
    let list = List::new(items)
        .block(framed(title, "", ore::gold()).title_bottom(hotkeys(&[
            ("↑↓", "move"),
            ("enter", "open"),
            ("esc", "back"),
        ])))
        .highlight_style(
            Style::default()
                .bg(theme::bg_lift())
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");
    frame.render_stateful_widget(list, rect, state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn drawn(width: u16, height: u16, draw: impl FnOnce(&mut Frame)) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(draw).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect::<Vec<String>>()
            .join("\n")
    }

    fn property(id: &str, name: &str) -> Property {
        Property {
            id: id.into(),
            name: name.into(),
            account: "Acme".into(),
        }
    }

    #[test]
    fn saved_sites_come_first_and_the_open_one_is_marked() {
        let mut cfg = Config::default();
        cfg.upsert("2", Some("two.com".into())).label = Some("mine".into());
        let props = [property("1", "one.com"), property("2", "two.com")];
        let rows = rows(&props, &cfg, Some("2"));

        assert_eq!(rows[0].id, "2");
        assert_eq!(rows[0].name, "mine", "the nickname wins, as in the header");
        assert!(rows[0].current && rows[0].saved);
        assert!(!rows[1].current && !rows[1].saved);
    }

    #[test]
    fn the_list_offers_creating_a_site_and_every_property() {
        let props = [property("1", "one.com"), property("2", "two.com")];
        let rows = rows(&props, &Config::default(), None);
        let mut state = ListState::default().with_selected(Some(0));
        let text = drawn(100, 20, |f| draw_sites(f, &rows, &mut state));
        for wanted in ["Create a new site", "$2.99", "one.com", "two.com"] {
            assert!(text.contains(wanted), "no {wanted}:\n{text}");
        }
    }

    #[test]
    fn a_long_list_scrolls_to_the_highlight() {
        let props: Vec<_> = (0..50)
            .map(|i| property(&i.to_string(), &format!("site{i}.com")))
            .collect();
        let rows = rows(&props, &Config::default(), None);
        let mut state = ListState::default().with_selected(Some(50));
        let text = drawn(100, 20, |f| draw_sites(f, &rows, &mut state));
        assert!(text.contains("site49.com"), "got:\n{text}");
    }

    #[test]
    fn the_highlight_wraps_and_stray_keys_leave_it() {
        assert_eq!(step(KeyCode::Down, 2, 3), 0);
        assert_eq!(step(KeyCode::Up, 0, 3), 2);
        assert_eq!(step(KeyCode::Left, 1, 3), 1);
    }

    #[test]
    fn the_whole_tag_and_its_keys_fit_a_small_terminal() {
        let tag = configure::tag_snippet("G-ABC123");
        let text = drawn(80, 24, |f| draw_tag(f, "Created property 1.", &tag, None));
        for wanted in ["gtag('config', 'G-ABC123');", "</script>", "copy the tag"] {
            assert!(text.contains(wanted), "no {wanted}:\n{text}");
        }
    }

    #[test]
    fn a_bad_address_says_why_under_the_field() {
        let text = drawn(80, 24, |f| {
            draw_domain(f, "localhost", Some("not a domain"))
        });
        assert!(text.contains("localhost") && text.contains("not a domain"));
    }
}
