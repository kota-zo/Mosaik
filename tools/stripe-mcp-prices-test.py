#!/usr/bin/env python3
"""tools/stripe-mcp-prices.py against a stand-in for Stripe's API (nothing real is reached):

    python3 -I tools/stripe-mcp-prices-test.py

Plays: a fresh account (2 products, 4 prices, the coupon for MCP Agent only, the 4 IDs in the
config), the same run again (nothing new), prices made by hand in the dashboard (adopted, their
lookup key moved from an archived price), a coupon that differs (said, not changed), --promo-until
(MCP_PROMO written), and Stripe refusing the key (nothing written).
"""
import json, os, re, subprocess, sys, tempfile, threading, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "stripe-mcp-prices.py")


class Stripe:
    def __init__(self):
        self.products, self.prices, self.coupons, self.calls, self.n, self.refuse = {}, {}, {}, [], 0, False

    def id(self, p):
        self.n += 1
        return f"{p}_{self.n}"

    def handle(self, method, path, query, form):
        self.calls.append((method, path, form))
        if self.refuse:
            return 401, {"error": {"message": "Invalid API Key provided"}}
        if method == "GET" and path == "/v1/prices":
            ps = [p for p in self.prices.values() if (query.get("active") != ["true"] or p["active"])]
            if "lookup_keys[]" in query:
                ps = [p for p in ps if p.get("lookup_key") in query["lookup_keys[]"]]
            if "product" in query:
                ps = [p for p in ps if p["product"] == query["product"][0]]
            if "data.product" in query.get("expand[]", []):
                ps = [{**p, "product": self.products[p["product"]]} for p in ps]
            return 200, {"data": ps}
        if method == "GET" and path == "/v1/products":
            return 200, {"data": [p for p in self.products.values() if p["active"]]}
        if method == "POST" and path == "/v1/products":
            p = {"id": self.id("prod"), "name": form["name"], "active": True}
            self.products[p["id"]] = p
            return 200, p
        if method == "POST" and path == "/v1/prices":
            return 200, self.new_price(form["product"], int(form["unit_amount"]), form["recurring[interval]"], form.get("lookup_key"), form.get("transfer_lookup_key") == "true")
        m = re.match(r"^/v1/prices/(\w+)$", path)
        if method == "POST" and m:
            p = self.prices[m[1]]
            if form.get("lookup_key"):
                if not self.take_key(form["lookup_key"], form.get("transfer_lookup_key") == "true", p["id"]):
                    return 400, {"error": {"message": "lookup_key already in use"}}
                p["lookup_key"] = form["lookup_key"]
            return 200, p
        m = re.match(r"^/v1/coupons/(\w+)$", path)
        if method == "GET" and m:
            c = self.coupons.get(m[1])
            return (200, c) if c else (404, {"error": {"message": "No such coupon"}})
        if method == "POST" and path == "/v1/coupons":
            c = {"id": form["id"], "percent_off": int(form["percent_off"]), "duration": form["duration"], "duration_in_months": int(form["duration_in_months"]),
                 "applies_to": {"products": [form["applies_to[products][0]"]]}, "valid": True}
            self.coupons[c["id"]] = c
            return 200, c
        return 404, {"error": {"message": "unknown"}}

    def take_key(self, key, transfer, owner):
        held = [p for p in self.prices.values() if p.get("lookup_key") == key and p["id"] != owner]
        if held and not transfer:
            return False
        for p in held:
            p["lookup_key"] = None
        return True

    def new_price(self, product, amount, interval, key=None, transfer=False, active=True):
        p = {"id": self.id("price"), "product": product, "unit_amount": amount, "currency": "eur", "recurring": {"interval": interval, "interval_count": 1}, "active": active, "lookup_key": None}
        if key:
            if not self.take_key(key, transfer, p["id"]):
                return {"error": "lookup_key already in use"}
            p["lookup_key"] = key
        self.prices[p["id"]] = p
        return p


def serve(stripe):
    class H(BaseHTTPRequestHandler):
        def go(self, method):
            u = urllib.parse.urlparse(self.path)
            n = int(self.headers.get("content-length") or 0)
            form = dict(urllib.parse.parse_qsl(self.rfile.read(n).decode())) if n else {}
            code, body = stripe.handle(method, u.path, urllib.parse.parse_qs(u.query), form)
            b = json.dumps(body).encode()
            self.send_response(code)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(b)))
            self.end_headers()
            self.wfile.write(b)

        def do_GET(self):
            self.go("GET")

        def do_POST(self):
            self.go("POST")

        def log_message(self, *a):
            pass

    s = ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s


def run(port, toml, *extra):
    env = {**os.environ, "STRIPE_API": f"http://127.0.0.1:{port}", "STRIPE_SECRET": "sk_test_standin", "PYTHONDONTWRITEBYTECODE": "1"}
    return subprocess.run([sys.executable, "-I", SCRIPT, toml, *extra], env=env, capture_output=True, text=True, timeout=60)


def config(d):
    p = os.path.join(d, "license.toml")
    open(p, "w").write('name = "omnichat-license"\n\n[vars]\nORIGIN = "https://example.test"\nSTRIPE_PRICE_MCP_PRO_MONTHLY = "price_old"\n')
    return p


passed = 0


def check(name, fn):
    global passed
    try:
        fn()
        passed += 1
        print(f"ok   {name}")
    except AssertionError as e:
        print(f"FAIL {name}\n     {e}")


def main():
    with tempfile.TemporaryDirectory() as d:
        stripe = Stripe()
        s = serve(stripe)
        port = s.server_address[1]
        toml = config(d)

        def fresh():
            r = run(port, toml)
            assert r.returncode == 0, r.stdout + r.stderr
            assert len(stripe.products) == 2 and len(stripe.prices) == 4, (stripe.products, stripe.prices)
            agent = next(p["id"] for p in stripe.products.values() if p["name"] == "Mosaik MCP Agent")
            assert stripe.coupons["MCPAGENT50X3"]["applies_to"]["products"] == [agent]
            assert stripe.coupons["MCPAGENT50X3"]["duration_in_months"] == 3 and stripe.coupons["MCPAGENT50X3"]["percent_off"] == 50
            text = open(toml).read()
            for plan, var, amount in [("mcp_pro_monthly", "STRIPE_PRICE_MCP_PRO_MONTHLY", 1200), ("mcp_agent_yearly", "STRIPE_PRICE_MCP_AGENT_YEARLY", 24000)]:
                pid = next(p["id"] for p in stripe.prices.values() if p["lookup_key"] == f"mosaik_{plan}")
                assert stripe.prices[pid]["unit_amount"] == amount
                assert f'{var} = "{pid}"' in text, text
            assert "price_old" not in text and text.count("STRIPE_PRICE_MCP_PRO_MONTHLY") == 1
            assert "MCP_PROMO" not in text and "MCP_PROMO = '" in r.stdout, "the offer's line printed, not written"
            assert any(f.startswith("license.toml.bak-") for f in os.listdir(d)), "a backup"

        def again():
            before = (len(stripe.products), len(stripe.prices), len(stripe.coupons))
            start = len(stripe.calls)
            r = run(port, toml)
            assert r.returncode == 0, r.stdout + r.stderr
            assert (len(stripe.products), len(stripe.prices), len(stripe.coupons)) == before
            assert not any(m == "POST" for m, _, _ in stripe.calls[start:]), "nothing created or changed"
            assert len(stripe.calls) - start == 5, "4 prices by their key and the coupon"
            assert "already there (-50 % for 3 months, MCP Agent only)" in r.stdout

        check("a fresh account: 2 products, 4 prices, the coupon for MCP Agent only, the IDs in the config", fresh)
        check("run again: nothing new", again)

        def by_hand():
            st = Stripe()
            s2 = serve(st)
            pro = st.handle("POST", "/v1/products", {}, {"name": "Mosaik MCP Pro"})[1]["id"]
            agent = st.handle("POST", "/v1/products", {}, {"name": "Mosaik MCP Agent"})[1]["id"]
            hand = st.new_price(agent, 2500, "month")
            # An archived price still holds the lookup key.
            old = st.new_price(agent, 2000, "month", key="mosaik_mcp_agent_monthly", active=False)
            st.coupons["MCPAGENT50X3"] = {"id": "MCPAGENT50X3", "percent_off": 40, "duration": "repeating", "duration_in_months": 3, "applies_to": {"products": [agent]}, "valid": True}
            t2 = config(tempfile.mkdtemp(dir=d))
            r = run(s2.server_address[1], t2, "--promo-until", "2027-01-31")
            assert r.returncode == 0, r.stdout + r.stderr
            assert st.prices[hand["id"]]["lookup_key"] == "mosaik_mcp_agent_monthly", "adopted"
            assert st.prices[old["id"]]["lookup_key"] is None, "the key moved from the archived price"
            assert len(st.products) == 2 and pro in st.products
            assert f'STRIPE_PRICE_MCP_AGENT_MONTHLY = "{hand["id"]}"' in open(t2).read()
            assert "but: 40 % off" in r.stdout and st.coupons["MCPAGENT50X3"]["percent_off"] == 40, "said, not changed"
            m = re.search(r"^MCP_PROMO = '(.*)'$", open(t2).read(), re.M)
            assert m, open(t2).read()
            promo = json.loads(m[1])
            assert promo["coupon"] == "MCPAGENT50X3" and promo["plans"] == ["mcp_agent_monthly"] and promo["until"] == "2027-01-31" and promo["name"] == "launch"
            s2.shutdown()

        def refused():
            stripe.refuse = True
            start = len(stripe.calls)
            t3 = config(tempfile.mkdtemp(dir=d))
            before = open(t3).read()
            r = run(port, t3)
            stripe.refuse = False
            assert r.returncode != 0 and "Invalid API Key" in r.stderr and "Nothing was written" in r.stderr, r.stdout + r.stderr
            assert open(t3).read() == before
            assert not any(f.startswith("license.toml.bak-") for f in os.listdir(os.path.dirname(t3))), "no backup either"
            assert not any(m == "POST" for m, _, _ in stripe.calls[start:]), "nothing created on an error"

        def wrong_amount():
            st = Stripe()
            s3 = serve(st)
            agent = st.handle("POST", "/v1/products", {}, {"name": "Mosaik MCP Agent"})[1]["id"]
            st.new_price(agent, 1999, "month", key="mosaik_mcp_agent_monthly")
            t4 = config(tempfile.mkdtemp(dir=d))
            before = open(t4).read()
            r = run(s3.server_address[1], t4)
            assert r.returncode != 0 and "not 2500 eur a month" in r.stderr and "Nothing was written" in r.stderr, r.stdout + r.stderr
            assert open(t4).read() == before
            s3.shutdown()

        check("prices made by hand: adopted (the key moved from an archived price); a coupon that differs is said; --promo-until writes MCP_PROMO", by_hand)
        check("Stripe refuses the key: nothing created, nothing written", refused)
        check("a price already there at another amount: said, nothing written", wrong_amount)
        s.shutdown()
    total = 5
    print(f"\n{passed} passed" + ("" if passed == total else ", some FAILED"))
    sys.exit(0 if passed == total else 1)


if __name__ == "__main__":
    main()
