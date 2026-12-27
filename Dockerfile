# ── Stage 1: build cpuminer-opt from source, one binary per CPU level ──
# Building from source (instead of committing a binary) keeps the image
# auditable and enables multi-arch: buildx compiles natively on amd64/arm64.
#
# cpuminer-opt picks its SHA-256 code path at compile time, so a single
# generic binary would leave the CPU's SHA instructions unused. Each variant
# below is compiled for one instruction-set level; src/cpu.rs picks the
# fastest one the CPU can run when the container starts. Keep both lists in
# step: a variant name here is a file name there.
FROM debian:bookworm-slim AS cpuminer-build
RUN apt-get update && apt-get install -y --no-install-recommends \
    git build-essential autoconf automake libtool pkg-config ca-certificates \
    libcurl4-openssl-dev libssl-dev libjansson-dev libgmp-dev zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*
RUN git clone --depth 1 --branch v26.1 https://github.com/JayDDee/cpuminer-opt.git /src
WORKDIR /src
RUN set -eu; \
    case "$(dpkg --print-architecture)" in \
      amd64) variants="baseline=-march=x86-64 \
                       avx2=-march=x86-64-v3,-maes \
                       avx2-sha=-march=x86-64-v3,-maes,-msha \
                       avx512=-march=x86-64-v4,-maes \
                       avx512-sha=-march=x86-64-v4,-maes,-msha" ;; \
      arm64) variants="baseline=-march=armv8-a \
                       sha2=-march=armv8-a+crypto" ;; \
      *) echo "unsupported architecture" >&2; exit 1 ;; \
    esac; \
    ./autogen.sh; \
    mkdir /out; \
    for variant in $variants; do \
      name="${variant%%=*}"; \
      flags="$(echo "${variant#*=}" | tr ',' ' ')"; \
      echo "== building cpuminer-$name with $flags"; \
      make distclean >/dev/null 2>&1 || true; \
      CFLAGS="-O3 $flags -Wall" ./configure --with-curl >/dev/null; \
      make -j"$(nproc)" >/dev/null; \
      strip -s cpuminer; \
      cp cpuminer "/out/cpuminer-$name"; \
    done; \
    ls -la /out

# ── Stage 2: build the Rust app ─────────────────────────────────
FROM rust:1.96-slim-bookworm AS app-build
WORKDIR /app
# Dependency cache layer: build an empty main first
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release \
    && rm -rf src
COPY src ./src
COPY assets ./assets
RUN touch src/main.rs && cargo build --release

# ── Stage 3: final image ────────────────────────────────────────
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    libcurl4 libjansson4 libgmp10 ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home --shell /usr/sbin/nologin miner

COPY --from=cpuminer-build /out/ /usr/local/bin/
COPY --from=app-build /app/target/release/miner /usr/local/bin/miner

USER miner
ENV PORT=3500
EXPOSE 3500

CMD ["miner"]
