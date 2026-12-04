# Security policy

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub's **Report a vulnerability** button on this repository (private vulnerability reporting). Do not open a public issue.

We aim to acknowledge reports within 3 days and to ship a fix within 30 days for high-severity issues. We will credit you in the advisory unless you ask us not to. We follow a 90-day coordinated disclosure window.

Issues in the Shopify platform itself belong with Shopify, not here.

## Supported versions

Only the latest `0.x` release receives security fixes until `1.0`.

## What we care about most

Anything that lets a request act on a shop other than the verified one, bypass session-token checks, forge or replay webhooks or proxy requests, change billing state without Shopify's confirmation, or expose tokens.
