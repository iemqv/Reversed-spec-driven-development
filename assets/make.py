#!/usr/bin/env python3
"""Draws the pictures of the README, each for a light and a dark page."""

from html import escape
from pathlib import Path

HERE = Path(__file__).parent
FONT = "system-ui, -apple-system, 'Segoe UI', Helvetica, Arial, sans-serif"
THEMES = {
    "light": dict(bg="#ffffff", ink="#191919", soft="#666666", line="#dddddd", rest="#b4b4b4", main="#257de0", on="#ffffff"),
    "dark": dict(bg="#191919", ink="#efefef", soft="#9c9c9c", line="#383838", rest="#6a6a6a", main="#338ced", on="#191919"),
}

# Decision 59 in engine/DECISIONS.md: share of hidden requirements passed, weighted.
# RSDD is the variant `control-list` there.
PROJECTS = [("Just coding", 29.2), ("SDD", 74.5), ("RSDD", 84.4)]


def text(x, y, value, color, size=15, weight=400, anchor="start"):
    return (f'<text x="{x}" y="{y}" fill="{color}" font-size="{size}" font-weight="{weight}" '
            f'text-anchor="{anchor}">{escape(value)}</text>')


def svg(width, height, title, body, theme):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" '
            f'role="img" font-family="{escape(FONT)}"><title>{escape(title)}</title>'
            f'<rect width="{width}" height="{height}" rx="12" fill="{theme["bg"]}"/>{"".join(body)}</svg>\n')


def bars(title, note, rows, t):
    left, right, top, step, thick = 130, 730, 96, 48, 22
    bottom = top + step * len(rows)
    body = [text(28, 40, title, t["ink"], 19, 650), text(28, 64, note, t["soft"], 14)]
    for tick in (0, 25, 50, 75, 100):
        x = left + (right - left) * tick / 100
        body.append(f'<line x1="{x}" y1="{top - 6}" x2="{x}" y2="{bottom - 8}" stroke="{t["line"]}"/>')
        body.append(text(x, bottom + 12, f"{tick}%", t["soft"], 12, anchor="middle"))
    for i, (name, value) in enumerate(rows):
        y, ours = top + step * i + 6, name == "RSDD"
        end, r = left + (right - left) * value / 100, 4
        body.append(text(left - 14, y + 16, name, t["ink"], 15, 700 if ours else 400, "end"))
        body.append(f'<path d="M{left} {y}H{end - r:.1f}a{r} {r} 0 0 1 {r} {r}v{thick - 2 * r}a{r} {r} 0 0 1 -{r} {r}H{left}z" '
                    f'fill="{t["main"] if ours else t["rest"]}"/>')
        label = f"{value:.1f}%"
        body.append(f'<rect x="{end + 5:.1f}" y="{y}" width="52" height="{thick}" fill="{t["bg"]}"/>')
        body.append(text(round(end + 9, 1), y + 16, label, t["ink"], 15, 700 if ours else 400))
    return svg(800, bottom + 32, f"{title}: " + ", ".join(f"{n} {v}%" for n, v in rows), body, t)


STEPS = [
    ("1", "Walk through", "An agent goes through the", "implementation in its head."),
    ("2", "You decide", "Up to 4 questions and", "a list to object to."),
    ("3", "Code", "A fresh agent writes it", "to your answers."),
]


def flow(t):
    width, gap, body = 244, 20, []
    for i, (number, name, one, two) in enumerate(STEPS):
        x, you = 14 + i * (width + gap), name == "You decide"
        body.append(f'<rect x="{x}" y="14" width="{width}" height="122" rx="10" fill="{t["main"] if you else "none"}" '
                    f'stroke="{t["main"] if you else t["line"]}" stroke-width="1.5"/>')
        ink, soft = (t["on"], t["on"]) if you else (t["ink"], t["soft"])
        body.append(text(x + 16, 42, number, soft, 13, 600))
        body.append(text(x + 16, 70, name, ink, 19, 650))
        body.append(text(x + 16, 97, one, soft, 13.5))
        body.append(text(x + 16, 116, two, soft, 13.5))
        if i:
            body.append(f'<path d="M{x - gap + 5} 75h9m-4 -4l4 4l-4 4" fill="none" stroke="{t["soft"]}" stroke-width="1.5"/>')
    return svg(800, 150, "Walk through the implementation, you decide, code", body, t)


for name, theme in THEMES.items():
    (HERE / f"flow-{name}.svg").write_text(flow(theme))
    (HERE / f"projects-{name}.svg").write_text(
        bars("Requirements the task forgot to mention, and the agent still met", "8 coding tasks, 3 runs each, Claude Opus 5.5", PROJECTS, theme))
