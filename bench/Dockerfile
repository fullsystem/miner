# Benchmark only — not the shipped image.
#
# Builds both miners and measures sha256d hashrate on the CPU that runs it.
# cpuminer-opt picks its code path at compile time (-march=native), so build
# and run this image on the same machine you mine on: a result from another
# CPU says nothing about yours.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    git build-essential autoconf automake libtool pkg-config ca-certificates \
    libcurl4-openssl-dev libssl-dev libjansson-dev libgmp-dev zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*

# The engine the product used before cpuminer-opt, kept as the reference point
RUN git clone --depth 1 --branch v2.5.1 https://github.com/pooler/cpuminer.git /pooler
RUN cd /pooler && ./autogen.sh && ./configure CFLAGS="-O3" && make -j"$(nproc)"

# The engine the product ships, built for this exact CPU: the ceiling the
# bundled variants in ../Dockerfile can reach
RUN git clone --depth 1 --branch v26.1 https://github.com/JayDDee/cpuminer-opt.git /opt
RUN cd /opt && ./autogen.sh && CFLAGS="-O3 -march=native -Wall" ./configure --with-curl && make -j"$(nproc)"

COPY run.sh /run.sh
CMD ["sh", "/run.sh"]
