FROM ubuntu:24.04

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl git build-essential pkg-config \
  && rm -rf /var/lib/apt/lists/*

USER ubuntu
ENV HOME=/home/ubuntu
ENV RUSTUP_HOME=/home/ubuntu/.rustup
ENV CARGO_HOME=/home/ubuntu/.cargo
ENV PATH=/home/ubuntu/.cargo/bin:/usr/local/bin:${PATH}

RUN curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
  | sh -s -- -y --default-toolchain 1.93.0 --profile minimal --component rustfmt,clippy \
  && mkdir -p /tmp/tools \
  && curl -fsSL https://github.com/casey/just/releases/download/1.59.0/just-1.59.0-x86_64-unknown-linux-musl.tar.gz \
  | tar -xz -C /tmp/tools \
  && mv /tmp/tools/just /home/ubuntu/.cargo/bin/just \
  && curl -fsSL https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.2/cargo-deny-0.22.2-x86_64-unknown-linux-musl.tar.gz \
  | tar -xz -C /tmp/tools \
  && mv /tmp/tools/cargo-deny-0.22.2-x86_64-unknown-linux-musl/cargo-deny /home/ubuntu/.cargo/bin/cargo-deny \
  && curl -fsSL https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-x86_64-unknown-linux-musl.tar.gz \
  | tar -xz -C /tmp/tools \
  && mv /tmp/tools/cargo-machete-v0.10.1-x86_64-unknown-linux-musl/cargo-machete /home/ubuntu/.cargo/bin/cargo-machete \
  && curl -LsSf https://get.nexte.st/latest/linux | tar -xz -C /home/ubuntu/.cargo/bin \
  && rm -rf /tmp/tools
