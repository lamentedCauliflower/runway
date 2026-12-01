# The Worker's and runway-api's image: built with the offline sqlx data, so no
# database is needed.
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
COPY api/Cargo.toml api/Cargo.toml
COPY worker/Cargo.toml worker/Cargo.toml
RUN mkdir -p storage/src api/src worker/src \
 && touch storage/src/lib.rs \
 && echo 'fn main() {}' > api/src/main.rs \
 && echo 'fn main() {}' > worker/src/main.rs \
 && cargo build --release --locked \
 && rm -rf storage/src api/src worker/src

COPY .sqlx .sqlx
COPY migrations migrations
COPY storage storage
COPY api api
COPY worker worker
# The stub build left empty crates, and COPY keeps source timestamps old enough
# that cargo may reuse them; clear the workspace crates so the real ones build.
RUN cargo clean -p runway-storage -p runway-worker -p runway-api \
 && cargo build --release --locked

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin runway
COPY --from=build /build/target/release/runway-worker /usr/local/bin/runway-worker
COPY --from=build /build/target/release/runway-api /usr/local/bin/runway-api
USER runway
ENTRYPOINT ["/usr/local/bin/runway-worker"]
