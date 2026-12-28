<h1 align="center">⛏ craft</h1>

<p align="center"><b>Your website analytics, in one terminal window.</b></p>

<p align="center">
  A live dashboard for Google Analytics 4. Monitor a site, switch to another,
  or create a new one without leaving the window. An MCP server lets your
  assistant read the same numbers.
</p>

<p align="center">
  <a href="https://anacraft.dev">anacraft.dev</a> ·
  <a href="https://github.com/mehfuzh/anacraft/releases">Releases</a> ·
  <a href="LICENSE"><img alt="License: BUSL-1.1" src="https://img.shields.io/badge/license-BUSL--1.1-blue.svg"></a>
  <a href="https://www.rust-lang.org/"><img alt="Rust 1.74+" src="https://img.shields.io/badge/Rust-1.74+-orange.svg"></a>
</p>

<p align="center">
  <img src="docs/dash.png" alt="The anacraft dashboard: seven panels showing GA4 metrics in a terminal" width="960">
</p>

<p align="center"><sub><code>craft dash --demo</code> · osaka-jade · 132×52</sub></p>

## Install

**macOS / Linux**

```sh
curl -fsSL https://anacraft.dev/install.sh | bash
```

Installs to `/usr/local/bin` when that is writable, otherwise `~/.local/bin` —
never with `sudo`. Set `INSTALL_DIR` to choose somewhere else:

```sh
curl -fsSL https://anacraft.dev/install.sh | INSTALL_DIR=~/bin bash
```

**Homebrew**

```sh
brew install mehfuzh/tap/anacraft
```

Installs `craft` (and `anacraft` beside it) from the release binaries.
Upgrade with `brew upgrade anacraft`.

**From source**

```sh
cargo install --git https://github.com/mehfuzh/anacraft
```

**Manual** — grab a binary from [Releases](https://github.com/mehfuzh/anacraft/releases), extract it, and put `anacraft` on your `PATH`.

## Quick start

```sh
craft
```

`craft` with no command opens the dashboard. Everything happens in that window:

| Key | Does |
|-----|------|
| `s` | Lists every GA4 property your account can read. Pick one to monitor it, `c` for its tag, `d` to delete it |
| `n` | Creates a new site in Google Analytics and shows the tag to paste |
| `tab` | Next site, among the ones you have picked |

Until you sign in it runs on synthetic data. The first `s` or `n` offers Google
sign-in, in the browser, and the dashboard goes live on the site you pick.

### Creating a site

Press `n` and type a domain. craft creates the GA4 property and its web data
stream, then shows the gtag.js snippet with the measurement id already in it;
`c` copies it. Paste it into `<head>` and watch the first visits arrive.

Forgot to copy it? Press `s`, pick the site and press `c`. That is free.

A domain that already has a property creates nothing: craft finds that property
and shows its tag again. If your login can see several Analytics accounts, it
asks which one to use.

Creating sites is what the Anacrafter plan pays for: **$2.99/month**, cancel any
time. `n` offers it when you need it, and picks the payment up by itself.
Monitoring, switching and `craft mcp` are free.

### From a script

The same steps exist as commands:

```sh
craft login                    # sign in with Google
craft props                    # list the properties this account can read
craft use 1234567              # make one the default
craft configure example.com    # create a site and print its tag (Anacrafter)
craft delete example.com       # forget it here; --all deletes it in Google too
craft subscribe                # start the plan; --check looks it up
craft demo                     # the dashboard on synthetic data
```

Two flags are global: `--property <id>` uses a property other than the saved
default, and `--theme <name>` a palette other than the saved one.

The subscription is keyed to the Google account you signed in with, so a second
machine only has to `craft login`.

### Claude Desktop

```sh
craft mcp --install           # write Claude Desktop and Smartloop configs
craft mcp --install --demo    # ...pointed at synthetic data instead
craft mcp --uninstall         # take it back out again
```

Restart Claude Desktop and ask it how the site is doing. The block it merges in
leaves any other servers alone:

```json
{
  "mcpServers": {
    "anacraft": { "command": "/usr/local/bin/craft", "args": ["mcp"] }
  }
}
```

Needs `craft login` first — without it the server still starts and its tools
say so, so the client never reports it as disconnected. `craft mcp --demo` runs
on synthetic data without it. More in [Ask an assistant](#ask-an-assistant).

## The dashboard

Eight panels, each toggleable. Turn off what you do not care about and the rest
reflows to fill the terminal.

| Key | Panel | What it shows |
|-----|-------|---------------|
| `1` | **EVENTS** | Event count per day, this period drawn over the last one, with the total and its change |
| `2` | **RIGHT NOW** | Live player count plus a spawn / wander-off event feed |
| `3` | **COUNTRIES** | Traffic plotted on a world map |
| `4` | **TOP PAGES** | Most-visited pages with view bars and rank movement |
| `5` | **VITALS** | Users, sessions, views, conversions, bounce rate, avg. session |
| `6` | **TOP COUNTRIES** | Ranked countries with tier markers |
| `7` | **DAILY USERS** | Users per day, each bar dated and counted, with the period's users against the one before |
| `8` | **PORTALS** | Where the traffic came from, by source and medium |

### Controls

| Key | Action |
|-----|--------|
| `s` | Sites — switch to one, add one from your account, or create one. On a site, `c` shows its tag again and `d` deletes it in Google, after a `y` |
| `n` | Create a new site |
| `tab` | Next site, when more than one is configured |
| `1`–`8` | Toggle a panel — `e` `l` `m` `p` `v` `g` `d` `o` do the same |
| `0` | Reset the board — every panel on, in key order, nothing picked or zoomed. Asks first; `y` confirms |
| arrows | Pick out a pane — it wears a heavy gold border |
| `shift`+arrows | Carry the picked pane across the board, trading places with its neighbour |
| `z` | Zoom the picked pane to fill the dashboard, and back — arrows flip through panes while zoomed |
| `shift`+`D` | Forget the property on screen — drops it from the rotation, leaves it in Google |
| `t` | Cycle the palette, and save it |
| `b` | Boring mode — plain GA4 names instead of the texture pack |
| `c` | Copy the command that connects this site to Claude Code over MCP |
| `shift`+`S` | Demo only — preview the Anacrafter look |
| `r` | Rebuild — force a refetch now |
| `?` / `h` | Help overlay |
| `q` / `Esc` | Quit — `Esc` steps out of a zoom, then off the picked pane, first |

## Palettes

```sh
craft theme                # list the palettes with swatches
craft theme tokyo-night    # switch and persist
craft --theme github dash  # override for one run
```

`catppuccin` (default) · `catppuccin-latte` · `github` · `osaka-jade` · `solarized-dark` · `solarized-light` · `tokyo-night`

The ore vocabulary — diamond, gold, redstone, lapis — is mapped onto whichever
palette is selected, so the texture pack survives a theme swap.

The command is `craft`. `anacraft` is installed alongside it as an alias, so
older scripts and anything you have in muscle memory keep working.

## Ask an assistant

`craft mcp` serves the dashboard's numbers over the [Model Context
Protocol](https://modelcontextprotocol.io), so Claude Desktop, Claude Code, or
any MCP client can answer "how is the site doing" without a human reading a TUI.

```sh
craft mcp --install           # write Claude Desktop and Smartloop configs
craft mcp --install --demo    # use synthetic data in both entries
craft mcp --uninstall         # take the server back out of Claude Desktop's config
craft mcp                    # the server itself; clients spawn this, you rarely do
craft mcp --demo             # synthetic data, no Google account needed
```

Claude Desktop is [one command](#claude-desktop). For Claude Code it is
`claude mcp add anacraft -- craft mcp`; any other client takes the same command
and argument. Writing a config by hand, use an **absolute path** — a desktop app
is not launched from a shell and does not inherit the `PATH` where `craft`
works. `which craft` gives the value to paste.

| Tool | Answers |
|------|---------|
| `site_status` | Headline metrics against the period before, the daily user series, and the achievements that fired |
| `live_visitors` | Who is on the site right now, by country |
| `list_pages` | Most-visited pages |
| `list_events` | Events by count, with the per-day total against the previous period |
| `list_referrers` | The URLs sending traffic |
| `list_traffic_sources` | GA4 source / medium pairs |
| `list_countries` | Traffic by country |
| `list_properties` | Every property this account can read |
| `search_pages` | Pages whose path contains a substring |
| `search_events` | Events whose name contains a substring |
| `configure_site` | Creates the property and web stream for a domain and returns the tag to paste — the one write |

Every report tool takes an optional `property` and falls back to the saved
default, so an assistant that knows nothing about your config still gets
answers over the last seven days unless it asks for another window.
`configure_site`, the one writer, takes a `domain` instead — the point is
to create the property. Responses are structured JSON — labelled numbers
carrying the property id and the date window they cover, not rendered panels.

**One writer.** `configure_site` creates a property and web stream for a domain
the account doesn't track yet and returns the tag; it works off the stored
grant rather than opening a browser. Nothing else here starts an OAuth flow,
writes to `~/.anacraft/`, or changes the default property: `login` and `use`
stay human-only commands, and `configure_site` never sets the default either
(say `craft use` for that). If no
credentials are stored the tools say to run `craft login` rather than opening a
browser inside your client's subprocess. Identical reports
are cached for a minute so a chatty agent does not burn the GA4 quota that the
dashboard needs.

**Free to read.** `craft mcp` needs only `craft login`. Creating a property with
`configure_site` needs the Anacrafter plan, the same as `n` in the dashboard;
getting the tag of a site already measured does not. A missing login does not take the process down: an MCP
client reads an early exit as "server disconnected", which says nothing about
what to fix, so the server starts, the handshake succeeds, and every tool call
answers with the sentence that gets you unstuck. `craft mcp --demo` needs no
login at all, so the server can be wired up and looked at first.

## Configuration

| File | Purpose |
|------|---------|
| `~/.config/anacraft/config.toml` | Properties and their settings |
| `~/.anacraft/token.json` | OAuth refresh token, written by `login` |

Config honours `$XDG_CONFIG_HOME`. Tokens stay out of `~/.config` on purpose —
that directory ends up in dotfile repos, and a refresh token has no business
travelling with it. A pre-0.4 `~/.anacraft/config.json` is migrated on first run.

### Multiple properties

Picking a site with `s`, or `craft use <id>`, adds a property rather than
replacing the last one, so the config accumulates. In the dashboard, `tab` cycles between them, and whichever
one you quit on becomes `active` — so the dashboard and the rest of the CLI do
not disagree about which property is the current one. Passing through on the
way somewhere else costs nothing; landing is what commits it.

`active` is what every command reads when you do not say otherwise. The order
is `--property <id>`, then `ANACRAFT_PROPERTY_ID`, then `active`, so a flag or
an exported id will quietly outrank `craft use` for as long as it is set.

```toml
active = "397412345"
theme  = "osaka-jade"        # palette for any property that doesn't name one

[[property]]
id           = "397412345"
name         = "anacraft.dev"
label        = "site"        # shown instead of name in the switcher
theme        = "catppuccin"
days         = 14
refresh      = 60
live_refresh = 5

[[property]]
id = "88820011"              # everything optional: inherits the defaults
```

Every key under `[[property]]` is optional and falls back to the global default,
so switching to a property that saved nothing lands on the defaults rather than
inheriting the previous property's window. Command-line flags beat both.

`ANACRAFT_PROPERTY_ID` overrides the saved property if you would rather not keep
one on disk.

### Your own OAuth client

Official builds carry one, so `craft login` works with no setup. To use your own
instead, set `ANACRAFT_OAUTH_CLIENT_ID` and `ANACRAFT_OAUTH_CLIENT_SECRET`, or
write `~/.anacraft/client.json`. Both take precedence over the built-in client,
and registering your own Google Cloud project also insulates you from other
people's quota consumption.

## Setting up GA4

Press `n` in the dashboard, or run `craft configure <domain>`: the property, data
stream and tag are done without the console. Nothing is created in the Analytics
account until the plan is active. What each permission is for is in
[docs/oauth-scopes.md](docs/oauth-scopes.md). The rest of the Google side —
access management, retention, key events, API enablement — is console work, and
is documented in [Configure your analytics](https://anacraft.dev/setup-ga4.html).

`craft delete <domain|id>` is the way back out, and on its own it does less
than it sounds like: it forgets the property here so the dashboard stops
opening on it, then prints the console link and the two clicks that delete it.
Nothing in Analytics changes.

`craft delete <domain|id> --all` does those two clicks for you, and so does `d` on
a site in the `s` list, after a `y`. Nothing else deletes anything in Google, and
both only touch the property you named or picked. What they
reach for is Google's own soft delete, so the property lands in your
Analytics account's trash and stays restorable from the console for 35 days
before it and its data are gone for good.

Cloned the repo and use [Claude Code](https://claude.com/claude-code)?
`.claude/skills/anacraft/` ships as a skill — installing, connecting a
property, driving the dashboard, wiring up `craft mcp`, and what each error
message actually means. Ask Claude to set anacraft up, or paste a failing
command at it.

## Requirements

- A Google Analytics 4 property
- A terminal with truecolor support
- Rust 1.74+, if you are building from source

## Contributing

`cargo run -- dash --demo` gets you a working dashboard with no Google account
attached. See [CONTRIBUTING.md](CONTRIBUTING.md) for the layout of the code and
what CI expects.

## License

anacraft is source-available under the [Business Source License 1.1](LICENSE) (`BUSL-1.1`).

- You may read, modify, self-host and use it in production, including inside your company.
- You may not offer it to third parties as a hosted or embedded commercial product that competes with Smartloop's paid offerings.
- Each version converts to the [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0) four years after it is published.

For a commercial license or questions, contact [support@anacraft.dev](mailto:support@anacraft.dev).

Versions released before November 27, 2026 remain available under the Apache License 2.0 to anyone who received them under it.
