#!/usr/bin/env sh
# Publishes wiki/ to the repository's GitHub wiki.
# Enable the wiki in the repository settings and create any first page once in the
# browser (GitHub creates the wiki git repository on the first save).
#
#   scripts/publish-wiki.sh Dev-Waheed/laravel-shopkit
set -eu
REPO="${1:?usage: scripts/publish-wiki.sh Dev-Waheed/laravel-shopkit}"
python3 scripts/build-wiki.py --repo "$REPO"
TMP="$(mktemp -d)"
git clone "https://github.com/${REPO}.wiki.git" "$TMP"
find "$TMP" -maxdepth 1 -name '*.md' -delete
cp wiki/*.md "$TMP"/
cd "$TMP"
git add -A
git commit -s -m "docs: sync wiki from docs/" || echo "wiki already up to date"
git push
