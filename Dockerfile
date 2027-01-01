FROM rust:1.99-slim-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY migrations/ migrations/
COPY console/ console/
RUN cargo build --release --locked --jobs 2
RUN install -m 0644 "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" /build/COPYRIGHT-library.html

FROM debian:bookworm-slim
COPY --from=build /build/target/release/keldryon /usr/local/bin/keldryon
COPY LICENSE THIRD_PARTY_LICENSES.txt /usr/local/share/keldryon/
COPY --from=build /build/COPYRIGHT-library.html /usr/local/share/keldryon/
USER 65532:65532
EXPOSE 7350
ENTRYPOINT ["keldryon"]
