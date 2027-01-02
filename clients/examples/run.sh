#!/bin/sh
# Runs each example against a fresh sample graph on port 7979 and records code and output for the website.
# Build the engine and the Java and TypeScript clients first.
set -e
cd "$(dirname "$0")"
bin=${HOPDB_BIN:-../../target/release/hopdb}
tmp=$(mktemp -d)
trap 'kill $pid 2>/dev/null; rm -rf "$tmp"' EXIT
"$bin" demo --db "$tmp/demo.hop" >/dev/null
"$bin" serve --db "$tmp/demo.hop" >/dev/null & pid=$!
sleep 1
mkdir -p "$tmp/node_modules"; ln -s "$(realpath ../typescript)" "$tmp/node_modules/hopdb"; cp example.ts "$tmp/example.mts"
java -cp ../java/target/classes Example.java > "$tmp/Java" 2>"$tmp/err" || { cat "$tmp/err"; exit 1; }
PYTHONPATH=../python python3 example.py > "$tmp/Python"
node "$tmp/example.mts" > "$tmp/TypeScript"
(cd go && go run .) > "$tmp/Go"
python3 - "$tmp" <<'EOF'
import json, pathlib, sys
runs = {"Java": ("Example.java", "java -cp ../java/target/classes Example.java"), "TypeScript": ("example.ts", "node example.ts"), "Python": ("example.py", "python3 example.py"), "Go": ("go/main.go", "go run .")}
out = {k: {"src": pathlib.Path(f).read_text().replace("\t", "    ").strip(), "run": c, "out": pathlib.Path(sys.argv[1], k).read_text().strip()} for k, (f, c) in runs.items()}
pathlib.Path("output.json").write_text(json.dumps(out, indent=1))
for k, v in out.items():
    print("==", k + "\n" + v["out"])
EOF
