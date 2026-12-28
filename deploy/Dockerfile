# syntax=docker/dockerfile:1

# ---------- build ----------
FROM rust:1-bookworm AS build
WORKDIR /src

# Copy only what the CLI needs; docs/README are embedded by include_str! in mcp.rs.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY docs ./docs
COPY examples ./examples
COPY README.md ./

RUN cargo build --release -p redforge-cli --bin redforge

# ---------- runtime ----------
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgcc-s1 \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /srv/redforge \
    && chown 10001:10001 /srv/redforge

COPY --from=build --chown=10001:10001 /src/target/release/redforge /usr/local/bin/redforge
COPY --chown=10001:10001 examples/ /srv/redforge/examples/

USER 10001:10001
WORKDIR /srv/redforge
EXPOSE 7878

ENTRYPOINT ["redforge"]
CMD ["gui", "--no-open", "--port", "7878", "--dir", "/srv/redforge"]
