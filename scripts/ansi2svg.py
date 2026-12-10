#!/usr/bin/env python3
"""Render ANSI-colored terminal output as a self-contained SVG.

Usage: meta check --color always | python3 scripts/ansi2svg.py "$ meta check" > docs/assets/demo.svg
"""
import html
import re
import sys

PALETTE = {
    "31": "#ff7b72",  # red
    "32": "#3fb950",  # green
    "33": "#d29922",  # yellow
    "34": "#79c0ff",  # blue
}
FG = "#e6edf3"
DIM = "#8b949e"
BG = "#0d1117"
CHAR_W = 8.7
LINE_H = 20
PAD_X = 20
TOP = 52

SGR = re.compile(r"\x1b\[([0-9;]*)m")


def spans(line):
    style = {"color": None, "bold": False, "dim": False}
    pos = 0
    for m in SGR.finditer(line):
        if m.start() > pos:
            yield line[pos : m.start()], dict(style)
        for code in (m.group(1) or "0").split(";"):
            if code in ("0", ""):
                style = {"color": None, "bold": False, "dim": False}
            elif code == "1":
                style["bold"] = True
            elif code == "2":
                style["dim"] = True
            elif code in PALETTE:
                style["color"] = PALETTE[code]
        pos = m.end()
    if pos < len(line):
        yield line[pos:], dict(style)


def main():
    title = sys.argv[1] if len(sys.argv) > 1 else ""
    lines = sys.stdin.read().rstrip("\n").split("\n")
    if title:
        lines = ["\x1b[2m" + title + "\x1b[0m", ""] + lines
    width_chars = max(len(SGR.sub("", l)) for l in lines)
    width = int(width_chars * CHAR_W + PAD_X * 2)
    height = TOP + LINE_H * len(lines) + 16
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        f'<rect width="{width}" height="{height}" rx="10" fill="{BG}"/>',
        '<circle cx="22" cy="20" r="6" fill="#ff5f57"/><circle cx="42" cy="20" r="6" fill="#febc2e"/><circle cx="62" cy="20" r="6" fill="#28c840"/>',
        f'<g font-family="ui-monospace,SFMono-Regular,Menlo,Consolas,monospace" font-size="14" fill="{FG}">',
    ]
    for i, line in enumerate(lines):
        y = TOP + i * LINE_H
        parts = []
        for text, st in spans(line):
            attrs = []
            color = st["color"] or (DIM if st["dim"] else None)
            if color:
                attrs.append(f'fill="{color}"')
            if st["bold"]:
                attrs.append('font-weight="bold"')
            t = html.escape(text).replace(" ", "&#160;")
            parts.append(f"<tspan {' '.join(attrs)}>{t}</tspan>" if attrs else t)
        out.append(f'<text x="{PAD_X}" y="{y}" xml:space="preserve">{"".join(parts)}</text>')
    out.append("</g></svg>")
    print("\n".join(out))


if __name__ == "__main__":
    main()
