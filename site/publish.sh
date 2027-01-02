#!/bin/sh
# Puts the built site on GitHub Pages: one fresh commit on the gh-pages branch, main is not touched.
# Run dist/build.py (the downloads) and site/build.py first.
set -e
cd "$(dirname "$0")"
for f in hopdb.wasm card.png downloads/SHA256SUMS; do [ -f "$f" ] || { echo "site/$f is missing: build first"; exit 1; }; done
(cd downloads && sha256sum -c --quiet SHA256SUMS)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/downloads"
cp index.html card.png style.css app.js worker.js hopdb.wasm "$tmp"
cp downloads/SHA256SUMS downloads/hopdb-* "$tmp/downloads"
touch "$tmp/.nojekyll" # serve the files as they are
export GIT_INDEX_FILE="$tmp.index"
git --work-tree="$tmp" add -A -f "$tmp"
tree=$(git write-tree)
rm -f "$GIT_INDEX_FILE"
unset GIT_INDEX_FILE
git push --force origin "$(git commit-tree "$tree" -m "Website from $(git rev-parse --short HEAD)${1:+

$1}"):refs/heads/gh-pages"
