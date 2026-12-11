// The CMO audit: Claude reads what `craft audit` gathered about a site and its
// Analytics, scores it, and says what to do next.
//
// The Anthropic key is the ANTHROPIC_API_KEY secret here and never ships in
// the binary. This is not a Claude proxy: the client sends facts, never a
// prompt, and the prompt, the model, the schema and the token cap are all
// fixed below.
//
// Who is asking is proved, not claimed. The binary's anon key is public and
// every other RPC takes an account id on trust, which is fine for reading a
// flag and not fine for spending money — so this takes the caller's Google
// access token, asks Google whose it is, and only then looks the account up.
//
// Paid in credits: one credit is one US cent of Claude at list price, and the
// $2.99 plan includes CMO_MONTHLY_CREDITS a calendar month (150 by default).
//
// Deploy without Supabase JWT verification — the caller has no Supabase
// session, and the Google token is checked here instead:
//
//   supabase functions deploy cmo --no-verify-jwt
//   supabase secrets set ANTHROPIC_API_KEY=... GOOGLE_CLIENT_IDS=<cli id>,<web id>

import Anthropic from "npm:@anthropic-ai/sdk@0.132.0";
import { createClient } from "jsr:@supabase/supabase-js@2";

const MODEL = "claude-sonnet-5-5";
/// US$ per million tokens: input, output, cache read, cache write (5 min).
const PRICE = { input: 2, output: 10, cacheRead: 0.1, cacheWrite: 2.5 };
const MAX_TOKENS = 16000;
const MONTHLY = Number(Deno.env.get("CMO_MONTHLY_CREDITS") ?? "150");
/// The least a run is allowed to start with. A typical audit costs 10–20.
const MIN_TO_START = Number(Deno.env.get("CMO_MIN_CREDITS") ?? "10");
/// The most a request body may be. Facts are a few kilobytes; anything near
/// this is not a site description.
const MAX_BODY = 200_000;

const PILLARS = ["measurement", "crawlability", "clarity", "ai_visibility", "growth"] as const;
const PILLAR_MAX = 20;

const db = () =>
  createClient(Deno.env.get("SUPABASE_URL") ?? "", Deno.env.get("SUPABASE_SERVICE_ROLE_KEY") ?? "");

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const fail = (message: string, status: number, code = "error", extra: Record<string, unknown> = {}) =>
  json({ error: { message, code }, ...extra }, status);

/// The Google account behind an access token, or null. The token must have
/// been issued to one of anacraft's own OAuth clients.
async function whoIs(token: string): Promise<{ sub: string; email: string | null } | null> {
  const res = await fetch(`https://oauth2.googleapis.com/tokeninfo?access_token=${encodeURIComponent(token)}`);
  if (!res.ok) return null;
  const info = await res.json();
  const allowed = (Deno.env.get("GOOGLE_CLIENT_IDS") ?? "").split(",").map((s) => s.trim()).filter(Boolean);
  const audience = String(info.azp ?? info.aud ?? "");
  if (allowed.length === 0 || !allowed.includes(audience)) return null;
  if (!info.sub) return null;
  return { sub: String(info.sub), email: info.email_verified === "true" || info.email_verified === true ? String(info.email ?? "") || null : null };
}

const cost = (usage: Record<string, number> | undefined): number => {
  if (!usage) return 0;
  const n = (k: string) => Number(usage[k] ?? 0);
  return (
    n("input_tokens") * PRICE.input +
    n("output_tokens") * PRICE.output +
    n("cache_read_input_tokens") * PRICE.cacheRead +
    n("cache_creation_input_tokens") * PRICE.cacheWrite
  ) / 1_000_000;
};

const credits = (spent: number) => ({
  allowance: MONTHLY,
  spent: Math.round(spent * 100) / 100,
  remaining: Math.max(Math.round((MONTHLY - spent) * 100) / 100, 0),
});

const SYSTEM = `You are the CMO of a small company, reviewing its website and its Google Analytics 4 property. You are practical, specific and brief. You write for the founder, who will hand your fixes to an AI coding agent (Claude, Lovable, Base44, Cursor and so on), so every fix must be concrete enough for an agent to carry out.

You receive facts gathered by the anacraft CLI: the site's address (the busiest public hostname in GA4, which may differ from the URL the web data stream was configured with, given as stream_urls; if they differ, or a configured URL does not resolve, that is a measurement fix worth naming), what its pages say (titles, descriptions, headings, structured data, robots.txt, sitemap.xml, llms.txt), its GA4 numbers for the period, the results of anacraft's measurement checks, and, when present, changes: what moved on the most recent complete day against the site's own recent normal (drops, spikes, metrics that went silent, and the channel behind each move). A silent metric or a large drop is usually the most urgent thing on the page; when one is present, the first fix addresses it, saying what to check first. A page whose error field says it could not be fetched is a fact about reachability from where the audit ran, not proof the page is down for everyone; say what to check. Use only these facts. Never invent numbers, pages or features; if something is unknown, say what to check.

Score five pillars, each out of ${PILLAR_MAX}:
- measurement: is the site measured correctly? This one is already scored by anacraft's checks — keep the earned value you are given and explain it.
- crawlability: can search engines and AI crawlers reach and index the pages (robots.txt, sitemap, canonical tags, status codes, noindex, blocked AI bots)?
- clarity: does each page say clearly what it is, for whom, and what to do next (titles, meta descriptions, one clear H1, headings, calls to action, enough real text)?
- ai_visibility: can AI assistants understand, quote and attribute the site (structured data, llms.txt, author and organisation information, specific quotable statements, FAQs)?
- growth: what do the GA4 numbers say about acquisition, engagement and outcomes (channels, landing pages, engagement, key events, revenue), and where is the biggest lever?

Scoring: start from ${PILLAR_MAX} and subtract for each real, evidenced problem in proportion to how much it costs the business. A pillar with no evidence either way scores ${PILLAR_MAX / 2} and its summary says what is missing.

Fixes: 5 to 10, the highest-leverage first. Each names the pillar, a short imperative title, why it matters in one or two sentences grounded in the facts, and 2 to 5 concrete steps an AI agent could follow. Name pages by their path.`;

const SCHEMA = {
  type: "object",
  additionalProperties: false,
  required: ["verdict", "summary", "pillars", "fixes"],
  properties: {
    verdict: { type: "string", description: "Two to four words, e.g. 'Needs work', 'Solid', 'Strong'." },
    summary: { type: "string", description: "Two or three sentences: the state of the site and the single most important thing to do." },
    pillars: {
      type: "array",
      items: {
        type: "object",
        additionalProperties: false,
        required: ["key", "earned", "summary"],
        properties: {
          key: { type: "string", enum: [...PILLARS] },
          earned: { type: "number" },
          summary: { type: "string" },
        },
      },
    },
    fixes: {
      type: "array",
      items: {
        type: "object",
        additionalProperties: false,
        required: ["pillar", "title", "why", "steps", "impact", "effort"],
        properties: {
          pillar: { type: "string", enum: [...PILLARS] },
          title: { type: "string" },
          why: { type: "string" },
          steps: { type: "array", items: { type: "string" } },
          impact: { type: "string", enum: ["high", "medium", "low"] },
          effort: { type: "string", enum: ["minutes", "hours", "days"] },
        },
      },
    },
  },
};

/// Clamp what came back into the shape the CLI draws: every pillar present
/// once, scores inside their range, measurement exactly as anacraft scored it.
// deno-lint-ignore no-explicit-any
function settle(report: any, measurement: number) {
  const clamp = (n: unknown) => Math.min(Math.max(Math.round(Number(n) * 10) / 10 || 0, 0), PILLAR_MAX);
  // deno-lint-ignore no-explicit-any
  const byKey = new Map<string, any>((report.pillars ?? []).map((p: any) => [p.key, p]));
  const pillars = PILLARS.map((key) => {
    const p = byKey.get(key) ?? { summary: "Not assessed." };
    return {
      key,
      earned: key === "measurement" ? clamp(measurement) : clamp(p.earned),
      max: PILLAR_MAX,
      summary: String(p.summary ?? ""),
    };
  });
  const score = Math.round(pillars.reduce((sum, p) => sum + p.earned, 0));
  // deno-lint-ignore no-explicit-any
  const fixes = (report.fixes ?? []).slice(0, 12).map((f: any) => ({
    pillar: PILLARS.includes(f.pillar) ? f.pillar : "growth",
    title: String(f.title ?? ""),
    why: String(f.why ?? ""),
    steps: Array.isArray(f.steps) ? f.steps.map(String).slice(0, 6) : [],
    impact: ["high", "medium", "low"].includes(f.impact) ? f.impact : "medium",
    effort: ["minutes", "hours", "days"].includes(f.effort) ? f.effort : "hours",
  }));
  return { score, max: PILLARS.length * PILLAR_MAX, verdict: String(report.verdict ?? ""), summary: String(report.summary ?? ""), pillars, fixes };
}

Deno.serve(async (req) => {
  if (req.method !== "POST") return fail("POST only", 405);

  const auth = req.headers.get("authorization") ?? "";
  const token = auth.replace(/^Bearer\s+/i, "").trim();
  if (!token) return fail("Sign in with `craft login` first.", 401, "not_signed_in");
  const who = await whoIs(token);
  if (!who) return fail("Your sign-in could not be verified. Run `craft login` again.", 401, "not_signed_in");

  const raw = await req.text();
  if (raw.length > MAX_BODY) return fail("That is more than a site description.", 413);
  // deno-lint-ignore no-explicit-any
  let body: any;
  try {
    body = JSON.parse(raw || "{}");
  } catch {
    return fail("The request is not JSON.", 400);
  }

  const supabase = db();
  const { data: rows, error: statusError } = await supabase.rpc("subscription_status", {
    p_user_id: who.sub,
    p_token: null,
    p_email: who.email,
  });
  if (statusError) return fail(`Could not check the subscription: ${statusError.message}`, 502);
  const row = Array.isArray(rows) ? rows[0] : rows;
  const subscribed = row ? (row.subscribed ?? ["active", "trialing"].includes(row.status)) : false;
  if (!subscribed) {
    return fail("The CMO audit is part of the Anacrafter plan ($2.99/month). Run `craft subscribe`.", 402, "payment_required");
  }

  const { data: spentRaw, error: spentError } = await supabase.rpc("cmo_spent", { p_user_id: who.sub });
  if (spentError) return fail(`Could not read your credits: ${spentError.message}`, 502);
  const spent = Number(spentRaw ?? 0);

  // A balance check costs nothing and calls nobody.
  if (body.balance) return json({ credits: credits(spent) });

  if (MONTHLY - spent < MIN_TO_START) {
    return fail("This month's audit credits are used up. They renew on the 1st.", 402, "no_credits", { credits: credits(spent) });
  }

  const apiKey = Deno.env.get("ANTHROPIC_API_KEY");
  if (!apiKey) return fail("The CMO audit is not configured on this service yet.", 503);

  const facts = body.facts;
  if (!facts || typeof facts !== "object") return fail("No facts to audit.", 400);
  const measurement = Number(facts?.measurement?.earned ?? PILLAR_MAX / 2);

  const client = new Anthropic({ apiKey, maxRetries: 1, timeout: 140_000 });
  try {
    // deno-lint-ignore no-explicit-any
    const message: any = await client.beta.messages.create({
      model: MODEL,
      max_tokens: MAX_TOKENS,
      system: [{ type: "text", text: SYSTEM, cache_control: { type: "ephemeral" } }],
      messages: [{ role: "user", content: `Audit this site.\n\n<facts>\n${JSON.stringify(facts)}\n</facts>` }],
      output_config: { effort: "medium", format: { type: "json_schema", schema: SCHEMA } },
      betas: ["server-side-fallback-2026-07-01"],
      fallbacks: "default",
      // deno-lint-ignore no-explicit-any
    } as any);

    const usd = cost(message.usage);
    const { data: total, error: chargeError } = await supabase.rpc("cmo_charge", {
      p_user_id: who.sub,
      p_email: who.email,
      p_credits: usd * 100,
      p_ref: message.id ?? null,
    });
    if (chargeError) console.error("cmo_charge", chargeError.message);
    const balance = credits(chargeError ? spent + usd * 100 : Number(total));

    if (message.stop_reason === "refusal") {
      return fail("Claude declined to audit this site.", 422, "refusal", { credits: balance });
    }
    // deno-lint-ignore no-explicit-any
    const text = (message.content ?? []).filter((b: any) => b.type === "text").map((b: any) => b.text).join("");
    let parsed;
    try {
      parsed = JSON.parse(text);
    } catch {
      return fail("Claude's answer could not be read. Try again.", 502, "bad_answer", { credits: balance });
    }
    return json({
      report: settle(parsed, measurement),
      model: message.model ?? MODEL,
      cost_credits: Math.round(usd * 10000) / 100,
      credits: balance,
    });
  } catch (e) {
    if (e instanceof Anthropic.RateLimitError) return fail("Claude is busy right now. Try again in a minute.", 429);
    if (e instanceof Anthropic.APIError) return fail(`Claude: ${e.message}`, 502);
    return fail(`The audit failed: ${e instanceof Error ? e.message : String(e)}`, 500);
  }
});
