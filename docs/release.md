# Release notes for maintainers

A public stable build is intentionally blocked while any `upstream/sing-box.toml` SHA-256 field is empty. Generate/update literal upstream digests, run all native gates, real `sing-box check` fixtures, package smoke tests and platform signing/notarization before removing the guard.

The bootstrap `xtask sing-box` verifies GitHub's release-asset SHA-256 dynamically for development fetches. This is adequate for a dev bootstrap, not the handbook's final stable supply-chain pin.
