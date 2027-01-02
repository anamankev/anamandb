#!/usr/bin/env python3
"""Builds the website: compiles the engine to WebAssembly and puts docs/QUERY.md and clients/examples into index.html.
Needs `rustup target add wasm32-wasip1`. Then serve this folder with any static file server."""
import html, json, pathlib, re, shutil, subprocess

root = pathlib.Path(__file__).parent.parent
subprocess.run(["cargo", "build", "-q", "--lib", "--profile", "web", "--target", "wasm32-wasip1"], cwd=root, check=True)
shutil.copy(root / "target/wasm32-wasip1/web/hopdb.wasm", root / "site/hopdb.wasm")

def inline(s):
    s = html.escape(s, quote=False)
    s = re.sub(r"`([^`]+)`", r"<code>\1</code>", s)
    return re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", s)

out, lines, i = [], (root / "docs/QUERY.md").read_text().splitlines()[1:], 0
while i < len(lines):
    l = lines[i]
    if l.startswith("```"):
        j = lines.index("```", i + 1)
        out.append("<pre>" + html.escape("\n".join(lines[i + 1 : j]), quote=False) + "</pre>")
        i = j
    elif l.startswith("## "):
        out.append(f'<h2 id="docs-{l[3:].lower().replace(" ", "-")}">{inline(l[3:])}</h2>')
    elif l.startswith("|"):
        rows = []
        while i < len(lines) and lines[i].startswith("|"):
            rows.append([c.strip() for c in lines[i].strip("|").split("|")])
            i += 1
        cells = lambda r, t: "<tr>" + "".join(f"<{t}>{inline(c)}</{t}>" for c in r) + "</tr>"
        out.append('<table class="stack"><thead>' + cells(rows[0], "th") + "</thead><tbody>" + "".join(cells(r, "td") for r in rows[2:]) + "</tbody></table>")
        continue
    elif l.strip():
        out.append(f"<p>{inline(l)}</p>")
    i += 1
code = json.loads((root / "clients/examples/output.json").read_text())  # made by clients/examples/run.sh
page = root / "site/index.html"
text = re.sub(r"(/\*code\*/).*?(/\*end\*/)", lambda m: m[1] + json.dumps(code).replace("<", "\\u003c") + m[2], page.read_text(), flags=re.S)
page.write_text(re.sub(r"(<!--docs-->).*?(<!--/docs-->)", lambda m: m[1] + "\n".join(out) + m[2], text, flags=re.S))
listing = root / "site/downloads/files.json"  # made by dist/build.py
if listing.exists():
    rows = "".join(f'<tr data-sys="{x["system"]}"><td><b>{x["system"]}</b></td><td>{x["kind"]}</td><td class="m">{x["size"] / 1e6:.1f} MB</td><td><a class="btn" href="downloads/{x["file"]}" download hidden>Download</a></td></tr>' for x in json.loads(listing.read_text()))
    page.write_text(re.sub(r"(<!--files-->).*?(<!--/files-->)", lambda m: m[1] + rows + m[2], page.read_text(), flags=re.S))
print("site/ is ready:", (root / "site/hopdb.wasm").stat().st_size // 1000, "KB of engine")
