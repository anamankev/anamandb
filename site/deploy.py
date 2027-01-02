#!/usr/bin/env python3
"""Puts the site on Vercel: python3 site/deploy.py [project name]. Uses VERCEL_TOKEN if it is set."""
import hashlib, json, os, pathlib, sys, time, urllib.error, urllib.request

here, name = pathlib.Path(__file__).parent, (sys.argv[1:] or ["hopdb"])[0]
FILES = ["index.html", "style.css", "app.js", "worker.js", "hopdb.wasm"] + sorted(f"downloads/{f.name}" for f in (here / "downloads").glob("*"))


def call(path, body=None, method=None, **headers):
    if token := os.environ.get("VERCEL_TOKEN"):
        headers["Authorization"] = "Bearer " + token
    if isinstance(body, dict):
        body, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
    try:
        with urllib.request.urlopen(urllib.request.Request("https://api.vercel.com" + path, body, headers, method=method), timeout=60) as r:
            return json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        sys.exit(f"Vercel said {e.code}: {e.read().decode()[:400]}")


files = []
for f in FILES:
    data = (here / f).read_bytes()
    sha = hashlib.sha1(data).hexdigest()
    call("/v2/files", data, **{"Content-Type": "application/octet-stream", "x-vercel-digest": sha})
    files.append({"file": f, "sha": sha, "size": len(data)})
d = call("/v13/deployments?skipAutoDetectionConfirmation=1", {"name": name, "target": "production", "files": files, "projectSettings": {"framework": None}})
for _ in range(40):
    if d.get("readyState") in ("READY", "ERROR", "CANCELED"):
        break
    time.sleep(1.5)
    d = call("/v13/deployments/" + d["id"])
print(d.get("readyState"), "https://" + (d.get("alias") or [d["url"]])[0])
