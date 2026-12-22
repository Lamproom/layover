#!/usr/bin/env python3
"""Writes docs/assets/hero.svg: the README's animated hero.

A 23 second loop on the suite's desk, the same Tuesday afternoon every
Lamproom hero shows, under the real waybar. A terminal has just run
`layover wear` on the two hacks up next, and both pass. A click on
Layover's moon springs the drawer out of it: Now with the idle line to
scale, Hacks as a gallery of pictures with a star and a switch each,
History with today as a strip and what the line did and why. Back on Now,
Start saver now closes the drawer and the saver fades in over the whole
screen, the bar too: Night Mail's train crosses the hills under a climbing
moon, then the saver hands off through black to Signal Lamps. A nudge of
the mouse ends it at once. `layover hold 1h` turns the moon red with "1h"
beside it; `layover release` turns it dim again.

The bar, the drawer's look and the desk come from dot-files' herokit
(docs/bar/herokit, beside this checkout; DOT_FILES=<dir> points elsewhere):
the bar is drawn from the real waybar config, the drawer's sizes and colors
from bar-anchor's look.css and palette.rs and from this repo's
crates/layover-board/src/style.css. The drawer below is built widget for
widget the way crates/layover-board builds it (drawer.rs, hacks.rs, rail.rs,
day.rs), for one saved snapshot, so the hero and the drawer change together.
Its pictures are the drawer's own thumbnails (`layover thumbs`, on a 32:9
desk), kept small in docs/assets/thumbs. dot-files' desktop tour runs the
part above the panel mark to show this drawer in its own hero.

Pure CSS animation inside the SVG, so GitHub plays it in an <img>. With
reduced motion it is a still of the drawer open on Now.

    python3 docs/assets/hero.py
"""

import base64
import math
import os
import sys
from pathlib import Path

sys.dont_write_bytecode = True  # leave no __pycache__ in dot-files
if "herokit" not in sys.modules:  # dot-files' build.py has it loaded already
    sys.path[:0] = [p for p in [os.environ.get("HEROKIT") or os.path.expanduser("~/Sites/herokit"), os.path.join(os.environ.get("DOT_FILES", os.path.expanduser("~/Sites/dot-files")), "docs/bar")] if os.path.isdir(p)]
import herokit as kit  # noqa: E402
from herokit.ui import REG, Ctx, Widget, line_height, svg_text, text_width  # noqa: E402

APP = Path(__file__).resolve().parents[2]
THUMBS = Path(__file__).resolve().with_name("thumbs")

# ---------------------------------------------------------------- the drawer
# crates/layover-board, widget for widget. The look is bar-anchor's with
# Layover's own stylesheet on top, as the drawer loads it.

LOOK = kit.Look(app_css=APP / "crates/layover-board/src/style.css")
DRAWER_W = 420  # drawer.width, as config.rs ships it
MAX_H = round(0.85 * 1080)  # drawer.max_height of the desk's 1080 px
MOON = "\U000f0594"  # layover_core::lamp::MOON
# The thumbnails' shape: `layover thumbs` draws 384x108 stills of the
# desk it runs on, a 32:9 one here.
THUMB_W, THUMB_H = 384, 108

# The snapshot the drawer shows: shipped config, with Frost Aurora switched
# out of the rotation and Signal Lamps starred. It is Tuesday at 14:32, back
# from lunch, where the saver ran, the screens went dark and locked.
SUMMARY = "Saver after 15m \u00b7 lock with the dark \u00b7 screens off after 1h"
UP_NEXT = ["night-mail", "signal-lamps", "starfield", "menger-vault"]
NAMES = {"night-mail": "Night Mail", "frost-aurora": "Frost Aurora", "signal-lamps": "Signal Lamps",
         "starfield": "Starfield", "menger-vault": "Menger Vault"}
# How many more cards the gallery holds below these, each as tall as one.
MORE_CARDS = 42
# The gallery's first cards: (id, family, weight). Below them the list
# runs on through all 47, past the drawer's height, and scrolls.
GALLERY = [("night-mail", "Field", "sometimes"), ("frost-aurora", "Field", "never"),
           ("signal-lamps", "Field", "often"), ("starfield", "Field", "sometimes"), ("menger-vault", "3D", "sometimes")]
COUNTS = {"all": 47, "on": 46, "off": 1, "starred": 1}
KINDS = ["Fields", "3D", "Growth", "Particles", "Lines", "Pictures", "Text"]
# Today, as shares of the day: dark overnight, a call that held the saver,
# lunch with the saver, the dark and the lock, then back at the desk.
DAY = [(0, 7 * 60 + 42, "dark"), (7 * 60 + 42, 10 * 60 + 15, "armed"), (10 * 60 + 15, 10 * 60 + 45, "held"),
       (10 * 60 + 45, 12 * 60 + 35, "armed"), (12 * 60 + 35, 13 * 60 + 20, "saver"),
       (13 * 60 + 20, 13 * 60 + 41, "dark"), (13 * 60 + 41, 14 * 60 + 32, "armed")]
NOW_MIN = 14 * 60 + 32
TODAY = "saver 45m \u00b7 held 30m \u00b7 dark 8h3m"
HISTORY = [
    ("13:41:07", "Screens on", "input came back", []),
    ("13:20:12", "Locked", "with the dark", []),
    ("13:20:12", "Screens off", "1h idle", []),
    ("12:35:12", "Saver started", "15m idle \u00b7 ran 45m",
     ["far-meridian", "hive-wire", "gear-train", "departure-board", "cipher-rain"]),
    ("10:15:40", "The saver held", "a microphone is recording", []),
    ("07:42:18", "Screens on", "input came back", []),
]
HINTS = [("1-3", "tabs"), ("n", "start"), ("h", "hold"), ("+\u2212", "15m"), ("r", "release"), ("Esc", "")]

_ids = [0]


def uid(prefix: str) -> str:
    _ids[0] += 1
    return f"lo-{prefix}{_ids[0]}"


def thumb_href(hack: str) -> str:
    return "data:image/jpeg;base64," + base64.b64encode((THUMBS / f"{hack}.jpg").read_bytes()).decode()


def font_size(ctx, path) -> float:
    return ctx.look.style(*path).font_size


class Thumb(Widget):
    """thumbs::picture: a gtk::Picture of a hack's still, `.thumb`, as
    wide as it is given (its natural width is the texture's) and as tall
    as the still's shape makes it for that width, rounded up, and at least
    its size request; the content covers it. A gallery card's picture sits
    in an overlay that measures it without a width (`fit=False`): its size
    request alone sets its height there."""
    node = "picture"

    def __init__(self, hack: str, height: int, cls=(), *, width=-1, fit=True, **kw):
        super().__init__(["thumb", *([cls] if isinstance(cls, str) else cls)], size=(width, height), **kw)
        self.hack, self.fit = hack, fit

    def content_nat(self, ctx, path):
        return THUMB_W

    def content_min(self, ctx, path):
        return 0.0

    def content_h(self, ctx, path, w):
        # GTK hands out whole pixels: a picture 56.8 px wide is 57.
        return math.ceil(math.ceil(w - 1e-6) * THUMB_H / THUMB_W - 1e-6) if self.fit else 0.0

    def draw_content(self, ctx, path, x, y, w, h):
        r = ctx.look.style(*path).radius
        cid = uid("clip")
        ctx.out.append(f'<clipPath id="{cid}"><rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" '
                       f'rx="{r:g}"/></clipPath>')
        ctx.out.append(f'<image clip-path="url(#{cid})" x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" '
                       f'preserveAspectRatio="xMidYMid slice" href="{thumb_href(self.hack)}"/>')


class Rail(Widget):
    """rail.rs: the idle line to scale, 80 px high, its labels at 72% of
    the font (the idle mark's at 80%, bold), colored by the probes'
    classes. `margin_top` is the 6 px render_now gives it."""

    def __init__(self, stops, idle=0, counting=True, held=False, margin_top=6):
        super().__init__(["rail"], size=(-1, 80 + margin_top))
        self.stops, self.idle, self.counting, self.held, self.top = stops, idle, counting, held, margin_top

    def content_nat(self, ctx, path):
        return 360

    def content_min(self, ctx, path):
        return 120

    def draw_content(self, ctx, path, x, y, w, h):
        st = ctx.look.style(*path)
        fg = st.color
        held = ["held"] if self.held else []
        accent = ctx.look.style(*path, "label." + ".".join(["rail-accent", *held])).color
        dim = ctx.look.style(*path, "label.rail-dim").color
        hole = ctx.look.style(*path, "label.rail-hole").color
        # Pango takes the scaled size in points: 72% of 13 is 9.36 pt,
        # 12.5 px.
        small = int(st.font_size * 1024 * 0.72) / 1024 * 96 / 72
        y += self.top
        track = 26.0
        pad = 9.0
        span = max(1.0, w - 2 * pad)
        scale = max([m for m, _ in self.stops] or [15])

        def x_of(m):
            return x + pad + span * min(1.0, m / scale)

        o = ctx.out
        o.append(f'<rect x="{x + pad:.1f}" y="{y + track - 2:.1f}" width="{span:.1f}" height="4" '
                 f'{fg.with_alpha(0.14).paint()}/>')

        def dot(cx, color, r):
            o.append(f'<circle cx="{cx:.1f}" cy="{y + track:.1f}" r="{r:g}" {color.paint()}/>')
            o.append(f'<circle cx="{cx:.1f}" cy="{y + track:.1f}" r="{r - 2.5:g}" {hole.paint()}/>')

        dot(x + pad, dim, 5.0)
        for m, _ in self.stops:
            reached = self.idle >= m and self.counting
            dot(x_of(m), accent if reached else dim, 7.0)

        def text(s, tx, ty, align, color):
            tw = text_width(s, small)
            left = {"start": tx, "center": tx - tw / 2, "end": tx - tw}[align]
            left = min(max(left, x), x + max(0.0, w - tw))
            o.append(svg_text(left, ty + REG.ascent * small, s, small, color))

        below = y + track + 14
        text("0m", x + pad - 4, below + 13, "start", dim)
        for i, (m, name) in enumerate(self.stops):
            last = i + 1 == len(self.stops)
            tx = x + w - pad + 4 if last else x_of(m)
            align = "end" if last else "center"
            until = (f"in {mins(m - self.idle)}" if self.idle < m else "now") if self.counting else "held"
            text(name, tx, below, align, dim)
            text(mins(m), tx, below + 13, align, fg)
            text(until, tx, below + 26, align, dim)


class DayStrip(Widget):
    """day.rs: today as a strip 22 px high, rounded 5, each stretch in its
    state's color, the dark ones outlined, a line where now is."""

    def __init__(self, spans, now):
        super().__init__([], size=(-1, 22))
        self.spans, self.now = spans, now

    def content_nat(self, ctx, path):
        return 360

    def content_min(self, ctx, path):
        return 120

    def draw_content(self, ctx, path, x, y, w, h):
        def color(state):
            return ctx.look.style(*path, f"label.{state}").color

        cid = uid("day")
        o = ctx.out
        o.append(f'<clipPath id="{cid}"><rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="5"/>'
                 f'</clipPath><g clip-path="url(#{cid})">')
        o.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" {color("day-none").paint()}/>')
        edge = color("day-edge")
        for a, b, state in self.spans:
            sx = x + a * w
            sw = max(1.0, (b - a) * w)
            o.append(f'<rect x="{sx:.2f}" y="{y:.1f}" width="{sw:.2f}" height="{h:.1f}" {color("day-" + state).paint()}/>')
            if state == "dark" and sw > 3.0:
                o.append(f'<rect x="{sx + 0.75:.2f}" y="{y + 0.75:.1f}" width="{sw - 1.5:.2f}" height="{h - 1.5:.1f}" '
                         f'fill="none" {edge.paint("stroke")} stroke-width="1.5"/>')
        if self.now > 0:
            nx = min(x + self.now * w, x + w - 2)
            o.append(f'<rect x="{nx:.1f}" y="{y:.1f}" width="2" height="{h:.1f}" {color("day-now").paint()}/>')
        o.append("</g>")


class Switch(Widget):
    """A gtk::Switch: a pill 50x26 in GTK's default theme, the slider at
    the end it is switched to, colored by Layover's `switch` rules."""
    node = "switch"

    def __init__(self, on: bool):
        super().__init__([":checked"] if on else [], size=(50, 26), valign="center")
        self.on = on

    def draw(self, ctx, path, x, y, w, h):
        st = ctx.look.style(*path, self.css())
        sl = ctx.look.style(*path, self.css(), "slider")
        bw, bc = st.border
        r = h / 2
        ctx.out.append(f'<rect x="{x + bw / 2:.1f}" y="{y + bw / 2:.1f}" width="{w - bw:.1f}" height="{h - bw:.1f}" '
                       f'rx="{r - bw / 2:g}" {st.background.paint()} {bc.paint("stroke")} stroke-width="{bw:g}"/>')
        cx = x + w - r if self.on else x + r
        ctx.out.append(f'<circle cx="{cx:.1f}" cy="{y + r:.1f}" r="{r - 1:g}" {sl.background.paint()}/>')


class Star(kit.Button):
    """The star, a gtk::ToggleButton `.star` holding the text \u2606 or
    \u2605 at 17 px. Neither is in the embedded font, so the glyph is drawn
    as the fallback font draws it: a five-pointed star 9 px across."""

    def __init__(self, on: bool):
        super().__init__(kit.Space(size=(12, 23), hexpand=False), ["star"] + ([":checked"] if on else []),
                         valign="center")
        self.on = on

    def draw_content(self, ctx, path, x, y, w, h):
        c = ctx.look.style(*path).color
        cx, cy = x + w / 2, y + h / 2 + 0.5
        pts = " ".join(f"{cx + (4.6 if k % 2 == 0 else 1.9) * math.sin(k * math.pi / 5):.2f},"
                       f"{cy - (4.6 if k % 2 == 0 else 1.9) * math.cos(k * math.pi / 5):.2f}" for k in range(10))
        if self.on:
            ctx.out.append(f'<polygon points="{pts}" {c.paint()}/>')
        else:
            ctx.out.append(f'<polygon points="{pts}" fill="none" {c.paint("stroke")} stroke-width="1" '
                           'stroke-linejoin="round"/>')


class Search(Widget):
    """A gtk::SearchEntry: the search icon, then the placeholder."""
    node = "entry"

    def __init__(self, placeholder: str, **kw):
        super().__init__(**kw)
        self.placeholder = placeholder

    def content_nat(self, ctx, path):
        return 16 + 6 + text_width(self.placeholder, font_size(ctx, path))

    def content_min(self, ctx, path):
        return 16 + 6

    def content_h(self, ctx, path, w):
        return line_height(font_size(ctx, path))

    def draw_content(self, ctx, path, x, y, w, h):
        dim = ctx.look.style(*path, "image").color
        ph = ctx.look.style(*path, "text", "placeholder")
        cx, cy = x + 8, y + h / 2
        ctx.out.append(f'<circle cx="{cx - 1.0:.1f}" cy="{cy - 1.5:.1f}" r="5.2" fill="none" {dim.paint("stroke")} '
                       f'stroke-width="1.8"/><path d="M{cx + 2.9:.1f},{cy + 2.4:.1f} l3.4,3.4" {dim.paint("stroke")} '
                       f'stroke-width="2" stroke-linecap="round"/>')
        size = ph.font_size
        ctx.out.append(svg_text(x + 22, y + (h - line_height(size)) / 2 + REG.ascent * size, self.placeholder, size,
                                ph.color))


class Flow(Widget):
    """A gtk::FlowBox (not homogeneous): as many columns as fit, each as
    wide as its widest child, the room left shared out, children filling
    their cells."""
    node = "flowbox"

    def __init__(self, children, row_spacing=5, column_spacing=5, cls=(), **kw):
        super().__init__(cls, **kw)
        self.children, self.rs, self.cs = children, row_spacing, column_spacing

    def _cell(self):
        return "flowboxchild"

    def _cols(self, ctx, path, w):
        nat = [c.nat_w(ctx, path + (self._cell(),)) for c in self.children]
        for n in range(len(nat), 0, -1):
            cols = [max(nat[i::n]) for i in range(n)]
            if sum(cols) + self.cs * (n - 1) <= w + 0.01:
                extra = (w - sum(cols) - self.cs * (n - 1)) / n
                return [c + extra for c in cols]
        return [w]

    def content_nat(self, ctx, path):
        return sum(c.nat_w(ctx, path + (self._cell(),)) for c in self.children) + self.cs * (len(self.children) - 1)

    def content_min(self, ctx, path):
        return max(c.min_w(ctx, path + (self._cell(),)) for c in self.children)

    def _rows(self, ctx, path, w):
        cols = self._cols(ctx, path, w)
        n = len(cols)
        return cols, [self.children[i:i + n] for i in range(0, len(self.children), n)]

    def content_h(self, ctx, path, w):
        cols, rows = self._rows(ctx, path, w)
        hs = [max(c.height(ctx, path + (self._cell(),), cw) for c, cw in zip(r, cols)) for r in rows]
        return sum(hs) + self.rs * (len(hs) - 1)

    def draw_content(self, ctx, path, x, y, w, h):
        cols, rows = self._rows(ctx, path, w)
        p = path + (self._cell(),)
        cy = y
        for r in rows:
            rh = max(c.height(ctx, p, cw) for c, cw in zip(r, cols))
            cx = x
            for c, cw in zip(r, cols):
                c.draw(ctx, p, cx, cy, cw, rh)
                cx += cw + self.cs
            cy += rh + self.rs


class Scroll(Widget):
    """A gtk::ScrolledWindow with its natural height propagated, up to
    `cap`: what is past it is clipped, as the drawer scrolls it."""
    node = "scrolledwindow"

    def __init__(self, child, cap=None):
        super().__init__()
        self.child, self.cap = child, cap

    def content_nat(self, ctx, path):
        return self.child.nat_w(ctx, path)

    def content_min(self, ctx, path):
        return self.child.min_w(ctx, path)

    def content_h(self, ctx, path, w):
        h = self.child.height(ctx, path, w)
        return h if self.cap is None else min(h, self.cap)

    def draw_content(self, ctx, path, x, y, w, h):
        full = self.child.height(ctx, path, w)
        if full <= h + 0.5:
            self.child.draw(ctx, path, x, y, w, full)
            return
        cid = uid("scroll")
        ctx.out.append(f'<clipPath id="{cid}"><rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}"/>'
                       f'</clipPath><g clip-path="url(#{cid})">')
        self.child.draw(ctx, path, x, y, w, full)
        ctx.out.append("</g>")


def mins(m: int) -> str:
    """drawer.rs mins: 9m, 1h, 1h15m."""
    h, m = divmod(m, 60)
    return f"{m}m" if not h else f"{h}h" if not m else f"{h}h{m}m"


def label(text, cls=(), **kw) -> kit.Label:
    """bar_anchor::widgets::label."""
    return kit.Label(text, cls, **kw)


def wrapped(text, cls=(), **kw) -> kit.Label:
    """bar_anchor::widgets::wrapped, with no line limit."""
    return kit.Label(text, cls, wrap=True, **kw)


def card(children, spacing, cls=()) -> kit.Box:
    return kit.VBox(children, spacing, ["card", *([cls] if isinstance(cls, str) else cls)])


HELD = "Held by you for 1h more. `layover release` ends it."


def header(held=False) -> kit.Box:
    """widgets::Header, with the moon for its lamp (Board::new)."""
    who = kit.VBox([label("LAYOVER", "brand"), label(SUMMARY, "sub", ellipsize=True)], 0, hexpand=True,
                   valign="center")
    tone = "stop" if held else "idle"  # lamp.hold = "error", as shipped
    return kit.HBox([label(MOON, f"lamp {tone}", valign="center"), who,
                     label("held" if held else "armed", f"chip {tone}", valign="center")],
                    10, "header")


def now(held=False) -> list:
    """Board::render_now for the snapshot: armed, nothing holding the line,
    Night Mail up next; or `held` by the 1h chip, just clicked."""
    tone = "stop" if held else "idle"
    head = [label("Held" if held else "Armed", f"big {tone}")]
    if held:
        head.append(label("for 1h", "dim aside", valign="baseline"))
    line = card([
        label("THE IDLE LINE", "t-label"),
        kit.HBox(head, 10),
        wrapped(HELD if held else SUMMARY, "reason"),
        Rail([(15, "SAVER"), (60, "LOCK + SCREENS OFF")], counting=not held, held=held),
        label("A still lock screen goes dark after 1m.", "dim small"),
    ], 6, tone)
    mine = kit.HBox([
        label("\u25cf", "hold-dot mine", valign="start"),
        kit.VBox([wrapped("Held by you, 1h more", "hold-what"),
                  wrapped("Nothing on the line runs until then.", "why")], 1, hexpand=True),
        kit.HBox([kit.Button("Release", valign="center", spot="release")], 0, "actions"),
    ], 10)
    holds = card([
        label("WHAT HOLDS THE LINE", "t-label"),
        mine if held else label("Nothing holds it.", "dim small"),
        label("Hold everything for, from now" if held else "Hold everything for", "dim small"),
        kit.HBox([kit.Button(t, spot=f"hold:{t}") for t in ("30m", "1h", "2h", "4h")], 5, "hold-chips",
                 homogeneous=True),
    ], 8)
    small = (DRAWER_W - 28 - 24 - 18) / 5
    strip = []
    for i, hack in enumerate(UP_NEXT):
        w = small * 2 if i == 0 else small
        strip.append(kit.VBox([
            Thumb(hack, round(w * THUMB_H / THUMB_W), [] if i == 0 else ["later"]),
            label(NAMES[hack], "next-name" if i == 0 else "kind", ellipsize=True, max_chars=1, hexpand=True),
        ], 3, size=(int(w), -1)))
    up = card([
        label("UP NEXT", "t-label"),
        kit.HBox(strip, 6),
        wrapped("Each hands off after its turn (text sooner), then the screens go dark.", "dim small"),
        kit.HBox([kit.Button("Start saver now", "primary", hexpand=True, spot="start"), kit.Button("Skip")], 6,
                 "actions"),
    ], 8)
    return [line, holds, up]


def hack_card(hack: str, family: str, weight: str) -> kit.Box:
    """Board::hack_card: the picture (UP NEXT over the first), then the
    name, its family and the wear verdict beside the star and the switch."""
    pic = Thumb(hack, round((DRAWER_W - 28 - 14) * THUMB_H / THUMB_W), fit=False)
    if hack == UP_NEXT[0]:
        badge = label("UP NEXT", "badge frost on-thumb", halign="start", valign="start")
        pic = Overlay(pic, badge)
    opener = kit.Button(pic, "open")
    text = kit.VBox([label(NAMES[hack], "hack-name"),
                     kit.HBox([label(family, "kind"), label("passes", "verdict go")], 6)], 0, hexpand=True)
    row = kit.HBox([text, Star(weight == "often"), Switch(weight != "never")], 8, "hack-row")
    return card([opener, row], 6, ["hack"] + (["out"] if weight == "never" else []))


class Overlay(kit.Box):
    """A gtk::Overlay: the child, and a widget over it at its own size and
    alignment."""
    node = "overlay"

    def __init__(self, child, over):
        super().__init__("v", [child], 0)
        self.over = over

    def draw_content(self, ctx, path, x, y, w, h):
        super().draw_content(ctx, path, x, y, w, h)
        ow = self.over.nat_w(ctx, path)
        oh = self.over.height(ctx, path, ow)
        self.over.draw(ctx, path, x, y, ow, oh)


def hacks() -> list:
    """Board::hacks_ui and fill_gallery: search and Strips | List, the
    filter chips, the tally with Measure and Audition, then the cards."""
    seg = kit.HBox([kit.Button("Strips", "active"), kit.Button("List")], 2, "seg")
    chips = [(f"All {COUNTS['all']}", True), (f"In rotation {COUNTS['on']}", False), (f"Off {COUNTS['off']}", False),
             (f"Starred {COUNTS['starred']}", False)] + [(k, False) for k in KINDS]
    flow = Flow([kit.Button(t, ["chip"] + (["active"] if on else [])) for t, on in chips], cls="chips")
    tally = f"{COUNTS['on']} of {COUNTS['all']} in rotation \u00b7 {COUNTS['starred']} starred"
    line = kit.HBox([label(tally, "dim count", hexpand=True, ellipsize=True),
                     kit.HBox([kit.Button("Measure"), kit.Button("Audition", "primary")], 6, "actions")], 8)
    cards = kit.VBox([hack_card(*g) for g in GALLERY], 8)
    # The other 42 cards, below what the drawer's height shows: only their
    # room matters, for the scroll to start where the real one does.
    rest = kit.Space(size=(-1, MORE_CARDS * 174), hexpand=False)
    cards = kit.VBox([cards, rest], 8)
    return [kit.VBox([kit.HBox([Search("Find a hack", hexpand=True), seg], 8), flow, line, cards], 8)]


def history() -> list:
    """Board::render_history: today's strip, its hours and legend, then
    each entry with why (and a saver run's pictures)."""
    head = kit.HBox([label("TODAY", "t-label", hexpand=True), label(TODAY, "dim small")], 8)
    hours = kit.HBox([label(h, "hour", xalign=i / 4) for i, h in enumerate(["00", "06", "12", "18", "24"])], 0,
                     homogeneous=True)
    legend = kit.HBox([kit.HBox([label("\u25a1" if s == "dark" else "\u25a0", f"swatch day-{s}"), label(s, "dim small")],
                                5) for s in ("armed", "saver", "held", "dark")], 12)
    spans = [(a / 1440, b / 1440, s) for a, b, s in DAY]
    today = card([head, DayStrip(spans, NOW_MIN / 1440), hours, legend], 7)
    rows = []
    for t, what, why, film in HISTORY:
        text = [wrapped(what, "hist-what"), wrapped(why, "hist-why")]
        if film:
            text.append(kit.VBox([kit.Space(size=(-1, 4), hexpand=False),
                                  kit.HBox([Thumb(h, 14, width=48) for h in film], 3)], 0))
        rows.append(kit.HBox([label(t, "hist-time", valign="start"), kit.VBox(text, 1, hexpand=True)], 10))
    return [today, card(rows, 10)]


def panel(tab: str) -> kit.Drawn:
    """The drawer on `tab` ("now", "held" (Now, held for an hour), "hacks"
    or "history"): Board::new's
    panel (header, notice, tabs, the scrolled content, the keys), as tall
    as it needs up to drawer.max_height, the content scrolling past it."""
    content = kit.VBox({"now": now, "held": lambda: now(True), "hacks": hacks, "history": history}[tab](), 10)
    scroll = Scroll(content)

    def build():
        return kit.Panel(LOOK, "layover", DRAWER_W, [
            header(tab == "held"),
            kit.tabs(["Now", "Hacks", "History"], "Now" if tab == "held" else tab.capitalize()),
            scroll,
            kit.footer(hints=HINTS),
        ], spacing=12)

    full = build().draw()
    if full.h > MAX_H:
        whole = content.height(Ctx(LOOK), ("window.drawer.layover", "box.panel"), full.w - 26)
        scroll.cap = whole - (full.h - MAX_H)
        return build().draw()
    return full


# Each look by name, for `preview.py --panel layover now` in dot-files.
PANELS = {t: (lambda t=t: panel(t)) for t in ("now", "held", "hacks", "history")}


def draw_drawer(tab: str):
    """One tab of the drawer for dot-files' tour, "Now", "Held", "Hacks" or
    "History": (svg, height, spots), spots as (x, y, w, h) in the drawer's
    own coordinates: tab:<name>, hold:<chip>, start (Start saver now)."""
    p = panel(tab.lower())
    return p.svg, p.h, p.spots


def center(spot):
    x, y, w, h = spot
    return x + w / 2, y + h / 2


# ---- end of the panel ----
# dot-files' bar hero (docs/bar/apps.py) runs everything above this line
# to draw the panel in its own tour, so keep the panel's code above it and
# the story below it.

import random  # noqa: E402

import bar  # noqa: E402
from svgkit import DIM, FG, FROST, GO, REG as TERM_FONT, Svg, at, visible_points  # noqa: E402

T = 23.4  # loop seconds
LAG = 0.1  # a click reaches the daemon and comes back as a snapshot
HOVER = 0.5  # the arrow slides the desk drawer out, where a quiet moon waits
CLICK_LAMP, OPEN = 1.3, 1.38
CLICK_HACKS = 3.2
CLICK_HISTORY = 5.6
CLICK_NOW = 7.6
CLICK_START = 9.0
CLOSE = CLICK_START + LAG  # Start saver now closes the drawer once the daemon took it
SAVER = CLOSE + 0.25  # the saver fades in over 1.5 s, as the real one does
HANDOFF = 13.7  # Night Mail fades out through black
LAMPS_IN = 14.9  # Signal Lamps fades in
WAKE = 17.4  # the mouse moves: the saver is gone at once
HOLD = 18.2  # `layover hold 1h`
RELEASE = 20.4  # `layover release`
RESET = 22.4
STILL = 2.4  # reduced motion: the drawer open on Now

# The README's alt text says the same.
ALT = (
    "A dark desktop under a floating Gantry bar of frosted pills. In a terminal, layover wear "
    "has measured Night Mail and Signal Lamps: each run's average level, brightest frame, longest lit dwell, "
    "hottest area and flashes, and both pass. The arrow in the bar slides out the quiet lamps, and a click on the dim moon among them springs the Layover drawer out of it. Now says "
    "Armed, saver after 15m, lock with the dark, screens off after 1h, with the idle line drawn to scale, nothing "
    "holding it, holds of 30m to 4h, and the hacks up next as pictures, Night Mail first, with Start saver now and "
    "Skip. Hacks is a gallery under a search box, filter chips (All 47, In rotation 46, Off 1, Starred 1 and the "
    "families), Measure and Audition: each card a picture of the hack with its family, passes, a star and a switch; "
    "Night Mail is up next, Frost Aurora is switched off and dimmed, Signal Lamps is starred. History shows today as "
    "a strip (dark overnight, the saver held while a microphone was recording, the saver at lunch, then the lock and the dark) and what the "
    "line did and why. Back on Now, Start saver now closes the drawer and the saver fades in over the whole screen, "
    "bar included: a dim mail train with lit windows crosses dark hills while the moon climbs over drifting stars "
    "and signal lamps. It hands off through black to Signal Lamps, soft red, green, amber and frost lamps drifting "
    "out of focus. The mouse moves and the saver is gone at once. In the terminal layover hold 1h says held by you "
    "for 1h more and brings the moon out into the bar, red with 1h beside it; layover release sends it back behind the arrow."
)

hero = kit.Hero(T, STILL, ALT, changes={
    # The bar names the focused window: the shell in the terminal.
    "hyprland/window": [(0.0, "layover")],
    "custom/layover": [(HOLD + 0.3, "held"), (RELEASE + 0.3, "armed")],
    # Nothing is playing: the open desk drawer would push Tannoy's pill
    # across the view's left edge.
    "custom/tannoy": [(0.0, "stopped")],
    "group/desk-drawer": [(HOVER, "open"), (CLICK_HACKS, "closed")],
})

# ---------------------------------------------------------------- the drawer
looks = {t: panel(t) for t in ("now", "hacks", "history")}
drawer = hero.panel("custom/layover", [(0.0, looks["now"]), (CLICK_HACKS + LAG, looks["hacks"]),
                                       (CLICK_HISTORY + LAG, looks["history"]), (CLICK_NOW + LAG, looks["now"])],
                    OPEN, CLOSE)

# The camera: the right half of the desk, the lamps and the clock, its left
# edge in the empty middle of the bar. Each tab is taller than the bar
# leaves room for, so the camera rises with the drawer to show it whole (the
# gallery from its top) and comes back down to the bar.
X0 = 716
VIEW_H = kit.CANVAS_H  # desk px tall at zoom 1


def view_for(d: kit.Drawn) -> kit.View:
    top = drawer.bottom - d.h
    if drawer.bottom + kit.GAP + bar.BAR_H - top + 20 <= VIEW_H:
        return kit.View(X0, 1080 - VIEW_H, kit.CANVAS_W)
    return kit.View(X0, top - 1 if d.h + 6 > VIEW_H else drawer.bottom + 4 - VIEW_H, kit.CANVAS_W)


V_BAR = kit.View(X0, 1080 - VIEW_H, kit.CANVAS_W)
hero.view(V_BAR)
hero.view(view_for(looks["now"]), OPEN + 0.25)
hero.view(view_for(looks["hacks"]), CLICK_HACKS + LAG)
hero.view(view_for(looks["history"]), CLICK_HISTORY + LAG)
hero.view(view_for(looks["now"]), CLICK_NOW + LAG)
hero.view(V_BAR, HANDOFF + 0.45)  # under the black between the two hacks

hero.hover(HOVER, "custom/desk-handle")
hero.click(CLICK_LAMP, "custom/layover")
for t, spot in ((CLICK_HACKS, "tab:hacks"), (CLICK_HISTORY, "tab:history"), (CLICK_NOW, "tab:now"),
                (CLICK_START, "start")):
    hero.click(t, drawer.point(spot, t))
    hero.press(drawer, spot, t)

# ---------------------------------------------------------------- the terminal
# `layover wear` on the two hacks up next, its real output on a 5120x1440
# desk (the drawer's thumbnails are of the same desk), wrapped at the
# window's width as kitty wraps it.
TX, TY, TW, TH = 744, 432, 1150, 588
hero.window(TX, TY, TW, TH, "kitty \u00b7 ~/Sites/layover")
svg: Svg = hero.svg
SIZE, LEAD = 13.5, 21
COLS = int((TW - 40) / TERM_FONT.width("0", SIZE))
HEAT = "/home/nate/.local/state/layover/wear"
WEAR = {
    "night-mail": [
        "night-mail: average 2.8%, brightest frame 3.1%, longest lit dwell 9s, hottest area 5.6%, uneven 2.9%, "
        "lit 10% (mean 0%), R\u00b7G\u00b7B 33\u00b733\u00b733%, peak 60% (desk 3600s at 2560\u00d7720)",
        "night-mail: average 2.7%, brightest frame 3.1%, longest lit dwell 8s, flashes 0.5/s, frame jump 0.10%, "
        "peak 60% (desk 40s at 2560\u00d7720)",
        "night-mail: average 2.7%, brightest frame 3.0%, longest lit dwell 4s, flashes 0.5/s, frame jump 0.11%, "
        "peak 60% (desk 40s at 2560\u00d7720)",
        "night-mail: average 2.8%, brightest frame 2.9%, longest lit dwell 7s, flashes 0.0/s, frame jump 0.11%, "
        "peak 60% (desk 40s at 2560\u00d7720)",
    ],
    "signal-lamps": [
        "signal-lamps: average 1.5%, brightest frame 3.0%, longest lit dwell 11s, hottest area 2.0%, uneven 0.5%, "
        "lit 5% (mean 3%), R\u00b7G\u00b7B 33\u00b733\u00b733%, peak 47% (desk 3600s at 2560\u00d7720)",
        "signal-lamps: average 1.6%, brightest frame 2.6%, longest lit dwell 4s, flashes 1.0/s, frame jump 0.42%, "
        "peak 43% (desk 40s at 2560\u00d7720)",
        "signal-lamps: average 1.4%, brightest frame 2.1%, longest lit dwell 6s, flashes 0.5/s, frame jump 0.28%, "
        "peak 41% (desk 40s at 2560\u00d7720)",
        "signal-lamps: average 1.8%, brightest frame 2.5%, longest lit dwell 6s, flashes 1.0/s, frame jump 0.35%, "
        "peak 40% (desk 40s at 2560\u00d7720)",
    ],
}


def term(y, spans, color=FG, show=None, bold=False):
    """A terminal row: `spans` is a string or [(text, color)]; shown during
    `show` (always, without)."""
    if isinstance(spans, str):
        spans = [(spans, color)]
    if show:
        name = svg.keyframes("opacity", visible_points(show, fade=0.05, loop=T))
        svg.add(f'<g class="a" style="animation-name:{name}" opacity="{1 if at(show, STILL) else 0}">')
    x = TX + 20
    for text, c in spans:
        svg.text(x, y, text, SIZE, c, 700 if bold else 400)
        x += TERM_FONT.width(text, SIZE)
    if show:
        svg.add("</g>")


def rows(line: str) -> list[str]:
    return [line[i:i + COLS] for i in range(0, len(line), COLS)]


y = TY + 64
term(y, "$ layover wear night-mail signal-lamps", FROST)
for hack, lines in WEAR.items():
    for line in lines:
        for r in rows(line):
            y += LEAD
            term(y, r, DIM)
    y += LEAD
    term(y, [("  passes", GO), (f" \u00b7 heat map {HEAT}/{hack}.png", DIM)])
y += LEAD + 8
hold = [(HOLD, RESET)]
term(y, "$ layover hold 1h", FROST, hold)
term(y + LEAD, "Held by you for 1h more. `layover release` ends it.", FG, [(HOLD + 0.25, RESET)])
term(y + 2 * LEAD, SUMMARY, FG, [(HOLD + 0.25, RESET)])
term(y + 3 * LEAD + 8, "$ layover release", FROST, [(RELEASE, RESET)])
term(y + 4 * LEAD + 8, SUMMARY, FG, [(RELEASE + 0.25, RESET)])
assert y + 4 * LEAD + 8 < TY + TH - 12, "the terminal overflows"

# ---------------------------------------------------------------- the saver
# layover's overlay covers every output, the bar too, and hides the
# cursor. It fades in over 1.5 s; any input ends it at once. Night Mail and
# Signal Lamps are drawn after their WGSL, as dim as the care pass keeps
# them. Night Mail is laid out in the view the camera holds while it runs.
W, H = 1920, 1080
over = hero.over
rng = random.Random(452)
NM = view_for(looks["now"])  # the camera while Night Mail runs
SX, SY = NM.x, NM.y
CW, CH = kit.CANVAS_W, kit.CANVAS_H


def group(spans, rin, rout, still=False, extra=""):
    pts = [(0.0, "0")]
    for s, e in spans:
        pts += [(s, "0"), (s + rin, "1"), (e, "1"), (e + rout, "0")]
    name = svg.keyframes("opacity", pts)
    over.append(f'<g class="a" style="animation-name:{name}{extra}" opacity="{1 if still else 0}">')


def slide(pts, still):
    name = svg.keyframes("transform", [(t, f"translate({x:.1f}px, {y:.1f}px)") for t, x, y in pts])
    over.append(f'<g class="a" style="animation-name:{name}" transform="translate({still[0]:.1f} {still[1]:.1f})">')


svg.css.append("@keyframes lo-tw { 0%, 100% { opacity: .85; } 50% { opacity: .3; } }")
svg.css.append("@keyframes lo-blink { 0%, 100% { opacity: 1; } 50% { opacity: .15; } }")
svg.css.append(".lo-tw1 { animation: lo-tw 2.3s ease-in-out infinite; } "
               ".lo-tw2 { animation: lo-tw 3.1s ease-in-out infinite .8s; } "
               ".lo-tw3 { animation: lo-tw 4.2s ease-in-out infinite 1.6s; } "
               ".lo-blink { animation: lo-blink 1.4s steps(1) infinite; }")
svg.css.append("@media (prefers-reduced-motion: reduce) { .lo-tw1, .lo-tw2, .lo-tw3, .lo-blink { animation: none !important; } }")

TINTS = {"r": "#bf616a", "g": "#a3be8c", "a": "#ebcb8b", "f": "#88c0d0"}
hero.defs.append(
    '<linearGradient id="lo-night" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#05070c"/>'
    '<stop offset=".62" stop-color="#0c1220"/><stop offset="1" stop-color="#090c14"/></linearGradient>'
    '<radialGradient id="lo-moonglow"><stop offset="0" stop-color="#9aa3b4" stop-opacity=".16"/>'
    '<stop offset="1" stop-color="#9aa3b4" stop-opacity="0"/></radialGradient>'
    '<radialGradient id="lo-sigr"><stop offset="0" stop-color="#bf616a" stop-opacity=".9"/>'
    '<stop offset=".25" stop-color="#bf616a" stop-opacity=".3"/><stop offset="1" stop-color="#bf616a" stop-opacity="0"/></radialGradient>'
    '<radialGradient id="lo-sigg"><stop offset="0" stop-color="#a3be8c" stop-opacity=".9"/>'
    '<stop offset=".25" stop-color="#a3be8c" stop-opacity=".3"/><stop offset="1" stop-color="#a3be8c" stop-opacity="0"/></radialGradient>'
    '<linearGradient id="lo-beam" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#c9ccc2" stop-opacity=".22"/>'
    '<stop offset="1" stop-color="#c9ccc2" stop-opacity="0"/></linearGradient>'
    '<mask id="lo-crescent"><rect x="-40" y="-40" width="80" height="80" fill="#fff"/><circle cx="11" cy="-5" r="25" fill="#000"/></mask>'
    + "".join(f'<radialGradient id="lo-lamp{k}"><stop offset="0" stop-color="{c}" stop-opacity=".15"/>'
              f'<stop offset=".74" stop-color="{c}" stop-opacity=".15"/><stop offset=".88" stop-color="{c}" stop-opacity=".21"/>'
              f'<stop offset=".95" stop-color="{c}" stop-opacity=".12"/><stop offset="1" stop-color="{c}" stop-opacity="0"/>'
              '</radialGradient>' for k, c in TINTS.items()))

# Black under both hacks, so the hand-off goes through it.
group([(SAVER, WAKE)], 1.5, 0.04)
over.append(f'<rect width="{W}" height="{H}" fill="#000"/>')
over.append("</g>")

# Night Mail.
group([(SAVER, HANDOFF)], 1.5, 0.45)
over.append(f'<rect width="{W}" height="{H}" fill="url(#lo-night)"/>')
over.append(f'<g transform="translate({SX:.1f},{SY:.1f})">')
LEFT, RIGHT = -SX - 40, W - SX + 640  # the scene runs past the view, over the whole desk
slide([(0, 0, 0), (SAVER, 0, 0), (HANDOFF + 0.5, -40, 0), (T, -40, 0)], (0, 0))
for _ in range(150):
    sx, sy, r = rng.uniform(LEFT, RIGHT), rng.uniform(-SY + 12, 380), rng.uniform(0.6, 1.5)
    over.append(f'<circle class="lo-tw{rng.randint(1, 3)}" cx="{sx:.1f}" cy="{sy:.1f}" r="{r:.2f}" fill="#c9d0dc"/>')
over.append("</g>")
moon = [(0, 980, 230), (SAVER, 980, 230), (SAVER + 1.9, 930, 170), (SAVER + 3.8, 870, 128), (HANDOFF + 0.5, 800, 104),
        (T, 800, 104)]
slide(moon, (980, 230))
over.append('<circle r="150" fill="url(#lo-moonglow)"/><circle r="30" fill="#99a1ae" mask="url(#lo-crescent)"/></g>')


def hills(base, amp, k, phase):
    pts = []
    for i in range(int(LEFT), int(RIGHT) + 1, 8):
        y = base + amp * (math.sin(i * 0.0042 * k + phase) * 0.5 + math.sin(i * 0.011 * k + 0.4 + phase) * 0.3
                          + math.sin(i * 0.026 * k) * 0.2)
        pts.append(f"{i},{y:.1f}")
    return f"M{LEFT:.0f},{H} L" + " L".join(pts) + f" L{RIGHT:.0f},{H} Z"


slide([(0, 0, 0), (SAVER, 0, 0), (HANDOFF + 0.5, -160, 0), (T, -160, 0)], (0, 0))
over.append(f'<path d="{hills(420, 34, 1.0, 1.3)}" fill="#0b1019"/></g>')
slide([(0, 0, 0), (SAVER, 0, 0), (HANDOFF + 0.5, -420, 0), (T, -420, 0)], (0, 0))
over.append(f'<path d="{hills(470, 22, 1.7, 4.0)}" fill="#080b12"/>')
for i, sx in enumerate(range(int(LEFT) + 140, int(RIGHT), 330)):
    over.append(f'<rect x="{sx}" y="482" width="2" height="46" fill="#151a24"/>'
                f'<circle cx="{sx + 1}" cy="482" r="18" fill="url(#lo-sig{"r" if i % 3 == 1 else "g"})"/>')
over.append("</g>")
over.append(f'<rect x="{LEFT:.0f}" y="528" width="{RIGHT - LEFT:.0f}" height="{H}" fill="#05070b"/>'
            f'<rect x="{LEFT:.0f}" y="527" width="{RIGHT - LEFT:.0f}" height="1.5" fill="#1d2230"/>')
CAR_W, CAR_H, GAP, CARS = 118, 30, 6, 6
TRAIN = CARS * (CAR_W + GAP)
slide([(0, -TRAIN - 200, 0), (SAVER + 0.6, -TRAIN - 200, 0), (HANDOFF - 0.2, CW + 60, 0), (T, CW + 60, 0)], (180, 0))
for c in range(CARS):
    x0 = c * (CAR_W + GAP)
    over.append(f'<rect x="{x0}" y="{527 - CAR_H}" width="{CAR_W}" height="{CAR_H}" rx="3" fill="#0f131c"/>')
    if c == CARS - 1:
        continue
    for k in range(6):
        if rng.random() < 0.82:
            over.append(f'<rect x="{x0 + 10 + k * 18}" y="{527 - CAR_H + 9}" width="10" height="11" rx="1.5" '
                        'fill="#d6b87e" fill-opacity=".78"/>')
over.append(f'<path d="M{TRAIN},512 L{TRAIN + 220},486 L{TRAIN + 220},534 Z" fill="url(#lo-beam)"/></g>')
over.append("</g></g>")

# Signal Lamps: soft lamps drifting out of focus, over the whole desk.
group([(LAMPS_IN, WAKE)], 0.6, 0.04)
over.append(f'<rect width="{W}" height="{H}" fill="#020306"/>')
for i in range(22):
    x0, y0 = rng.uniform(-60, W + 60), rng.uniform(-40, H + 40)
    dx, dy = rng.choice([-1, 1]) * rng.uniform(25, 70), rng.choice([-1, 1]) * rng.uniform(12, 40)
    r = rng.uniform(43, 160)
    tint = rng.choice(list(TINTS))
    slide([(0, x0, y0), (LAMPS_IN, x0, y0), (WAKE, x0 + dx, y0 + dy), (T, x0 + dx, y0 + dy)], (x0, y0))
    blink = ' class="lo-blink"' if i % 7 == 3 else ""
    over.append(f'<circle{blink} r="{r:.1f}" fill="url(#lo-lamp{tint})"/></g>')
over.append("</g>")

# ---------------------------------------------------------------- the cursor
# Still while the saver runs, and hidden under it; then a nudge ends it.
hero.cursor_hidden.append((SAVER + 0.4, WAKE))
start = drawer.point("start", CLICK_START)
hero.hover(WAKE - 0.4, start)
hero.hover(WAKE + 0.45, (start[0] + 30, start[1] + 22))
hero.rest = hero.to_canvas((start[0] + 30, start[1] + 22), WAKE + 1)

out = hero.render()
Path(__file__).with_name("hero.svg").write_text(out, encoding="utf-8")
print(f"wrote hero.svg ({len(out) // 1024} KB); drawer {DRAWER_W}x{looks['now'].h:.0f} (Now), "
      f"{looks['hacks'].h:.0f} (Hacks), {looks['history'].h:.0f} (History) at x {drawer.x:.0f}")
