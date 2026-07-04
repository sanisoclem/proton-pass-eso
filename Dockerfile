FROM rust:1.95-bookworm AS build-cli
ARG PASS_CLI_TAG=2.2.2
RUN apt-get update && apt-get install -y --no-install-recommends \
  git perl make pkg-config clang libsqlite3-dev \
  && rm -rf /var/lib/apt/lists/*
RUN git clone --depth 1 --branch "${PASS_CLI_TAG}" \
  https://github.com/protonpass/pass-cli /src/pass-cli
WORKDIR /src/pass-cli
RUN cargo build --release -p pass-cli \
  && install -m 0755 target/release/pass-cli /out-pass-cli

FROM rust:1.95-bookworm AS build-bridge
WORKDIR /src/pass-bridge
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release \
  && install -m 0755 target/release/pass-bridge /out-pass-bridge

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
  ca-certificates libsqlite3-0 \
  && rm -rf /var/lib/apt/lists/* \
  && useradd --system --uid 65532 --create-home --home-dir /home/bridge bridge \
  && install -d -m 0700 -o bridge -g bridge /session

COPY --from=build-cli /out-pass-cli /usr/local/bin/pass-cli
COPY --from=build-bridge /out-pass-bridge /usr/local/bin/pass-bridge

USER 65532:65532
ENV HOME=/home/bridge \
  PROTON_PASS_SESSION_DIR=/session \
  PROTON_PASS_KEY_PROVIDER=fs \
  PROTON_PASS_DISABLE_TELEMETRY=1 \
  BRIDGE_LISTEN_ADDR=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/pass-bridge"]
