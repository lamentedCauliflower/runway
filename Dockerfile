# The Worker's image: built with the offline sqlx data, so no database is needed.
FROM rust:1.99-slim-trixie AS build
ENV SQLX_OFFLINE=true CARGO_INCREMENTAL=0
# ring, through rustls, compiles C.
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /build

# The dependencies first, against empty crates, so a source change reuses them.
COPY Cargo.toml Cargo.lock ./
COPY storage/Cargo.toml storage/Cargo.toml
COPY worker/Cargo.toml worker/Cargo.toml
RUN mkdir -p storage/src worker/src \
 && touch storage/src/lib.rs \
 && echo 'fn main() {}' > worker/src/main.rs \
 && cargo build --release --locked \
 && rm -rf storage/src worker/src

COPY .sqlx .sqlx
COPY migrations migrations
COPY storage storage
COPY worker worker
# COPY keeps the sources' timestamps, which may be older than the stub build,
# so cargo would reuse the empty crates. Touch them to make it see the change.
RUN find storage worker -name '*.rs' -exec touch {} +
RUN cargo build --release --locked

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin runway
COPY --from=build /build/target/release/runway-worker /usr/local/bin/runway-worker
USER runway
ENTRYPOINT ["/usr/local/bin/runway-worker"]
