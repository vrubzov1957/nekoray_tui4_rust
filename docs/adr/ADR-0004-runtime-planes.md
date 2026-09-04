# ADR-0004: Primary/TUN/AUX runtime planes
Status: accepted
Date: 2026-09-03

## Decision
Rust is the control plane and external sing-box is the data plane. Primary, privileged TUN sidecar, and AUX are independently planned/supervised; TUN routes through Primary SOCKS.
