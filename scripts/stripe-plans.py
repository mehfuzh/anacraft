#!/usr/bin/env python3
"""Bring Stripe down to the one plan: Anacrafter, $2.99 a month.

For a while Anacraft sold three plans — Basic at $2.99, Pro at $5.99 and Elite
at $9.99 — each with its own monthly price and Payment Link on the same
product. Now the $2.99 plan includes everything, and this script retires the
other two:

    1. checks the Basic link (`SUBSCRIBE_URL` in src/main.rs) is live and on
       the $2.99 price
    2. deactivates the Pro and Elite Payment Links, so nobody new can buy them
       (Stripe shows its own "no longer available" page for an inactive link)
    3. lists who is still subscribed at $5.99 or $9.99 and prints the
       `stripe-migrate-subscribers.py` commands that move them onto $2.99
    4. archives the $5.99 and $9.99 prices once nobody is left on them

Archiving a price never touches a subscription already on it, but it is done
last anyway, so the migration in step 3 still has both ids to work with.

    STRIPE_SECRET_KEY=sk_live_... python3 scripts/stripe-plans.py            # dry run
    STRIPE_SECRET_KEY=sk_live_... python3 scripts/stripe-plans.py --apply

Dry run by default. Re-running after everything is retired changes nothing.
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from stripe_api import call, each, money  # noqa: E402

# The link `craft subscribe` and the pricing page open. Keep in step with
# SUBSCRIBE_URL in src/main.rs and the button on docs/pricing.html.
CURRENT_LINK = "https://buy.stripe.com/3cIdR93sU4SbfECab79MY02"

# The one plan, in minor units.
KEEP_CENTS = 299

# The retired plans: the metadata tag the old version of this script stamped
# on their links, and the amount their prices charge.
RETIRED = {"pro": 599, "elite": 999}

LIVE = {"active", "trialing", "past_due"}

APPLY = "--apply" in sys.argv


def basic_link():
    for link in each("payment_links", {"expand[]": "data.line_items"}):
        if link["url"].rstrip("/") == CURRENT_LINK.rstrip("/"):
            return link
    sys.exit(
        f"\n  no payment link on this account has the URL {CURRENT_LINK}.\n"
        "  this is not the account anacraft sells from — nothing was changed.\n"
    )


def monthly_prices(product):
    """amount → [price], monthly USD prices on the product, live or archived."""
    found = {}
    for price in each("prices", {"product": product}):
        if (price.get("recurring") or {}).get("interval") != "month":
            continue
        if price.get("currency") != "usd" or not price.get("unit_amount"):
            continue
        found.setdefault(price["unit_amount"], []).append(price)
    return found


def live_subscriptions(price_id):
    return [
        s for s in each("subscriptions", {"price": price_id, "status": "all"})
        if s["status"] in LIVE
    ]


def main():
    link = basic_link()
    keep = link["line_items"]["data"][0]["price"]
    product = keep["product"]
    print(f"\n  product   {product}")
    print(f"  keep      {keep['id']}  {money(keep['unit_amount'], keep['currency'])}/month"
          f"  {link['url']}  active={str(link['active']).lower()}")
    if keep["unit_amount"] != KEEP_CENTS:
        sys.exit(f"\n  the Basic link charges {money(keep['unit_amount'], keep['currency'])}, "
                 f"not {money(KEEP_CENTS, 'usd')} — stopping before changing anything\n")
    if not link["active"]:
        print("  !         the Basic link is inactive — nobody can subscribe until it is"
              " reactivated in the dashboard")

    # Stripe will not archive a product's default price, so the plan that
    # stays has to be the default before a retired one can go.
    current_default = call("GET", f"products/{product}").get("default_price")
    if current_default != keep["id"]:
        if APPLY:
            call("POST", f"products/{product}", {"default_price": keep["id"]})
            print(f"  default   {current_default} → {keep['id']}")
        else:
            print(f"  default   {current_default} → {keep['id']} (dry run)")

    # 2. the links
    print()
    for retired_link in each("payment_links"):
        plan = (retired_link.get("metadata") or {}).get("plan")
        if plan not in RETIRED:
            continue
        if not retired_link["active"]:
            print(f"  {plan:<6} link  {retired_link['url']}  already inactive")
            continue
        if APPLY:
            call("POST", f"payment_links/{retired_link['id']}", {"active": "false"})
            print(f"  {plan:<6} link  {retired_link['url']}  deactivated")
        else:
            print(f"  {plan:<6} link  {retired_link['url']}  would be deactivated")

    # 3 + 4. the prices and who is on them
    prices = monthly_prices(product)
    waiting = []
    print()
    for plan, cents in RETIRED.items():
        for price in prices.get(cents, []):
            subs = live_subscriptions(price["id"])
            label = f"{plan:<6} price {price['id']}  {money(cents, 'usd')}/month"
            if subs:
                waiting.append((plan, price["id"], len(subs)))
                print(f"  {label}  {len(subs)} live subscriber(s) — not archived yet")
                continue
            if not price["active"]:
                print(f"  {label}  already archived")
            elif APPLY:
                call("POST", f"prices/{price['id']}", {"active": "false"})
                print(f"  {label}  archived")
            else:
                print(f"  {label}  would be archived")

    if waiting:
        print("\n  move them onto the $2.99 price (dry run first, then add --apply):\n")
        for plan, price_id, count in waiting:
            print(f"    python3 scripts/stripe-migrate-subscribers.py "
                  f"--from {price_id} --to {keep['id']}      # {count} on {plan}")
        print("\n  then re-run this script to archive the emptied prices. The webhook")
        print("  records the new amount, which the tiers migration reads as basic.")

    if not APPLY:
        print("\n  dry run — nothing was changed. Re-run with --apply.\n")
    else:
        print()


if __name__ == "__main__":
    main()
