#!/usr/bin/env python3
"""Creates mosaik-mcp's plans in Stripe (MCP Pro, MCP Agent; monthly and yearly, in euros) and the
MCP Agent launch coupon, and writes their price IDs into the licence server's private wrangler
config. Deploys nothing.

    python3 tools/stripe-mcp-prices.py [path/to/private-wrangler.toml] [--promo-until YYYY-MM-DD]

Asks for the Stripe secret key (live or test) without showing it. Safe to run again:
- a price is found by its lookup key (mosaik_<plan>), else a matching active price already on the
  product (made by hand in the dashboard) is adopted and given the lookup key, else one is made;
  a lookup key still held by an archived price is moved to the new one;
- the coupon MCPAGENT50X3 (-50 % for 3 months, MCP Agent only) is made once; one already there is
  checked and any difference is said.
--promo-until also writes MCP_PROMO (the launch offer, from today to that UTC day, both
included), the line the Worker reads; without it the line is printed for you to add.

The 7-day trial is set by the Worker at checkout, not here. For tests: STRIPE_API (another
address for Stripe's API) and STRIPE_SECRET (the key, instead of asking) are read when set.
"""
import datetime, getpass, json, os, re, shutil, sys, time, urllib.error, urllib.parse, urllib.request

PLANS = [  # (product, plan id, Worker variable, interval, amount in cents of EUR)
    ("Mosaik MCP Pro", "mcp_pro_monthly", "STRIPE_PRICE_MCP_PRO_MONTHLY", "month", 1200),
    ("Mosaik MCP Pro", "mcp_pro_yearly", "STRIPE_PRICE_MCP_PRO_YEARLY", "year", 12000),
    ("Mosaik MCP Agent", "mcp_agent_monthly", "STRIPE_PRICE_MCP_AGENT_MONTHLY", "month", 2500),
    ("Mosaik MCP Agent", "mcp_agent_yearly", "STRIPE_PRICE_MCP_AGENT_YEARLY", "year", 24000),
]
COUPON = "MCPAGENT50X3"
API = os.environ.get("STRIPE_API", "https://api.stripe.com").rstrip("/")


class StripeError(Exception):
    def __init__(self, code, text):
        super().__init__(f"{code} {text[:300]}" if code else text)
        self.code = code


def main(argv):
    args = [a for a in argv if not a.startswith("--")]
    until = None
    if "--promo-until" in argv:
        i = argv.index("--promo-until")
        until = argv[i + 1] if i + 1 < len(argv) else ""
        args = [a for a in args if a != until]
        if not re.match(r"^\d{4}-\d{2}-\d{2}$", until or ""):
            sys.exit("--promo-until takes a day, e.g. 2027-01-31")
    toml = args[0] if args else os.path.expanduser("~/mosaik/lab/secrets/license-wrangler.deploy-beta41.toml")
    if not os.path.isfile(toml):
        sys.exit(f"no config at {toml}")
    text = open(toml).read()
    if not re.search(r"^\[vars\]\s*$", text, re.M):
        sys.exit("no [vars] section in the config")
    key = os.environ.get("STRIPE_SECRET") or getpass.getpass("Stripe secret key (sk_live_… or sk_test_…, not shown): ")
    key = key.strip()
    if not re.match(r"^(sk|rk)_(live|test)_", key):
        sys.exit("that is not a Stripe secret key")
    mode = "live" if "_live_" in key else "test"

    def api(method, path, data=None):
        body = urllib.parse.urlencode(data or {}, doseq=True).encode() if data else None
        req = urllib.request.Request(API + path, data=body, method=method, headers={"Authorization": "Bearer " + key})
        try:
            return json.load(urllib.request.urlopen(req, timeout=60))
        except urllib.error.HTTPError as e:
            raise StripeError(e.code, e.read().decode(errors="replace"))

    def q(path, **params):
        return path + "?" + urllib.parse.urlencode(params, doseq=True)

    try:
        products, ids = {}, {}
        for name, plan, var, interval, amount in PLANS:
            lookup = f"mosaik_{plan}"
            found = api("GET", q("/v1/prices", **{"lookup_keys[]": lookup, "active": "true", "expand[]": "data.product"}))["data"]
            if found:
                price = found[0]
                prod = price["product"]["id"] if isinstance(price["product"], dict) else price["product"]
                products.setdefault(name, prod)
                if price["unit_amount"] != amount or price["currency"] != "eur" or (price.get("recurring") or {}).get("interval") != interval:
                    # Never sold at a price nobody chose: stop before anything is written.
                    raise StripeError(0, f"{lookup} ({price['id']}) is {price['unit_amount']} {price['currency']} a "
                                         f"{(price.get('recurring') or {}).get('interval')}, not {amount} eur a {interval}: archive it in Stripe "
                                         "(its lookup key then moves to a new price) and run again")
            else:
                if name not in products:
                    # An active product with this exact name (made here or by hand in the dashboard), else a new one.
                    same_name = [p for p in api("GET", q("/v1/products", active="true", limit=100))["data"] if p["name"] == name]
                    products[name] = same_name[0]["id"] if same_name else api("POST", "/v1/products", {
                        "name": name, "metadata[mosaik_plan]": name,
                        "description": "mosaik-mcp: your messaging for AI agents, run on your computer. Includes Mosaik App Premium."})["id"]
                # A matching price already on the product (made by hand) gets the lookup key instead of a new one;
                # an archived price still holding the key gives it up (transfer_lookup_key).
                same = [p for p in api("GET", q("/v1/prices", product=products[name], active="true", limit=100))["data"]
                        if p["currency"] == "eur" and p["unit_amount"] == amount
                        and (p.get("recurring") or {}).get("interval") == interval
                        and (p.get("recurring") or {}).get("interval_count", 1) == 1]
                if same:
                    price = api("POST", f"/v1/prices/{same[0]['id']}", {"lookup_key": lookup, "transfer_lookup_key": "true", "metadata[plan]": plan})
                    print(f"  {plan}: adopted the price made by hand")
                else:
                    price = api("POST", "/v1/prices", {
                        "product": products[name], "currency": "eur", "unit_amount": amount,
                        "recurring[interval]": interval, "lookup_key": lookup, "transfer_lookup_key": "true",
                        "metadata[plan]": plan})
            ids[var] = price["id"]
            print(f"  {plan}: {price['id']} ({amount / 100:.2f} EUR / {interval}, {mode})")

        # Launch offer: -50 % on MCP Agent for its first 3 months (monthly plan), a coupon the Worker applies at
        # checkout while MCP_PROMO runs. Nothing is applied until the Worker is configured and deployed.
        agent = products["Mosaik MCP Agent"]
        try:
            c = api("GET", q(f"/v1/coupons/{COUPON}", **{"expand[]": "applies_to"}))
            wrong = []
            if c.get("percent_off") != 50:
                wrong.append(f"{c.get('percent_off')} % off")
            if c.get("duration") != "repeating" or c.get("duration_in_months") != 3:
                wrong.append(f"duration {c.get('duration')} {c.get('duration_in_months') or ''}".strip())
            if (c.get("applies_to") or {}).get("products") != [agent]:
                wrong.append(f"products {(c.get('applies_to') or {}).get('products')} (MCP Agent is {agent})")
            if not c.get("valid", True):
                wrong.append("no longer valid")
            print(f"  coupon {COUPON}: already there" + (f", but: {'; '.join(wrong)}. Fix it in Stripe (a coupon can't be changed: delete and run again)" if wrong else " (-50 % for 3 months, MCP Agent only)"))
        except StripeError as e:
            if e.code != 404:
                raise
            api("POST", "/v1/coupons", {"id": COUPON, "name": "MCP Agent launch: -50% for 3 months",
                                        "percent_off": 50, "duration": "repeating", "duration_in_months": 3,
                                        "applies_to[products][0]": agent})
            print(f"  coupon {COUPON}: created (-50 % for 3 months, MCP Agent only)")
    except StripeError as e:
        sys.exit(f"Stripe: {e}\nNothing was written to the config.")
    except urllib.error.URLError as e:
        sys.exit(f"Stripe can't be reached: {e.reason}\nNothing was written to the config.")

    promo = json.dumps({"coupon": COUPON, "plans": ["mcp_agent_monthly"], "from": datetime.datetime.now(datetime.timezone.utc).date().isoformat(),
                        "until": until or "2027-01-31", "name": "launch",
                        "title": {"en": "Launch offer", "fr": "Offre de lancement"}}, ensure_ascii=False)
    lines = {var: f'{var} = "{pid}"' for var, pid in ids.items()}
    if until:
        lines["MCP_PROMO"] = f"MCP_PROMO = '{promo}'"
    backup = f"{toml}.bak-{time.strftime('%Y-%m-%d-%H%M%S')}-mcp"
    shutil.copy2(toml, backup)
    for var, line in lines.items():
        if re.search(rf"^{var}\s*=", text, re.M):
            text = re.sub(rf"^{var}\s*=.*$", lambda _: line, text, flags=re.M)
        else:
            text = re.sub(r"^\[vars\]\s*$", lambda _: "[vars]\n" + line, text, count=1, flags=re.M)
    open(toml, "w").write(text)
    print(f"\nWritten to {toml} (backup {backup}). Nothing deployed.")
    if not until:
        print(f"The launch offer runs once this line is in [vars] (dates to choose):\nMCP_PROMO = '{promo}'")


if __name__ == "__main__":
    main(sys.argv[1:])
