# The busfactor-rs image: `serve` on port 8080, for podman or docker.
#
#   podman build -t busfactor-rs .
#   docker build -f Containerfile -t busfactor-rs .
#
# The runtime stage has the binary and nothing else that it would not need:
# no shell, no git, no credentials. Repositories and output come in only as
# mounted folders; URLs are cloned over https by the binary itself. See the
# README for how to run it, and scripts/container-check.sh for its check.

# The toolchain is pinned here; rust-toolchain.toml stays out of the build
# context (.dockerignore), so rustup does not fetch another one.
FROM docker.io/library/rust:1.100.1-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p busfactor-rs-cli \
    && cp target/release/busfactor-rs /busfactor-rs

# glibc and libgcc only, as the binary needs; runs as user nonroot (65532).
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /busfactor-rs /usr/local/bin/busfactor-rs
# The container's own network: 0.0.0.0 there is reachable only through the
# port the host publishes, such as -p 127.0.0.1:8080:8080.
ENV BUSFACTOR_LISTEN=0.0.0.0 \
    BUSFACTOR_PORT=8080 \
    BUSFACTOR_NO_OPEN=true
# Readable by every user: the README runs the image with --user as the
# caller, who could not enter /home/nonroot, and gix reads git's attribute
# and config files below HOME.
ENV HOME=/tmp
WORKDIR /tmp
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/busfactor-rs"]
CMD ["serve"]
