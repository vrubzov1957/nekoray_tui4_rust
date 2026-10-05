# The zapret container exit (ADR-0041, handbook §3).
#
# Two things about this image are decisions rather than defaults, and both are recorded here because
# the obvious alternative is wrong in a way that only shows up at run time:
#
# * The base is **Debian**, not Alpine. `nfqws` is a static ELF and would run on either, but the
#   pinned `sing-box` for `aarch64-unknown-linux-gnu` is the **glibc** build — `upstream/sing-box.toml`
#   pins the `-glibc` asset — so a musl base would need `gcompat` or a second upstream pin. One base
#   that runs the pinned artefact unchanged is worth the image size, and it keeps ADR-0028's "fetch,
#   never build" true for this tier as well.
#
# * The binaries are **copied in**, never fetched here. They come from `xtask`, which verifies the
#   pinned digests (ADR-0028), and `scripts/zapret-ctr.sh` generates the build context. An image that
#   fetched its own binaries would be a second place a version is decided, and the failure would be
#   "the container runs a different engine than the host compiled for".
#
# `ca-certificates` is not optional: the resolver obligation (verdict §5) is discharged with DNS over
# TLS, which needs a trust store.
FROM debian:bookworm-slim

RUN apt-get update \
 && apt-get install --no-install-recommends --yes ca-certificates nftables \
 && rm -rf /var/lib/apt/lists/*

COPY bin/nfqws /usr/local/bin/nfqws
COPY bin/sing-box /usr/local/bin/sing-box
COPY entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 0755 /usr/local/bin/nfqws /usr/local/bin/sing-box /usr/local/bin/entrypoint.sh

# The second engine family, zapret2's `nfqws2` and the `lua/` directory it loads (ADR-0076).
#
# Under `/opt/zapret2` rather than beside `nfqws` in `/usr/local/bin`, and that path is not a
# preference: `neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR` names `/opt/zapret2/lua`, and the
# compiler emits absolute `--lua-init=@/opt/zapret2/lua/<module>.lua` for every program. The image
# therefore has to place the modules exactly there or every z2 argv would name files that do not
# exist — and `nfqws2` treats a missing Lua module as "no such function" rather than as an error, so
# the engine would start and desynchronise nothing.
#
# The binary and the Lua are copied from the same pinned release and verified together by
# `scripts/zapret-ctr.sh`, which builds this context. They are never fetched here, for the same
# reason as the two binaries above.
COPY zapret2/nfqws2 /opt/zapret2/nfqws2
COPY zapret2/lua /opt/zapret2/lua
RUN chmod 0755 /opt/zapret2/nfqws2

# The engine resolves the names in its argv against its working directory and never reads `EXEDIR`
# (handbook §12.2), so where the assets are mounted is part of the interface rather than a
# convenience. `scripts/zapret-ctr.sh` mounts the bundle's `assets/` here.
WORKDIR /zapret

ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
