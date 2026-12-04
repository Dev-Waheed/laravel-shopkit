#!/usr/bin/env python3
"""Builds the GitHub wiki from docs/.

docs/ is the source of truth. This script copies every guide into wiki/ with GitHub
wiki page names, rewrites links between pages, points images and repository files at
GitHub, and writes _Sidebar.md and _Footer.md.

    python3 scripts/build-wiki.py --repo Dev-Waheed/laravel-shopkit

Then publish (see scripts/publish-wiki.sh).
"""
import argparse
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
WIKI = ROOT / "wiki"

PAGES = {
    "README.md": "Home",
    "installation.md": "Installation",
    "configuration.md": "Configuration",
    "frontend.md": "Frontend",
    "recipes.md": "Recipes",
    "architecture.md": "Architecture",
    "authentication.md": "Authentication",
    "api.md": "Admin-API",
    "webhooks.md": "Webhooks",
    "billing.md": "Billing",
    "app-proxy.md": "App-Proxy",
    "tokens.md": "Tokens",
    "hooks.md": "Hooks",
    "extensions.md": "Extensions",
    "security.md": "Security",
    "core-without-laravel.md": "Using-shopkit-core-without-Laravel",
    "commands.md": "Commands",
    "routes.md": "Routes",
    "database.md": "Database",
    "glossary.md": "Glossary",
    "testing.md": "Testing",
    "deployment.md": "Deployment",
    "app-store-checklist.md": "App-Store-Checklist",
    "troubleshooting.md": "Troubleshooting",
    "faq.md": "FAQ",
    "upgrading.md": "Upgrading",
    "migrating-from-laravel-shopify.md": "Migrating-from-laravel-shopify",
}

SIDEBAR = [
    ("Start here", ["README.md", "installation.md", "configuration.md", "frontend.md", "recipes.md"]),
    ("Guides", ["architecture.md", "authentication.md", "api.md", "webhooks.md", "billing.md", "app-proxy.md",
                "tokens.md", "hooks.md", "extensions.md", "security.md", "core-without-laravel.md"]),
    ("Reference", ["commands.md", "routes.md", "database.md", "glossary.md"]),
    ("Shipping", ["testing.md", "deployment.md", "app-store-checklist.md", "troubleshooting.md", "faq.md",
                  "upgrading.md", "migrating-from-laravel-shopify.md"]),
]

LINK = re.compile(r"(\]\()([^)\s]+)(\))")
SRC = re.compile(r'((?:src|srcset)=")([^"]+)(")')


def title(page: str) -> str:
    if page == "README.md":
        return "Home"
    first = (DOCS / page).read_text().splitlines()
    for line in first:
        if line.startswith("# "):
            return line[2:].strip()
    return PAGES[page].replace("-", " ")


def rewrite(target: str, repo: str, branch: str) -> str:
    if re.match(r"^[a-z]+://", target) or target.startswith("#") or target.startswith("mailto:"):
        return target
    path, _, anchor = target.partition("#")
    anchor = f"#{anchor}" if anchor else ""
    if path in PAGES:
        return PAGES[path] + anchor
    if path.startswith("../"):
        repo_path = path[3:]
        if repo_path.startswith("assets/") and re.search(r"\.(svg|png|jpg|gif)$", repo_path):
            # The wiki shows PNG copies: SVG files served from raw URLs do not always render.
            repo_path = re.sub(r"\.svg$", ".png", repo_path)
            return f"https://raw.githubusercontent.com/{repo}/{branch}/{repo_path}"
        return f"https://github.com/{repo}/blob/{branch}/{repo_path}{anchor}"
    if path and not path.startswith("/"):
        return f"https://github.com/{repo}/blob/{branch}/docs/{path}{anchor}"
    return target


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", default="Dev-Waheed/laravel-shopkit")
    parser.add_argument("--branch", default="main")
    args = parser.parse_args()

    WIKI.mkdir(exist_ok=True)
    for old in WIKI.glob("*.md"):
        old.unlink()

    for source, name in PAGES.items():
        text = (DOCS / source).read_text()
        text = LINK.sub(lambda m: m.group(1) + rewrite(m.group(2), args.repo, args.branch) + m.group(3), text)
        text = SRC.sub(lambda m: m.group(1) + rewrite(m.group(2), args.repo, args.branch) + m.group(3), text)
        note = f"\n\n---\n<sub>This page is generated from [`docs/{source}`](https://github.com/{args.repo}/blob/{args.branch}/docs/{source}). Edit it there.</sub>\n"
        (WIKI / f"{name}.md").write_text(text.rstrip() + note)

    lines = [f'<p align="center"><a href="https://github.com/{args.repo}"><img src="https://raw.githubusercontent.com/{args.repo}/{args.branch}/assets/logo.png" width="72" alt="ShopKit"></a></p>', ""]
    for section, pages in SIDEBAR:
        lines.append(f"**{section}**")
        lines.append("")
        for page in pages:
            lines.append(f"- [{title(page)}]({PAGES[page]})")
        lines.append("")
    lines.append(f"[API reference (docs.rs)](https://docs.rs/laravel-shopkit) · [Repository](https://github.com/{args.repo})")
    (WIKI / "_Sidebar.md").write_text("\n".join(lines) + "\n")

    (WIKI / "_Footer.md").write_text(
        f"ShopKit · MIT · [Changelog](https://github.com/{args.repo}/blob/{args.branch}/CHANGELOG.md) · "
        f"[Report a vulnerability](https://github.com/{args.repo}/security/advisories/new) · "
        "Not affiliated with Shopify Inc. or Laravel Holdings Inc.\n"
    )
    print(f"wrote {len(PAGES)} pages to {WIKI}")


if __name__ == "__main__":
    main()
