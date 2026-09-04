# ADR-0010: Release/update trust model
Status: accepted
Date: 2026-09-03

## Decision
Release artifacts and sing-box are version-pinned and digest-verified. Stable self-update requires a signed manifest and versioned atomic install switch; the bootstrap release workflow fails closed until literal sing-box digests and signing are present.
