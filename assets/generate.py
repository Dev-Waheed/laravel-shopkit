import os, html
OUT = os.path.dirname(os.path.abspath(__file__))
NAVY = "#111827"; INK = "#1F2937"; MUTED = "#6B7280"; LINE = "#D1D5DB"
AMBER = "#F59E0B"; TEAL = "#0D9488"; INDIGO = "#4F46E5"; ROSE = "#E11D48"; BG = "#FFFFFF"; SOFT = "#F9FAFB"
FONT = "Inter, -apple-system, 'Segoe UI', Helvetica, Arial, sans-serif"
MONO = "'JetBrains Mono', 'SFMono-Regular', Menlo, Consolas, monospace"

def esc(t): return html.escape(t, quote=True)

def hexagon(cx, cy, r):
    import math
    pts = [(cx + r*math.cos(math.radians(60*i-30)), cy + r*math.sin(math.radians(60*i-30))) for i in range(6)]
    return " ".join(f"{x:.1f},{y:.1f}" for x,y in pts)

def logo_mark(cx, cy, s):
    """Hexagon (a nut: tools, Rust) holding an open box (a kit)."""
    r = 46*s
    out = [f'<polygon points="{hexagon(cx,cy,r)}" fill="{NAVY}" stroke="{AMBER}" stroke-width="{4*s:.1f}" stroke-linejoin="round"/>']
    # box: front face
    w, h = 40*s, 26*s
    x0, y0 = cx - w/2, cy - 4*s
    out.append(f'<rect x="{x0:.1f}" y="{y0:.1f}" width="{w:.1f}" height="{h:.1f}" rx="{3*s:.1f}" fill="none" stroke="#FFFFFF" stroke-width="{4*s:.1f}" stroke-linejoin="round"/>')
    # open lids
    out.append(f'<path d="M{x0:.1f},{y0:.1f} L{x0-8*s:.1f},{y0-12*s:.1f} M{x0+w:.1f},{y0:.1f} L{x0+w+8*s:.1f},{y0-12*s:.1f}" stroke="#FFFFFF" stroke-width="{4*s:.1f}" stroke-linecap="round"/>')
    # amber sparkle rising out of the box
    sy = y0 - 15*s; k = 9*s; q = 2.6*s
    out.append(f'<path d="M{cx:.1f},{sy-k:.1f} Q{cx+q:.1f},{sy-q:.1f} {cx+k:.1f},{sy:.1f} Q{cx+q:.1f},{sy+q:.1f} {cx:.1f},{sy+k:.1f} Q{cx-q:.1f},{sy+q:.1f} {cx-k:.1f},{sy:.1f} Q{cx-q:.1f},{sy-q:.1f} {cx:.1f},{sy-k:.1f} Z" fill="{AMBER}"/>')
    # amber band across the box
    out.append(f'<path d="M{x0+6*s:.1f},{y0+9*s:.1f} L{x0+w-6*s:.1f},{y0+9*s:.1f}" stroke="{AMBER}" stroke-width="{3.5*s:.1f}" stroke-linecap="round"/>')
    return "\n".join(out)

DARK = [  # light colour -> GitHub dark-theme colour, for the -dark diagram variants
    ("#1F2937", "#F0F6FC"), ("#6B7280", "#9198A1"), ("#F9FAFB", "#151B23"), ("#D1D5DB", "#3D444D"),
    ("#FFFBEB", "#2B2111"), ("#FFF1F2", "#2D1419"), ("#ECFDF5", "#0C2A21"), ("#FFFFFF", "#151B23"),
    ("#4F46E5", "#818CF8"), ("#0D9488", "#2DD4BF"), ("#059669", "#34D399"), ("#E11D48", "#FB7185"),
]

def dark(svg):
    import re
    svg = re.sub(r'(<rect width="\d+" height="\d+" rx="\d+") fill="#FFFFFF"', r'\1 fill="#0D1117"', svg, count=1)
    svg = re.sub(r'(<text[^>]*?)fill="#FFFFFF"', r'\1fill="#0D1117"', svg)
    svg = svg.replace('r="10" fill="#111827"', 'r="10" fill="#F0F6FC"')
    for a, b in DARK:
        svg = svg.replace(f'"{a}"', f'"{b}"')
    return svg

def write(name, w, h, body, bg=BG, title="", rx=16):
    svg = f'''<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="{esc(title)}">
<title>{esc(title)}</title>
<rect width="{w}" height="{h}" rx="{rx}" fill="{bg}"/>
{body}
</svg>
'''
    open(os.path.join(OUT, name), "w").write(svg)
    if name != "logo.svg":
        open(os.path.join(OUT, name.replace(".svg", "-dark.svg")), "w").write(dark(svg))

# ---------- logo ----------
write("logo.svg", 128, 128, logo_mark(64, 66, 1.15), bg="none", title="ShopKit logo")

# The banner and social preview are built by compose.py from the artwork in art/.

# ---------- helpers for diagrams ----------
def box(x, y, w, h, title, sub="", color=INDIGO, fill=SOFT):
    o = [f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="12" fill="{fill}" stroke="{color}" stroke-width="2"/>']
    ty = y + (h/2 - (8 if sub else -6))
    o.append(f'<text x="{x+w/2}" y="{ty:.0f}" text-anchor="middle" font-family="{FONT}" font-size="17" font-weight="700" fill="{INK}">{esc(title)}</text>')
    if sub:
        for i, line in enumerate(sub.split("\n")):
            o.append(f'<text x="{x+w/2}" y="{ty+22+i*18:.0f}" text-anchor="middle" font-family="{FONT}" font-size="13" fill="{MUTED}">{esc(line)}</text>')
    return "\n".join(o)

def arrow(x1, y1, x2, y2, label="", color=MUTED, dashed=False, lx=None, ly=None, anchor="middle"):
    d = ' stroke-dasharray="6 5"' if dashed else ""
    o = [f'<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{color}" stroke-width="2"{d} marker-end="url(#arrow)"/>']
    if label:
        lx = (x1+x2)/2 if lx is None else lx
        ly = (y1+y2)/2 - 8 if ly is None else ly
        o.append(f'<text x="{lx:.0f}" y="{ly:.0f}" text-anchor="{anchor}" font-family="{FONT}" font-size="13" fill="{INK}">{esc(label)}</text>')
    return "\n".join(o)

DEFS = f'''<defs><marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="{MUTED}"/></marker></defs>'''

def heading(text, w):
    return f'<text x="{w/2}" y="40" text-anchor="middle" font-family="{FONT}" font-size="22" font-weight="800" fill="{INK}">{esc(text)}</text>'

# ---------- architecture ----------
W, H = 1000, 580
b = [DEFS, heading("How ShopKit fits together", W)]
b.append(box(40, 80, 280, 90, "Your Laravel Rust app", "handlers · jobs · commands", color=INK, fill="#FFFFFF"))
b.append(box(40, 230, 280, 120, "laravel-shopkit", "extractors · routes · webhooks\nmigrations · commands · hooks", color=INDIGO))
b.append(box(40, 410, 280, 120, "shopkit-core", "session tokens · token exchange\nGraphQL · REST · billing · HMAC", color=TEAL))
b.append(box(680, 80, 280, 90, "Database + queue", "shopkit_* tables · queued handlers", color=MUTED, fill="#FFFFFF"))
b.append(box(680, 230, 280, 120, "Extensions", "admin · checkout · customer accounts\nPOS · theme · pixels · Flow", color=AMBER, fill="#FFFBEB"))
b.append(box(680, 410, 280, 120, "Shopify", "Admin API · OAuth\nwebhooks · App Bridge", color="#059669", fill="#ECFDF5"))
b.append(arrow(180, 170, 180, 228, "uses", lx=196, ly=204, anchor="start"))
b.append(arrow(180, 350, 180, 408, "builds on", lx=196, ly=384, anchor="start"))
b.append(arrow(322, 250, 678, 140, "tokens, receipts, jobs", lx=500, ly=178))
b.append(arrow(678, 285, 322, 285, "fetch + session token", lx=500, ly=276, dashed=True))
b.append(arrow(678, 430, 322, 330, "webhooks, session tokens", lx=470, ly=362))
b.append(arrow(322, 485, 678, 485, "API calls, token exchange", lx=500, ly=476))
b.append(f'<text x="{W/2}" y="565" text-anchor="middle" font-family="{FONT}" font-size="13" fill="{MUTED}">shopkit-testing replaces Shopify with FakeShopify in tests</text>')
write("architecture.svg", W, H, "\n".join(b), title="ShopKit architecture")

# ---------- sequence diagram helper ----------
def sequence(name, title, actors, steps, note=""):
    W = 1000
    col = W / len(actors)
    xs = [col*i + col/2 for i in range(len(actors))]
    H = 150 + len(steps)*52 + (40 if note else 0)
    b = [DEFS, heading(title, W)]
    for x, (a, c) in zip(xs, actors):
        b.append(f'<rect x="{x-85}" y="62" width="170" height="40" rx="10" fill="{SOFT}" stroke="{c}" stroke-width="2"/>')
        b.append(f'<text x="{x}" y="88" text-anchor="middle" font-family="{FONT}" font-size="15" font-weight="700" fill="{INK}">{esc(a)}</text>')
        b.append(f'<line x1="{x}" y1="102" x2="{x}" y2="{H-30-(40 if note else 0)}" stroke="{LINE}" stroke-width="2" stroke-dasharray="4 4"/>')
    y = 140
    for i, (f, t, label, *opt) in enumerate(steps):
        dashed = bool(opt and opt[0])
        x1, x2 = xs[f], xs[t]
        if f == t and x1 > W * 0.75:
            b.append(f'<path d="M{x1},{y-6} h-60 v22 h58" fill="none" stroke="{MUTED}" stroke-width="2" marker-end="url(#arrow)"/>')
            b.append(f'<text x="{x1-70}" y="{y+10}" text-anchor="end" font-family="{FONT}" font-size="13" fill="{INK}">{esc(label)}</text>')
        elif f == t:
            b.append(f'<path d="M{x1},{y-6} h60 v22 h-58" fill="none" stroke="{MUTED}" stroke-width="2" marker-end="url(#arrow)"/>')
            b.append(f'<text x="{x1+70}" y="{y+10}" font-family="{FONT}" font-size="13" fill="{INK}">{esc(label)}</text>')
        else:
            pad = 6 if x2 > x1 else -6
            b.append(arrow(x1, y, x2 - pad, y, label, dashed=dashed, ly=y-8))
        b.append(f'<circle cx="{min(x1,x2)-16 if f!=t else (x1+16 if x1 > W*0.75 else x1-16)}" cy="{y-4}" r="10" fill="{NAVY}"/><text x="{min(x1,x2)-16 if f!=t else (x1+16 if x1 > W*0.75 else x1-16)}" y="{y}" text-anchor="middle" font-family="{FONT}" font-size="11" font-weight="700" fill="#FFFFFF">{i+1}</text>')
        y += 52
    if note:
        b.append(f'<text x="{W/2}" y="{H-24}" text-anchor="middle" font-family="{FONT}" font-size="13" fill="{MUTED}">{esc(note)}</text>')
    write(name, W, H, "\n".join(b), title=title)

sequence("auth-flow.svg", "Embedded app: first load and API calls",
    [("Shopify admin", "#059669"), ("Browser (App Bridge)", INDIGO), ("ShopKit", TEAL), ("Shopify OAuth", "#059669")],
    [(0,1,"loads app URL with id_token"),
     (1,2,"GET /?embedded=1&id_token=…"),
     (2,2,"EmbeddedPage verifies the token"),
     (2,3,"token exchange (expiring=1)"),
     (3,2,"offline token + refresh token", True),
     (2,1,"HTML shell (frame-ancestors)", True),
     (1,2,"fetch /api/… with Bearer token"),
     (2,1,"VerifiedShop → JSON", True)],
    note="A stale or missing token gets 401 + retry header (fetch) or the bounce page (page loads)")

sequence("webhook-flow.svg", "Webhook delivery",
    [("Shopify", "#059669"), ("ShopKit endpoint", TEAL), ("Database", MUTED), ("Queue worker", INDIGO)],
    [(0,1,"POST /api/shopkit/webhooks"),
     (1,1,"HMAC over raw body (401 if bad)"),
     (1,2,"insert receipt (unique webhook ID)"),
     (2,1,"duplicate? → 200, stop", True),
     (1,1,"built-in effects (uninstall, redact…)"),
     (1,3,"dispatch ProcessWebhook"),
     (1,0,"200 within seconds", True),
     (3,3,"run your on_webhook handlers")],
    note="Handlers that fail are retried by the queue; the receipt is marked failed")

sequence("billing-flow.svg", "Legacy billing: subscribe and return",
    [("Your frontend", INDIGO), ("ShopKit", TEAL), ("Shopify", "#059669")],
    [(0,1,"GET /api/shopkit/billing/subscribe?plan=Pro"),
     (1,2,"appSubscriptionCreate (state in returnUrl)"),
     (1,0,"{ confirmation_url }", True),
     (0,2,"open(url, '_top') — merchant approves"),
     (2,1,"GET /billing/return?state=…&charge_id=…"),
     (1,1,"verify signed state → shop + plan"),
     (1,2,"fetch the charge with that shop's token"),
     (1,0,"ACTIVE + same plan → record, open app", True)],
    note="With Shopify App Pricing, Subscribed / require_plan only check the active subscription")

# ---------- token lifecycle ----------
W, H = 1000, 380
b = [DEFS, heading("Offline token lifecycle", W)]
b.append(box(30, 90, 190, 90, "Install", "token exchange\nor auth code", color=TEAL))
b.append(box(270, 90, 190, 90, "Expiring token", "access ~1 hour\nrefresh ~90 days", color=INDIGO))
b.append(box(510, 90, 190, 90, "Refresh", "5 min before expiry\none per shop at a time", color=INDIGO))
b.append(box(750, 90, 220, 90, "Renew dormant shops", "shopkit:refresh-tokens\n(daily schedule)", color=AMBER, fill="#FFFBEB"))
b.append(arrow(220, 135, 268, 135))
b.append(arrow(460, 135, 508, 135))
b.append(f'<path d="M605,180 v40 h-240 v-38" fill="none" stroke="{MUTED}" stroke-width="2" marker-end="url(#arrow)"/>')
b.append(f'<text x="485" y="240" text-anchor="middle" font-family="{FONT}" font-size="13" fill="{INK}">new access + refresh token (compare-and-swap save)</text>')
b.append(arrow(700, 135, 748, 135))
b.append(box(30, 270, 300, 80, "Legacy token", "migrated on first use or by\nshopkit:migrate-tokens", color=MUTED, fill="#FFFFFF"))
b.append(arrow(180, 270, 300, 184, ""))
b.append(box(400, 270, 270, 80, "app/uninstalled", "tokens deleted, shop marked", color=ROSE, fill="#FFF1F2"))
b.append(box(700, 270, 270, 80, "Refresh token expired", "re-authorized on next admin load", color=ROSE, fill="#FFF1F2"))
write("token-lifecycle.svg", W, H, "\n".join(b), title="Offline token lifecycle")
print("ok")
