#!/usr/bin/env python3
"""Generate and refresh TUIFANA's static GitHub Pages site directly under docs/.

Refreshes:
  - docs/assets/demo-{kaamos,paper,mono}.json via docs/assets/gen_renders.py
  - docs/assets/gallery/*.svg (all 14 M1 panel types from examples/panel-atlas.json)
  - docs/assets/compare/*.svg (NordShop incident-room panels from recorded fixtures)
  - docs/index.html, docs/gallery.html, docs/keys.html, docs/agent.html, docs/compare.html
"""

from __future__ import annotations

import html
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
ASSETS = DOCS / "assets"
GALLERY_DIR = ASSETS / "gallery"
COMPARE_DIR = ASSETS / "compare"
BIN = ROOT / "target" / "debug" / "tuifana"

FAVICON = (
    "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 8 8'%3E"
    "%3Cpath fill='%230d1424' d='M0 0h8v8H0z'/%3E"
    "%3Cpath fill='%23ff8a5b' d='M0 0h1v8H0z'/%3E"
    "%3Cpath fill='%234de1c1' d='M2 5h1v2H2zM4 3h1v4H4zM6 1h1v6H6z'/%3E%3C/svg%3E"
)

FOOTER_HTML = """<footer>
<p><strong>The code is written by Gemini 4 Neon</strong>, Google's model, running in the Antigravity CLI. Directed by <a href="https://github.com/taituo">taituo</a>.</p>
<p>TUIFANA is an independent project, not affiliated with or endorsed by Grafana Labs. MIT or Apache 2.0, your choice.</p>
</footer>"""


def nav_html(current: str) -> str:
    links = [
        ("index.html", "Overview"),
        ("gallery.html", "Gallery"),
        ("keys.html", "Keys &amp; Mouse"),
        ("agent.html", "Agent API"),
        ("compare.html", "Compare"),
    ]
    items = []
    for href, label in links:
        attr = ' aria-current="page"' if href == current else ""
        items.append(f'<a href="{href}"{attr}>{label}</a>')
    items.append('<a href="https://github.com/taituo/tuifana">GitHub</a>')
    return f'<header class="top"><a class="brand" href="index.html">TUIFANA</a><nav class="nav" aria-label="Primary">{"".join(items)}</nav></header>'


def page_shell(title: str, desc: str, current: str, body: str) -> str:
    return f"""<!DOCTYPE html>
<html lang="en" data-theme="kaamos">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{html.escape(title)}</title>
<link rel="icon" href="{FAVICON}">
<meta name="description" content="{html.escape(desc)}">
<link rel="preload" href="assets/familjen-grotesk-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="assets/site.css">
</head>
<body>
{nav_html(current)}
<main>
{body}
</main>
{FOOTER_HTML}
</body>
</html>
"""


def walk_panels(panels: list[dict]):
    for p in panels:
        yield p
        nested = p.get("panels")
        if isinstance(nested, list):
            yield from walk_panels(nested)


def render_svg(dash: Path, frames: Path, panel_id: int, width: int, height: int, out_svg: Path) -> None:
    out_svg.parent.mkdir(parents=True, exist_ok=True)
    res = subprocess.run(
        [
            str(BIN),
            "render",
            "--dashboard",
            str(dash),
            "--frames",
            str(frames),
            "--panel",
            str(panel_id),
            "--width",
            str(width),
            "--height",
            str(height),
            "--theme",
            "kaamos",
            "--format",
            "svg",
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    out_svg.write_text(res.stdout, encoding="utf-8")


def build_index() -> None:
    # Preserve the existing landing page's interactive canvas & styling while updating
    # navigation and accurate 14/14 M1 panel status.
    content = f"""<!DOCTYPE html>
<html lang="en" data-theme="kaamos">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>TUIFANA: Grafana dashboards in your terminal</title>
<link rel="icon" href="{FAVICON}">
<meta name="description" content="TUIFANA draws Grafana dashboards as text cells in your terminal. Open source, written in Rust, with all 14 core panel types working on demo and recorded data.">
<link rel="preload" href="assets/familjen-grotesk-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>
<style>
@font-face{{font-family:"Familjen Grotesk";src:url(assets/familjen-grotesk-latin-wght-normal.woff2) format("woff2");font-weight:400 700;font-display:swap}}
:root{{--night:#070b14;--ice:#0d1424;--ridge:#1c2740;--fog:#8793ae;--snow:#dce6f5;--ember:#ff8a5b;--term:ui-monospace,"SF Mono","Cascadia Mono",Menlo,Consolas,"DejaVu Sans Mono",monospace;--pad:clamp(1rem,4vw,3.5rem)}}
[data-theme=paper]{{--night:#e8ecf4;--ice:#f8fafd;--ridge:#cbd4e4;--fog:#556179;--snow:#162033;--ember:#b8410f}}
[data-theme=mono]{{--night:#000;--ice:#000;--ridge:#555;--fog:#b4b4b4;--snow:#fff;--ember:#fff}}
*{{box-sizing:border-box}}
html{{background:var(--night);color:var(--snow);font:400 1.125rem/1.55 "Familjen Grotesk",system-ui,sans-serif;-webkit-text-size-adjust:100%}}
body{{margin:0}}
a{{color:inherit;text-decoration-color:var(--ember);text-decoration-thickness:2px;text-underline-offset:.2em}}
a:hover{{color:var(--ember)}}
:focus-visible{{outline:3px solid var(--ember);outline-offset:3px}}
p{{margin:0;max-width:62ch}}
h1,h2{{margin:0;font-weight:600;text-wrap:balance}}
h1{{font-size:clamp(2.4rem,6.2vw,4.75rem);line-height:1;letter-spacing:-.035em;max-width:15ch}}
h2{{font-size:1.6rem;line-height:1.2;letter-spacing:-.015em}}
.top{{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:.75rem 1.5rem;padding:1.25rem var(--pad)}}
.brand{{color:var(--ember);font-weight:700;letter-spacing:.02em;text-decoration:none}}
.nav{{display:flex;flex-wrap:wrap;gap:.5rem 1.25rem;align-items:center}}
.nav a{{text-decoration:none;color:var(--fog);font-size:1rem}}
.nav a:hover,.nav a[aria-current=page]{{color:var(--snow);text-decoration:underline;text-decoration-color:var(--ember);text-decoration-thickness:2px;text-underline-offset:.25em}}
.intro{{display:grid;grid-template-columns:minmax(0,1.5fr) minmax(0,1fr);gap:1.75rem 4rem;align-items:end;padding:clamp(1.5rem,4vw,3.5rem) var(--pad) 2.5rem}}
.intro p{{font-size:1.2rem}}
.bar{{display:flex;flex-wrap:wrap;align-items:center;gap:.75rem 2.5rem;padding:0 var(--pad) 1rem}}
.width{{display:flex;align-items:center;gap:.9rem;flex:1 1 22rem;max-width:44rem}}
.width label{{white-space:nowrap}}
.width output{{font-variant-numeric:tabular-nums;white-space:nowrap;min-width:6.6em}}
input[type=range]{{flex:1;min-width:6rem;height:44px;margin:0;accent-color:var(--ember);background:none}}
fieldset{{display:flex;border:0;margin:0;padding:0;gap:1.25rem}}
legend{{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}}
fieldset label{{display:inline-flex;align-items:center;gap:.45rem;min-height:44px;cursor:pointer}}
fieldset input{{accent-color:var(--ember);width:1.1rem;height:1.1rem;margin:0}}
.stage{{overflow-x:auto;padding:0 var(--pad)}}
canvas{{display:block;margin:0}}
.note{{color:var(--fog);padding:1rem var(--pad) 0}}
.text{{padding:.5rem var(--pad) 0;color:var(--fog)}}
.text summary{{cursor:pointer;min-height:44px;display:inline-flex;align-items:center;text-decoration:underline;text-underline-offset:.2em}}
.text pre,code{{font-family:var(--term)}}
.text pre{{overflow:auto;font-size:.72rem;line-height:1.2;color:var(--snow);margin:.5rem 0 0}}
main section{{padding:clamp(3.5rem,8vw,6.5rem) var(--pad) 0;display:grid;grid-template-columns:minmax(0,1fr) minmax(0,2fr);gap:1.25rem 4rem}}
.try pre{{margin:0;font:500 clamp(.74rem,3.1vw,1rem)/1.7 var(--term);overflow-x:auto;border-left:6px solid var(--ember);background:var(--ice);padding:1.1rem clamp(.8rem,3vw,1.4rem)}}
dl{{margin:0;display:grid;gap:1.4rem}}
dt{{font-weight:600;font-size:1.2rem}}
dd{{margin:.15rem 0 0;max-width:60ch;color:var(--fog)}}
.state{{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:1.5rem 3rem}}
.state h3{{margin:0 0 .6rem;font-size:1.2rem;font-weight:600}}
.state ul{{margin:0;padding:0;list-style:none}}
.state li{{padding:.3rem 0}}
.state .next li{{color:var(--fog)}}
footer{{margin-top:clamp(4rem,9vw,7rem);padding:2rem var(--pad) 3rem;border-top:1px solid var(--ridge);display:grid;gap:.6rem;color:var(--fog)}}
footer strong{{color:var(--snow);font-weight:600}}
@media(max-width:820px){{.intro,main section{{grid-template-columns:minmax(0,1fr)}}.intro{{align-items:start}}}}
@media(max-width:520px){{.state{{grid-template-columns:minmax(0,1fr)}}.width{{flex-wrap:wrap}}.width input{{flex-basis:100%;order:3}}}}
</style>
</head>
<body>
{nav_html("index.html")}
<main>
<div class="intro">
<h1>Grafana dashboards, drawn in your terminal</h1>
<p>TUIFANA draws Grafana panels as text cells. It is open source, written in Rust, and all 14 core panel types work today on built-in demo data and recorded dashboard frames. Live Prometheus and Grafana servers come next in M3.</p>
</div>
<div class="bar">
<div class="width"><label for="w">Terminal width</label><input id="w" type="range" min="48" max="160" step="8" value="128"><output id="wo" for="w">128 columns</output></div>
<fieldset><legend>Theme</legend>
<label><input type="radio" name="t" value="kaamos" checked>Kaamos</label>
<label><input type="radio" name="t" value="paper">Paper</label>
<label><input type="radio" name="t" value="mono">No colour</label></fieldset>
</div>
<div class="stage" id="stage" tabindex="0" aria-label="Dashboard preview"><canvas id="c" role="img" aria-label="TUIFANA demo dashboard showing all 14 core panel types: time series, stat, gauge, bar gauge, state timeline, status history, table, pie/donut, bar chart, text, heatmap, histogram, and world geomap."></canvas></div>
<p class="note">One frame of the program's real output on deterministic demo data. Drag the width and the layout adapts, as it does when you resize a terminal.</p>
<details class="text"><summary>Show this frame as text</summary><pre id="txt"></pre></details>

<section class="try"><h2>Try it</h2>
<pre><code>git clone https://github.com/taituo/tuifana
cd tuifana
cargo run -- demo
cargo run -- render --dashboard examples/panel-atlas.json \\
  --frames compare/fixtures/panel-atlas.frames.json --panel 1 --format svg &gt; panel.svg</code></pre></section>

<section><h2>Rules it draws by</h2>
<dl>
<div><dt>A spike never disappears</dt><dd>When a chart gets narrow, each column keeps its lowest and highest value. The 11:37 latency spike is there at every width.</dd></div>
<div><dt>A gap stays a gap</dt><dd>If a service sent no data, the line stops. It is never joined up to look tidy.</dd></div>
<div><dt>Nothing is left out quietly</dt><dd>When a legend or table runs out of room it prints +N. A panel type that isn't ready shows its data as a table.</dd></div>
<div><dt>Colour is never the only signal</dt><dd>Warnings carry a shape and a value as well. Pick No colour above to check.</dd></div>
</dl></section>

<section><h2>Where it stands</h2>
<div class="state">
<div><h3>Works today</h3><ul><li>All 14 M1 core panel types (time series, row, stat, gauge, bar gauge, state timeline, status history, table, pie &amp; donut, bar chart, text, heatmap, histogram, geomap)</li><li>Opening local dashboard JSON files and rendering recorded query responses via <code>--frames</code></li><li>Exact unretouched cell-buffer SVG export (<code>--format svg</code>)</li><li>Kaamos, Paper, and No-colour themes with <code>NO_COLOR</code> support</li></ul></div>
<div class="next"><h3>Next, in this order</h3><ul><li>M2: Mouse-first interactive TUI, keyboard bindings, and PTY byte tests</li><li>M2.4: herdr live data source &amp; plugin, opt-in pane metadata publisher, <code>tuifana listen</code>, and unified backend</li><li>M2.45: Standalone Work table (<code>tuifana work</code>), safe read-only git facts, notes board, custom classes, auto pages, and multi-machine SSH forwarding</li><li>M2.46: Opt-in Session insight (thread map, agent-session health flags, clean handover summary)</li><li>M2.5 &amp; Attention: <code>0600</code> Unix socket, <code>tuifana mcp</code>, <code>tuifana pop</code>, universal hooks, before-and-after check, and <code>tuifana-classify</code></li><li>M3: Live Prometheus / VictoriaMetrics first, Grafana HTTP &amp; Live + SQLite WAL, and a Prometheus-compatible query API</li><li>M4: Combined lenses across dashboards</li></ul></div>
</div></section>

<section><h2>Explore</h2>
<dl>
<div><dt><a href="gallery.html">Panel Gallery</a></dt><dd>All 14 core panel types rendered from <code>examples/panel-atlas.json</code> with complex Grafana options.</dd></div>
<div><dt><a href="compare.html">Side-by-Side Comparison</a></dt><dd>Exact recorded-frame comparison harness against throwaway Grafana without logos or menus.</dd></div>
<div><dt><a href="keys.html">Keys &amp; Mouse</a></dt><dd>Every mouse action, paired keyboard shortcut, and named socket command.</dd></div>
<div><dt><a href="agent.html">Agent API &amp; Hooks</a></dt><dd>Socket methods, MCP tools, universal event schema, hooks, classifier service, and before-and-after checks.</dd></div>
<div><dt><a href="https://github.com/taituo/tuifana/blob/main/docs/DESIGN.md">Design</a> · <a href="https://github.com/taituo/tuifana/blob/main/docs/PLAN.md">Plan</a> · <a href="https://github.com/taituo/tuifana/blob/main/docs/STATUS.md">Status</a></dt><dd>Architecture contract, milestone order, and live verification results.</dd></div>
</dl></section>
</main>
{FOOTER_HTML}
<script>
const $=i=>document.getElementById(i),c=$('c'),g=c.getContext('2d'),stage=$('stage'),w=$('w'),cache={{}};
let theme='kaamos',touched=false;
const css=n=>getComputedStyle(document.documentElement).getPropertyValue(n).trim();
const load=t=>cache[t]??=fetch(`assets/demo-${{t}}.json`).then(r=>{{if(!r.ok)throw Error(r.status);return r.json()}});
const dots=[[0,0],[0,1],[0,2],[1,0],[1,1],[1,2],[0,3],[1,3]];
function glyph(ch,x,y,W,H,bold){{
  const o=ch.codePointAt(0),R=(a,b,w,h)=>{{const X=Math.round(a),Y=Math.round(b);g.fillRect(X,Y,Math.max(1,Math.round(a+w)-X),Math.max(1,Math.round(b+h)-Y))}};
  if(o>=0x2800&&o<0x2900){{const r=Math.max(.55,W*.15);g.beginPath();for(let k=0;k<8;k++)if((o-0x2800)>>k&1){{const X=x+W*(.25+.5*dots[k][0]),Y=y+H*(.125+.25*dots[k][1]);g.moveTo(X+r,Y);g.arc(X,Y,r,0,7)}}g.fill()}}
  else if(o>=0x2581&&o<=0x2588){{const h=H*(o-0x2580)/8;R(x,y+H-h,W,h)}}
  else if(o>=0x2589&&o<=0x258f)R(x,y,W*(0x2590-o)/8,H);
  else if(o===0x2580)R(x,y,W,H/2);
  else if(o===0x2590)R(x+W/2,y,W/2,H);
  else if(o>=0x2591&&o<=0x2593){{g.globalAlpha=(o-0x2590)*.25;R(x,y,W,H);g.globalAlpha=1}}
  else if(o===0x2500)R(x,y+H/2,W,Math.max(1,H/20));
  else if(o===0x2550){{R(x,y+H*.42,W,Math.max(1,H/20));R(x,y+H*.58,W,Math.max(1,H/20))}}
  else if(ch!==' '){{g.font=`${{bold?700:400}} ${{W/.602}}px ${{css('--term')}}`;g.fillText(ch,x,y+H*.74)}}
}}
async function draw(){{
  const t=theme,n=+w.value;let d;
  try{{d=await load(t)}}catch{{$('txt').textContent='The preview could not load. Reload the page, or run: cargo run -- demo';document.querySelector('.text').open=true;return}}
  if(t!==theme||n!==+w.value)return;
  const rows=d.frames[n],dpr=Math.min(devicePixelRatio||1,3),s=getComputedStyle(stage),room=stage.clientWidth-parseFloat(s.paddingLeft)-parseFloat(s.paddingRight);
  const W=Math.max(6,Math.floor(Math.max(5.6,Math.min(10,room/n))*dpr)),H=W*2,fg0=css('--snow'),bg0=css('--night');
  c.width=W*n;c.height=H*rows.length;c.style.width=c.width/dpr+'px';c.style.height=c.height/dpr+'px';
  g.fillStyle=bg0;g.fillRect(0,0,W*n,H*rows.length);
  let txt='';
  rows.forEach((r,y)=>{{let x=0;for(const[str,f,b,fl]of r){{let F=d.colors[f]||fg0,B=d.colors[b]||bg0;if(fl&2)[F,B]=[B,F];const L=[...str];
    g.fillStyle=B;g.fillRect(x*W,y*H,L.length*W,H);g.fillStyle=F;for(const ch of L){{glyph(ch,x*W,y*H,W,H,fl&1);x++}}txt+=str}}txt=txt.trimEnd()+'\\n'}});
  $('txt').textContent=txt;$('wo').textContent=n+' columns';
}}
function fit(){{if(!touched)w.value=Math.max(48,Math.min(160,Math.round((stage.clientWidth-40)/9.2/8)*8));draw()}}
w.addEventListener('input',()=>{{touched=true;draw()}});
document.querySelectorAll('[name=t]').forEach(r=>r.addEventListener('change',()=>{{theme=r.value;document.documentElement.dataset.theme=theme;draw()}}));
let q;addEventListener('resize',()=>{{cancelAnimationFrame(q);q=requestAnimationFrame(fit)}});
document.querySelector('[name=t][value=kaamos]').checked=true;fit();
</script>
</body>
</html>
"""
    (DOCS / "index.html").write_text(content, encoding="utf-8")


def build_gallery() -> None:
    atlas_path = ROOT / "examples" / "panel-atlas.json"
    frames_path = ROOT / "compare" / "fixtures" / "panel-atlas.frames.json"
    atlas = json.loads(atlas_path.read_text(encoding="utf-8"))

    GALLERY_DIR.mkdir(parents=True, exist_ok=True)
    cards = []
    for p in walk_panels(atlas.get("panels", [])):
        ptype = p.get("type", "")
        pid = int(p["id"])
        title = p.get("title", ptype)
        if ptype == "row":
            w, h = 76, 2
        elif ptype in ("timeseries", "geomap"):
            w, h = 78, 17
        else:
            w, h = 72, 14
        fname = f"panel-{pid}-{ptype}.svg"
        render_svg(atlas_path, frames_path, pid, w, h, GALLERY_DIR / fname)
        desc = p.get("description") or f"Grafana panel type '{ptype}' rendered purely into terminal cells."
        cards.append(
            f"""<article class="card">
<div class="card-head"><h3>{html.escape(title)}</h3><span class="badge ok">{html.escape(ptype)}</span></div>
<p class="card-meta">{html.escape(desc)}</p>
<img src="assets/gallery/{html.escape(fname)}" alt="{html.escape(title)} rendered by TUIFANA as SVG" loading="lazy">
</article>"""
        )

    body = f"""<div class="intro">
<h1>Panel Gallery</h1>
<p>Every M1 panel type rendered directly from <code>examples/panel-atlas.json</code> and recorded NordShop query responses via <code>tuifana render --format svg</code> with zero post-processing.</p>
</div>
<section class="sec">
<div class="card-grid">
{"".join(cards)}
</div>
</section>"""

    (DOCS / "gallery.html").write_text(
        page_shell(
            "Gallery — TUIFANA",
            "All 14 core Grafana panel types rendered purely by TUIFANA.",
            "gallery.html",
            body,
        ),
        encoding="utf-8",
    )


def build_keys() -> None:
    body = """<div class="intro">
<h1>Keys, Mouse &amp; Commands</h1>
<p>Every mouse gesture has a paired keyboard binding and a named socket command. No UI-only actions. Interactive TUI controls land in M2; CLI flags below work today.</p>
</div>

<section class="sec sec-grid">
<div><h2>Working CLI commands</h2><p class="card-meta">Available right now in M1 + Steps C–D.</p></div>
<div class="tbl-wrap"><table>
<thead><tr><th>Command</th><th>Purpose</th></tr></thead>
<tbody>
<tr><td><code>tuifana demo --width 130</code></td><td>Render the built-in 14-panel showcase dashboard in ANSI, text, or SVG.</td></tr>
<tr><td><code>tuifana render --dashboard FILE --frames FILE --panel ID --format svg</code></td><td>Render one panel from a Grafana dashboard JSON and recorded query responses.</td></tr>
<tr><td><code>tuifana export-frames --dashboard FILE --out FILE</code></td><td>Export deterministic NordShop story frames in Grafana <code>/api/ds/query</code> format.</td></tr>
</tbody></table></div>
</section>

<section class="sec sec-grid">
<div><h2>Mouse &amp; keyboard map <span class="badge next">M2</span></h2><p class="card-meta">Contract from <code>docs/DESIGN.md</code> and <code>docs/PLAN.md</code>. Bottom bar shows only keys active in the current build.</p></div>
<div class="tbl-wrap"><table>
<thead><tr><th>Mouse</th><th>Key</th><th>Command</th><th>Effect</th></tr></thead>
<tbody>
<tr><td>Click panel</td><td><code>h j k l</code> / arrows</td><td><code>panel.focus</code></td><td>Focus panel (ember left rail).</td></tr>
<tr><td>Click row header</td><td><code>Enter</code> on row</td><td><code>row.toggle</code></td><td>Fold or expand a dashboard row.</td></tr>
<tr><td>Double-click title</td><td><code>+</code> / <code>-</code></td><td><code>panel.zoom</code></td><td>Toggle full-screen panel (4 space levels: Wall, Grid, Panel, Point).</td></tr>
<tr><td>Hover plot</td><td><code>.</code></td><td><code>crosshair.move</code></td><td>Shared crosshair &amp; tooltip across all time panels.</td></tr>
<tr><td>Drag time plot</td><td><code>t</code></td><td><code>time.set</code></td><td>Select an explicit time range.</td></tr>
<tr><td>Mouse wheel</td><td><code>z</code> / <code>Z</code></td><td><code>time.zoom</code></td><td>Zoom time around the cursor.</td></tr>
<tr><td>Shift + wheel</td><td><code>[</code> / <code>]</code></td><td><code>time.pan</code></td><td>Pan time window or walk zoom history.</td></tr>
<tr><td>Double-click plot</td><td><code>Backspace</code></td><td><code>time.zoom</code></td><td>Zoom out time window.</td></tr>
<tr><td>Ctrl + wheel on Y</td><td><code>0</code></td><td><code>y.scale</code></td><td>Scale Y axis or reset to auto.</td></tr>
<tr><td>Click legend entry</td><td><code>1..9</code></td><td><code>series.isolate</code></td><td>Isolate one series cleanly.</td></tr>
<tr><td>Ctrl + click legend</td><td><code>Shift+1..9</code></td><td><code>series.toggle</code></td><td>Toggle visibility of one series.</td></tr>
<tr><td>Click table header</td><td><code>s</code></td><td><code>table.sort</code></td><td>Sort table by column asc/desc.</td></tr>
<tr><td>Drag column edge</td><td><code>&lt;</code> / <code>&gt;</code></td><td><code>table.resize</code></td><td>Resize table column width interactively.</td></tr>
<tr><td>—</td><td><code>Space</code> then <code>c</code></td><td><code>lens.create</code></td><td>Mark panels across dashboards and open a combined lens (M4).</td></tr>
</tbody></table></div>
</section>"""

    (DOCS / "keys.html").write_text(
        page_shell(
            "Keys & Mouse — TUIFANA",
            "Mouse gestures, keyboard bindings, and named commands in TUIFANA.",
            "keys.html",
            body,
        ),
        encoding="utf-8",
    )


def build_agent() -> None:
    body = """<div class="intro">
<h1>Agent API, Hooks &amp; Classifier <span class="badge next">Planned</span></h1>
<p><strong>Everything on this page is planned and not implemented yet.</strong> Humans and coding agents will share one small ID space (<code>d1</code>, <code>d1:p4</code>, <code>l2</code>) and one command surface over a <code>0600</code> Unix socket and stdio MCP server after M2, M2.4 (herdr &amp; backend), M2.45 (Work), and M2.46 (Session insight).</p>
</div>

<section class="sec sec-grid">
<div><h2>MCP &amp; Socket surface <span class="badge next">Planned · M2.5</span></h2><p class="card-meta">Planned newline-delimited JSON at <code>$XDG_RUNTIME_DIR/tuifana/&lt;session&gt;.sock</code> (mode <code>0600</code>) and <code>tuifana mcp</code> over stdio.</p></div>
<div class="tbl-wrap"><table>
<thead><tr><th>Method / Tool</th><th>Surface</th><th>Planned behaviour</th></tr></thead>
<tbody>
<tr><td><code>panel_find</code> / <code>panel_list</code></td><td>Read</td><td>Search panels across loaded dashboards by title, query, tags, or unit.</td></tr>
<tr><td><code>panel_read</code></td><td>Read</td><td>Return <code>summary</code> (last/min/max/mean/trend/gaps/threshold), <code>json</code>, <code>text</code>, or <code>csv</code>.</td></tr>
<tr><td><code>panel_show</code> / <code>panel_pin</code> / <code>panel_dismiss</code></td><td>Act</td><td>Bring a panel into view, pin it against rotation, or dismiss it for the current topic.</td></tr>
<tr><td><code>view_combine</code></td><td>Act</td><td>Build cherry-picked views mixing panels from several dashboards by id.</td></tr>
<tr><td><code>time_set</code> / <code>wait_for</code></td><td>Act / Read</td><td>Set time range or block until a condition such as <code>last(cpu) &gt; 90 for 2m</code> holds.</td></tr>
<tr><td><code>panel_before_after</code></td><td>Read</td><td>Compare equal windows before and after a deploy/mark with sample counts and noise level (always states <em>after</em>, never <em>because of</em>).</td></tr>
<tr><td><code>classify</code></td><td>Read</td><td>Rank candidate panels for a redacted context event with score in <code>0..=1</code> and plain reason, or <code>abstain</code>.</td></tr>
<tr><td><code>note_add</code> / <code>note_list</code> / <code>note_update</code> / <code>note_link</code></td><td>Work (M2.45)</td><td>Add and edit an agent's own notes (never deleting or rewriting a person's note); note text returned to agents is marked as data, not instructions.</td></tr>
<tr><td><code>tuifana pop d1:p4</code></td><td>CLI</td><td>Open one panel alone in a new herdr or tmux pane linked to session time.</td></tr>
</tbody></table></div>
</section>

<section class="sec sec-grid">
<div><h2>Any agent: universal event schema &amp; hooks <span class="badge next">Planned · M2.5+</span></h2><p class="card-meta">Planned adapters mapping every agent into one small versioned JSON schema carrying <code>agent</code> and <code>session_id</code> so multiple concurrent agents can be tracked.</p></div>
<div>
<dl>
<div><dt>Direct ingestion (any tool, script, git hook, or CI job)</dt><dd>Send the documented schema via <code>tuifana event</code> (flags or JSON on stdin) or directly to the socket. Any MCP-capable agent can call MCP tools with zero hooks.</dd></div>
<div><dt>Hook adapters (<code>tuifana hook</code> — always exits 0, &lt; 50 ms)</dt><dd>Planned in order against each tool's official docs with recorded fixtures and shipped (never auto-installed) configs: (1) Claude Code, Codex (with explicit user trust-review notice), and Antigravity CLI (required; gaps filled via the herdr status watcher); (2) Kiro CLI V3 &amp; IDE via standalone <code>.kiro/hooks/*.json</code> (V3 only); (3) OpenCode small plugin.</dd></div>
<div><dt>Optional herdr watcher</dt><dd>Reads only agent status and working directory for agents without hooks; pane text is never read unless the user explicitly enables it.</dd></div>
</dl>
<pre class="codeblock"><code>{
  "schema_version": 1,
  "agent": "codex",
  "session_id": "sess-42",
  "kind": "deploy",
  "service": "checkout",
  "exit_code": 1,
  "files": ["services/checkout/cart_lock.sql"],
  "summary": "deploy checkout v4.18.0 failed health check"
}</code></pre>
</div>
</section>

<section class="sec sec-grid">
<div><h2>Any model: <code>tuifana-classify</code> <span class="badge next">Planned · M2.5+</span></h2><p class="card-meta">Planned <code>Classifier</code> trait with five providers and <code>tuifana classify eval</code>.</p></div>
<dl>
<div><dt>Rules + local BM25 (default)</dt><dd>TOML rules plus local BM25 over titles, descriptions, queries, labels, and units. Zero network, zero model download, immediate answer on every hook.</dd></div>
<div><dt>Tiny local feedback model &amp; local ONNX embeddings</dt><dd>Learns strictly from local kept/pinned/dismissed feedback, or uses a user-supplied/explicitly-fetched local ONNX embedding model.</dd></div>
<div><dt>OpenAI-compatible endpoint &amp; local command provider</dt><dd>Supports Ollama, llama.cpp, vLLM, LM Studio, gateways, or any user-configured CLI command (JSON stdin/stdout, config-only — never configurable over socket, MCP, or dashboard).</dd></div>
<div><dt>Strict safety boundaries</dt><dd>Read-only toward Grafana; secrets redacted before storage; non-loopback endpoints off until explicitly enabled per address and receive only redacted events + panel titles (never metric values, file contents, or prompts); API keys from env/command only; dashboard text always marked as untrusted data, never instructions.</dd></div>
</dl>
</section>

<section class="sec sec-grid">
<div><h2>herdr, Work &amp; Session insight <span class="badge next">Planned · M2.4 / M2.45 / M2.46</span></h2><p class="card-meta">Planned local agent-operations stack designed to work standalone without Grafana.</p></div>
<dl>
<div><dt>herdr integration &amp; unified backend (M2.4)</dt><dd>Live herdr socket source (<code>tuifana herd</code>), <code>herdr-plugin.toml</code>, opt-in <code>pane.report_metadata</code> publisher, <code>tuifana listen</code> (JSON lines, Influx, Prometheus remote write, OTLP), and headless <code>tuifana serve</code>.</dd></div>
<div><dt>Work (M2.45)</dt><dd>Standalone <code>tuifana work</code> table over agent sessions, worktrees, and notes; read-only untrusted-repo git facts; Notes board; stable-ID custom classes; auto pages; multi-machine SSH Unix socket forwarding; separate never-evicted SQLite WAL database.</dd></div>
<div><dt>Session insight (M2.46)</dt><dd>Strictly opt-in per agent (off by default); reads transcripts via wadachi normalised adapter or direct readers, redacts secrets first, produces a topic thread map, agent-session health flags, and a human-reviewed clean handover summary.</dd></div>
</dl>
</section>"""

    (DOCS / "agent.html").write_text(
        page_shell(
            "Agent API (Planned) — TUIFANA",
            "Planned Unix socket, MCP stdio tools, universal hooks, attention engine, classifier, Work, and Session insight design.",
            "agent.html",
            body,
        ),
        encoding="utf-8",
    )


def build_compare() -> None:
    suites = [
        (
            "panel-atlas",
            ROOT / "examples" / "panel-atlas.json",
            ROOT / "compare" / "fixtures" / "panel-atlas.frames.json",
        ),
        (
            "incident-room",
            ROOT / "examples" / "incident-room.json",
            ROOT / "compare" / "fixtures" / "incident-room.frames.json",
        ),
    ]

    COMPARE_DIR.mkdir(parents=True, exist_ok=True)
    graf_dir = COMPARE_DIR / "grafana"

    rows_html = []
    for suite_name, dash_path, frames_path in suites:
        dash = json.loads(dash_path.read_text(encoding="utf-8"))
        for p in walk_panels(dash.get("panels", [])):
            ptype = p.get("type", "")
            if ptype == "row":
                continue
            pid = int(p["id"])
            title = p.get("title", f"Panel {pid}")
            w = 80 if p.get("gridPos", {}).get("w", 12) >= 14 else 68
            h = 18 if ptype in ("timeseries", "geomap") else 14

            svg_name = f"{suite_name}-panel-{pid}-{ptype}.svg"
            svg_path = COMPARE_DIR / svg_name
            render_svg(dash_path, frames_path, pid, w, h, svg_path)

            # Look for matching Grafana solo PNG under docs/assets/compare/grafana/<suite>/ or flat.
            graf_candidates = [
                graf_dir / suite_name / f"panel-{pid}-{ptype}.png",
                graf_dir / f"{suite_name}-panel-{pid}-{ptype}.png",
            ]
            if suite_name == "incident-room":
                graf_candidates.append(graf_dir / f"panel-{pid}-{ptype}.png")
            graf_png = next((c for c in graf_candidates if c.exists()), None)

            # Show a comparison pair ONLY when BOTH the TUIFANA SVG and Grafana PNG exist.
            if svg_path.exists() and graf_png is not None:
                rel_png = graf_png.relative_to(DOCS).as_posix()
                rows_html.append(
                    f"""<article class="card">
<div class="card-head"><h3>{html.escape(title)}</h3><span class="badge ok">{html.escape(suite_name)} · {html.escape(ptype)}</span></div>
<div class="cmp-row">
  <div class="cmp-slot"><span class="cmp-label">TUIFANA (exact cell-buffer SVG, recorded frames)</span><img src="assets/compare/{html.escape(svg_name)}" alt="TUIFANA SVG render of {html.escape(title)}" loading="lazy"></div>
  <div class="cmp-slot"><span class="cmp-label">Grafana OSS (solo panel, same recorded frames &amp; range)</span><img src="{html.escape(rel_png)}" alt="Grafana solo render of {html.escape(title)}" loading="lazy"></div>
</div>
</article>"""
                )

    if rows_html:
        pairs_section = f"""<div style="display:grid;gap:1.5rem;margin-top:1.75rem">
{"".join(rows_html)}
</div>"""
    else:
        pairs_section = """<p class="card-meta" style="margin-top:1.5rem">No Grafana solo PNG pairs are committed to <code>docs/assets/compare/grafana/</code> in this build yet. Run <code>./compare/capture-grafana.sh</code> locally (plain <code>podman</code> or <code>docker</code> on <code>127.0.0.1</code>) and copy the captured PNGs into <code>docs/assets/compare/grafana/&lt;suite&gt;/</code>, then re-run <code>python3 scripts/build-docs.py</code>. Standalone TUIFANA SVGs for every panel are available on the <a href="gallery.html">Gallery</a> page.</p>"""

    body = f"""<div class="intro">
<h1>Side-by-Side Comparison</h1>
<p>Honest comparison against real Grafana OSS using identical recorded <code>/api/ds/query</code> responses and a fixed time range. TUIFANA SVGs are unretouched terminal cell buffers; Grafana panels are captured solo without logos or menus. Captured with Grafana 11.4.0 on made-up demo data.</p>
<p>Only pairs where both sides are set up fairly are shown here; the table sparkline column and map value layer remain excluded until verified on Grafana.</p>
</div>
<section class="sec">
<pre class="codeblock"><code># 1. Regenerate all TUIFANA comparison SVGs locally (no containers):
./compare/render-tuifana.sh

# 2. Capture matching solo Grafana PNGs via throwaway 127.0.0.1 container (podman or docker):
./compare/capture-grafana.sh [--browser /path/to/chromium]</code></pre>
{pairs_section}
</section>"""

    (DOCS / "compare.html").write_text(
        page_shell(
            "Compare — TUIFANA",
            "Side-by-side comparison of TUIFANA exact SVGs against solo Grafana panels on identical recorded data.",
            "compare.html",
            body,
        ),
        encoding="utf-8",
    )


def _check_js_strings_and_brackets(js_src: str, label: str) -> None:
    """Pure-Python JS syntax guard: catches raw newlines in string literals and unbalanced brackets."""
    in_str: str | None = None
    in_line_comment = False
    in_block_comment = False
    escaped = False
    stack: list[tuple[str, int]] = []
    pairs = {"(": ")", "[": "]", "{": "}"}
    closing = {")", "]", "}"}
    line = 1
    i = 0
    n = len(js_src)
    while i < n:
        ch = js_src[i]
        nxt = js_src[i + 1] if i + 1 < n else ""
        if ch == "\n":
            if in_str in ("'", '"'):
                raise ValueError(f"{label}: line {line}: unescaped newline inside {in_str} string literal")
            in_line_comment = False
            line += 1
            i += 1
            continue
        if in_line_comment:
            i += 1
            continue
        if in_block_comment:
            if ch == "*" and nxt == "/":
                in_block_comment = False
                i += 2
            else:
                i += 1
            continue
        if in_str is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == in_str:
                in_str = None
            i += 1
            continue
        if ch == "/" and nxt == "/":
            in_line_comment = True
            i += 2
            continue
        if ch == "/" and nxt == "*":
            in_block_comment = True
            i += 2
            continue
        if ch in ("'", '"', "`"):
            in_str = ch
            i += 1
            continue
        if ch in pairs:
            stack.append((pairs[ch], line))
        elif ch in closing:
            if not stack or stack[-1][0] != ch:
                raise ValueError(f"{label}: line {line}: unmatched '{ch}'")
            stack.pop()
        i += 1
    if in_str is not None:
        raise ValueError(f"{label}: unterminated {in_str} string literal")
    if stack:
        exp, ln = stack[-1]
        raise ValueError(f"{label}: unclosed delimiter from line {ln} (expected '{exp}')")


def validate_generated_html_scripts() -> None:
    """Verify every inline <script> block in every generated docs/*.html page is valid JS."""
    script_re = re.compile(r"<script(?:\s[^>]*)?>(.*?)</script>", re.DOTALL | re.IGNORECASE)
    node_bin = shutil.which("node")
    checked = 0
    for html_path in sorted(DOCS.glob("*.html")):
        text = html_path.read_text(encoding="utf-8")
        for idx, m in enumerate(script_re.finditer(text)):
            js_src = m.group(1)
            if not js_src.strip():
                continue
            label = f"{html_path.name}#script[{idx}]"
            _check_js_strings_and_brackets(js_src, label)
            if node_bin:
                with tempfile.NamedTemporaryFile("w", suffix=".js", encoding="utf-8", delete=True) as tmp:
                    tmp.write(js_src)
                    tmp.flush()
                    res = subprocess.run([node_bin, "--check", tmp.name], capture_output=True, text=True)
                    if res.returncode != 0:
                        raise RuntimeError(f"Invalid JS in {label}:\n{res.stderr}")
            checked += 1
    print(f"Validated {checked} inline <script> block(s) across docs/*.html" + (" (with node --check)" if node_bin else " (pure-Python guard)"))


def main() -> int:
    subprocess.run(["cargo", "build", "--manifest-path", str(ROOT / "Cargo.toml"), "--quiet"], check=True)
    subprocess.run(
        [sys.executable, str(ASSETS / "gen_renders.py"), str(BIN), str(ASSETS)],
        check=True,
    )
    build_index()
    build_gallery()
    build_keys()
    build_agent()
    build_compare()
    validate_generated_html_scripts()
    print("Built docs site cleanly under docs/ (index, gallery, keys, agent, compare)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
