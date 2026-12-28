---
name: anacraft
description: Install and drive anacraft — the `craft` terminal dashboard for Google Analytics 4. Covers installing the binary, signing in, switching between and creating sites from the dashboard, its panels and keys, palettes, the config file and its environment overrides, and wiring `craft mcp` into Claude Desktop or another MCP client so an assistant can read the site's numbers. Use when the user asks how to install or use anacraft or `craft`, connect or create a GA4 property with it, read or configure the dashboard, set up its MCP server, or when a `craft` command fails with an error.
---

# Driving anacraft

**The command is `craft`.** `anacraft` is installed alongside it as a symlink,
so both work; the crate, the brand, and the paths under `~/.anacraft/` keep the
long name. `craft` on its own opens the dashboard, and sites are switched (`s`)
and created (`n`) from inside it.

Setting up the Google side is part of this tool now: `craft configure <domain>`
creates the GA4 property and its web data stream and prints the tag to paste.
Reach for it before walking anybody through the Analytics console — the console
route is four screens with nothing to decide in them. What it will not do is
create an Analytics *account* (that needs Google's terms accepted in a
browser). It will delete a property, but only when asked twice: `craft delete
<domain|id>` just forgets it locally, and `craft delete <domain|id> --all` moves
it to the Analytics trash (as does `d` then `y` on a site in the `s` list), where Google keeps it restorable for 35 days. What is
left of the console work — retention, filters, key events, granting access,
enabling the APIs — is documented in
[Configure GA4](https://anacraft.dev/setup-ga4.html).

## Start here

| Situation | Go to |
|---|---|
| Nothing installed | 1 |
| Installed, wants to see it before signing in | 2 |
| Installed, has a GA4 property | 3 |
| Has a site with no GA4 property | 4 |
| Signed in, wants numbers | 5 |
| Wants an assistant to read the site | 6 |
| A command failed | `references/troubleshooting.md` |

## 1. Install

```sh
curl -fsSL https://anacraft.dev/install.sh | bash
```

Goes to `/usr/local/bin` when that is writable, else `~/.local/bin` — never
with `sudo`. `INSTALL_DIR=~/bin` picks somewhere else; `VERSION=v0.6.0` pins a
release instead of taking the latest. macOS and Linux, x86_64 and arm64.

From source: `cargo install --git https://github.com/mehfuzh/anacraft` (Rust
1.74+). Or take an archive from
[Releases](https://github.com/mehfuzh/anacraft/releases) and put `craft` on the
`PATH` by hand.

Needs a terminal with truecolor and at least **80×24** — below that the
dashboard draws a resize notice instead of itself, on purpose.

## 2. Look at it without an account

```sh
craft demo           # the dashboard on synthetic data
```

Synthetic numbers shaped like a small site having a good week. Useful for
judging a palette, for a screenshot, and for confirming the terminal can
actually render the thing before blaming the Google side of the setup. `craft`
with no property saved falls into demo mode by itself.

## 3. Connect a property

In the dashboard: press `s`, sign in with Google in the browser, pick a property.
The board goes live on it. The same from a shell:

```sh
craft login          # OAuth in the browser, stores a refresh token
craft props          # every property this account can read
craft use 397412345  # save it as the default
```

`craft use` takes the **numeric property id** — `397412345`, from GA4's Admin →
Property details. Not the `G-XXXXXXXXXX` measurement id, which belongs to the
tag and will simply not be found here. That mix-up is the single most common
one; `craft props` prints the right numbers next to each name, so read the id
off that rather than out of a browser tab.

`use` **adds** rather than replaces, so the config accumulates properties and
`tab` cycles them in the dashboard.

Official builds ship an OAuth client, so `login` needs no Google Cloud setup.
The account still needs at least **Viewer** on the property — **Editor** for
`craft configure`, which creates one — and the project behind the client needs
the **Data API** and **Admin API** enabled. When one of those turns out to be
the problem, [Configure GA4](https://anacraft.dev/setup-ga4.html) is where the
console side is written down.

## 4. Create a site

Press `n` in the dashboard and type the domain, or run `craft configure
example.com`. Either creates the GA4 property and web data stream and shows the
gtag.js snippet to paste. A domain that is already measured creates nothing and
gets its tag back. To see the tag of any existing site, press `s`, highlight it
and press `c`; that needs no plan.

This is the one paid feature: the **Anacrafter** plan, $2.99/month. `n` offers
the checkout when it is needed; `craft subscribe` starts it from a shell, and
`craft subscribe --check` picks it up on a second machine. It needs **Editor**
on the Analytics account.

## 5. The dashboard

`craft` (or `craft dash`). Eight panels; hiding one gives its space back to the
rest rather than leaving a hole.

| Key | Panel | Shows |
|---|---|---|
| `1` `e` | EVENTS | Events per day, this period drawn over the last |
| `2` `l` | RIGHT NOW | Live count and a spawn / wander-off feed |
| `3` `m` | COUNTRIES | Traffic on a world map |
| `4` `p` | TOP PAGES | Pages with view bars and rank movement |
| `5` `v` | VITALS | Users, sessions, views, key events, bounce, avg. session |
| `6` `g` | TOP COUNTRIES | Ranked countries |
| `7` `d` | DAILY USERS | Users per day, each bar dated and counted; the caption has the period's users and change |
| `8` `o` | PORTALS | Traffic by source and medium |

The arrow keys pick out a pane · `shift`+arrows carry it across the board,
trading places with the pane that way · `z` zooms it to fill the dashboard and
back (arrows flip panes while zoomed) · `Esc` steps out of the zoom, then off
the pane, before it quits · `0` resets the board — every panel on, in key order — after a `y` to confirm.

`t` cycles the palette and saves it · `r` forces a refetch · `s` lists
the sites to switch to or add (`c` there shows a site's tag, `d` deletes it) · `n` creates one · `tab` goes to the next saved
site · `shift`+`D` forgets the one on screen · `c` copies its MCP command · `?`
or `h` for help · `q` or `Esc` quits · `shift`+`S` previews the Anacrafter look,
demo only.

Cadence flags: `--days`, `--refresh` (seconds between reports, default 30),
`--live-refresh` (the realtime tick, minimum 2). Each falls back to what the
property saved, then to the default.

## 6. Let an assistant read the site

`craft mcp` serves the same numbers over the Model Context Protocol, so Claude
Desktop or any MCP client can answer "how is the site doing" without a human
reading a TUI.

```sh
craft mcp --install           # install into Claude Desktop and Smartloop
craft mcp --install --demo    # use synthetic data in both entries
craft mcp --uninstall         # take the server back out of that config
craft mcp --demo             # synthetic data — no account needed
```

Then restart Claude Desktop. `--install` and `--uninstall` both leave any other
servers in that file alone, and refuse rather than rewrite a config they cannot
parse. `--uninstall` on a config without an `anacraft` entry says so and changes
nothing.

Three things to know before promising it will work:

- **Reading is free, but needs `craft login` to have been run first**, in a
  terminal. `--demo` needs no login. Creating a property with `configure_site`
  needs the Anacrafter plan. Every report is read-only, and the one writer — `configure_site` — works off the
  stored grant rather than opening a browser inside a client subprocess.
- **A missing login does not break the connection.** The server starts anyway
  and every tool call says to run `craft login`, so a client that shows
  `Server disconnected` has a wiring problem — a wrong path, an old binary —
  not a sign-in problem.
- **Use an absolute path** in any config written by hand. A desktop app is not
  launched from a shell and often cannot find a bare `craft`.

Eleven tools: `site_status`, `live_visitors`, `list_pages`, `list_events`,
`list_referrers`, `list_traffic_sources`, `list_countries`, `list_properties`,
`search_pages`, `search_events`, and `configure_site` — the one that writes:
it creates the property and web stream for a domain the account doesn't track
yet and returns the tag to paste, without ever changing the saved default.
Arguments, response shapes, and wiring for
clients other than Claude Desktop are in `references/mcp.md`.

## Palettes

```sh
craft theme                # list them, drawn in their own colors
craft theme tokyo-night    # switch and persist
craft --theme github dash  # one run only
```

`catppuccin` (default) · `catppuccin-latte` · `github` · `osaka-jade` ·
`solarized-dark` · `solarized-light` · `tokyo-night`. Alphabetical, and the
dashboard's `t` key steps through them in the same order. The ore vocabulary
— diamond, gold, redstone, lapis — is mapped onto whichever palette is selected,
so the texture pack survives a swap.

## Configuration

| File | Holds |
|---|---|
| `~/.config/anacraft/config.toml` | Properties and their settings. Hand-editable. |
| `~/.anacraft/token.json` | OAuth refresh token, written `0600`. |

They are split deliberately: `~/.config` ends up in dotfile repos, and a
refresh token has no business travelling with it. `$XDG_CONFIG_HOME` is
honoured. A pre-0.4 `~/.anacraft/config.json` is migrated on first run.

```toml
active    = "397412345"
theme     = "osaka-jade"   # for any property that doesn't name its own
supporter = true           # set once a subscription is active
tier      = "basic"        # the plan that is active; "pro" / "elite" are older plans, same access

[[property]]
id           = "397412345"
name         = "anacraft.dev"
label        = "site"      # shown instead of name in the switcher
theme        = "catppuccin"
days         = 14
refresh      = 60
live_refresh = 5

[[property]]
id = "88820011"            # everything optional: inherits the defaults
```

Every key under `[[property]]` is optional and falls back to the global
default. Command-line flags beat both.

| Variable | Does |
|---|---|
| `ANACRAFT_PROPERTY_ID` | Overrides the saved property, for keeping none on disk |
| `ANACRAFT_OAUTH_CLIENT_ID` / `_SECRET` | Use your own OAuth client instead of the built-in one |

`~/.anacraft/client.json` does the same as the two OAuth variables. Registering
your own Google Cloud project also insulates you from other people's quota.

## When something fails

Every error the tool prints names the command that fixes it — read it before
reaching for anything else. Cause-by-message, and the ones whose wording points
at the wrong culprit, are in `references/troubleshooting.md`.
