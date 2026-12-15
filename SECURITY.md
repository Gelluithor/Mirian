# Security policy

Mirian controls a Bitcoin node, so we take security reports seriously.

## Supported versions

Until version 1.0, only the latest release receives security fixes.

## Reporting a vulnerability

**Please do not report security issues in public issues, discussions or pull requests.**

Report privately through GitHub:
[**Report a vulnerability**](https://github.com/Gelluithor/mirian/security/advisories/new)
(Security tab → *Report a vulnerability*).

Please include:

- the affected version or commit,
- steps to reproduce or a proof of concept,
- the impact you expect (for example: authentication bypass, access to the node's RPC,
  privilege escalation through `mirian-helper`).

You can expect an acknowledgement within 7 days. We will keep you informed about the fix
and credit you in the advisory unless you prefer to stay anonymous.

## Scope

In scope: the `mirian` server, `mirian-helper`, the web UI, the install script and
release artifacts. Vulnerabilities in Bitcoin Core or electrs themselves should be reported
to those projects.
