#!/usr/bin/env sh
# One-time: publishes this folder to https://github.com/Dev-Waheed/laravel-shopkit
set -e
cd "$(dirname "$0")"

git init -b main
git add .
git reset -q .git-publish.sh
git commit -s -m "feat: ShopKit 0.1.0, Shopify app toolkit for Laravel Rust

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
Claude-Session: https://claude.ai/code/session_01DRC6WcNHFT9GWGMyxGX5VY"
git remote add origin https://github.com/Dev-Waheed/laravel-shopkit.git
git push -u origin main
echo "Done: https://github.com/Dev-Waheed/laravel-shopkit"
