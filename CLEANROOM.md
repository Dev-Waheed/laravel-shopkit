# Clean-room rules

ShopKit is an independent implementation. It is written from public platform documentation, not from the source code of any other Shopify app library. This file is the rulebook every contributor (human or AI agent) follows.

## Why

[Kyon147/laravel-shopify](https://github.com/Kyon147/laravel-shopify) is an MIT-licensed PHP package. Copying it would be legal with attribution, but this project is a different design in a different language, and we want nobody to be able to say otherwise. A written process with logged sources is how we show that.

## Two roles

| Role | May read | May not read |
| --- | --- | --- |
| **Spec writer** | shopify.dev docs and changelog; Shopify CLI docs; Laravel Rust docs and docs.rs; laravel-shopify's README, wiki feature list, release notes and security-advisory text (behaviour only); titles and descriptions of public issues | Source code, tests, diffs or commits of laravel-shopify or any other Shopify app library; any page that quotes their code |
| **Implementer** | `spec/SPEC.md`, `spec/vectors/`, shopify.dev, Laravel Rust docs, docs.rs for our dependencies | Everything the spec writer may not read, and the spec writer's raw research notes |

A solo maintainer plays both roles in **separate sessions**, and AI agents get separate sessions with these allow-lists in their prompt.

## Hard rules

1. Never paste, translate or paraphrase code from another Shopify app library, including from memory.
2. Every MUST rule in `spec/SPEC.md` names its public source.
3. Every source the spec writer used is listed in `PROVENANCE.md` with the date it was read.
4. Use our own vocabulary: `VerifiedShop`, `InstalledShop`, receipts, `TokenManager`. Do not mirror another project's file, class or config names.
5. Reverse-engineering tools (for example REA, `morluto/rea`) may only observe **your own** development app talking to Shopify (redirects, headers, token-exchange shapes, webhook headers). They must never be pointed at another library's source.
6. Every commit is signed off (`git commit -s`, DCO). The sign-off states you had the right to submit it.
7. Pull requests tick the provenance checkbox in the PR template.

## If a copy ever slips in

Remove it in a public commit, note it in `PROVENANCE.md`, and rewrite the part from the spec in a fresh session.
