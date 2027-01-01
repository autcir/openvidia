# Security policy

## Reporting

Report vulnerabilities privately through
[GitHub private vulnerability reporting](https://github.com/autcir/openvidia-harness/security/advisories/new)
when available. If that feature is unavailable, use the maintainer contact
already listed in [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Do not include
credentials or exploit details in public issues.

Include the affected version/commit, operating system, reproduction steps,
impact and a redacted example where possible. Maintainer responses and fixes
are best effort; this project does not promise a fixed response deadline.
Fixes are developed on `main` for the current release line. Older versions do
not have a guaranteed backport policy; use the latest published release and
check its release notes.

## Access boundaries

- The proxy binds IPv4 and, where available, IPv6 loopback. It is intended for
  a trusted local user environment.
- Administrative `/api/*` and `/ops/*` requests require the control token and
  are checked for permitted browser origins and host headers. The dashboard
  receives its token at launch and stores it in session storage.
- Inference `/v1/*` is deliberately unauthenticated. Any process able to reach
  it can consume the configured provider quota. The control token does not
  protect this inference endpoint.
- A reverse proxy, SSH forward or tailnet forwarding rule can make a loopback
  service reachable by other users. TLS alone does not restrict access. Add
  independent authentication and authorization before sharing access, or
  keep the service local.
- API keys and control tokens are cleartext local secrets. File permissions
  reduce accidental exposure; they do not protect against malicious code
  running as the same user.

## Data and credentials

Model requests leave the machine for NVIDIA or an explicitly configured
fallback provider. Installing a local proxy does not make inference offline.
Review the destination before submitting sensitive prompts or tool results.
NVIDIA Build metadata is discovery information, not proof of API access or
model capability; selectable IDs must still come from the API catalog.

Never commit key files, tokens, provider credentials or unredacted logs.
Revoke exposed credentials with their provider. Do not publish dashboard URLs
containing `?token=`, screenshots of revealed keys, or configuration backups.
Fallback provider keys are resolved from the explicitly configured environment
variable names; protect the service environment as well as configuration files.

## Releases and rollback

Releases are Rust tarballs attached to a GitHub tag. Verify the published
`.sha256` before installing; the checksum detects a corrupted download or a
mismatch with the published artifact, but it is not an independent signature.
Read [rollback](docs/rust/ROLLBACK.md) for the archived Python tree and the
configuration contract.

External-fork code must not run on the persistent self-hosted runner. Pull request
checks run on CircleCI, whose GitHub App never starts a pipeline for a forked pull
request, and the workflows that still use the self-hosted runner (site publish
and release) run only for pushes to `main` and for tags. Maintainers should review
fork changes and test them in an isolated environment. Authentication failures, unauthorized administrative
access, leaked keys, unsafe release replacement and remote-data injection in the
dashboard are appropriate private security reports.
