# Security Policy

## Reporting a vulnerability

Do not report an unpatched vulnerability in a public issue or pull request.
Use GitHub's private vulnerability reporting feature for `supermem613/soda` when
it is enabled. If it is unavailable, contact repository owner Marcus Markiewicz
(`marcusm`) through a private channel and request a secure disclosure path.

Include the affected version or commit, impact, and the smallest useful
reproduction. Do not send credentials or customer data.

## Security ownership

Marcus Markiewicz (`marcusm`) owns vulnerability triage, incident response, and
dependency updates for this repository.

## Dependencies and release artifacts

Rust dependency changes must update `rust/Cargo.lock` and pass the policy in
`rust/deny.toml` and the Rust test gates.

Every released standalone binary package must include its CycloneDX SBOM and
third-party notices. The CI candidate provenance manifest is unsigned evidence;
it is not a release signature or signed attestation.
