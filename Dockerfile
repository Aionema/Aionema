ARG RUNTIME_IMAGE=debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
FROM rust:1.85.0-bookworm@sha256:0ff31c9ffa641a62e48d543fb00b4960955ea375f40776f40f585b89e654cc5e AS build
RUN apt-get update && apt-get install -y --no-install-recommends python3 && rm -rf /var/lib/apt/lists/*
WORKDIR /work
COPY Cargo.toml Cargo.lock LICENSE ./
COPY crates ./crates
COPY plugins ./plugins
COPY assets/brand/aionema.svg ./assets/brand/aionema.svg
ARG REVISION=unversioned
ARG SOURCE_URL
ENV AIONEMA_BUILD_REVISION=$REVISION AIONEMA_BUILD_SOURCE_URL=$SOURCE_URL
COPY packaging/package.py ./packaging/package.py
RUN cargo build --locked --release --workspace --bins --features aionema-research/wasm-controller,aionema-research/ethos5m,aionema-gateway/ethos5m \
    && python3 packaging/package.py notices --out /work/packaging-notices

FROM ${RUNTIME_IMAGE}
USER root
ARG COMPUTE_VARIANT=cpu
ARG REVISION=unversioned
LABEL org.opencontainers.image.title="Aionema 恒宇" \
      org.opencontainers.image.version="0.1.0-beta.0.rc.1" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.source="https://github.com/Aionema/Aionema" \
      org.opencontainers.image.revision=$REVISION
RUN apt-get update && apt-get install -y --no-install-recommends python3 python3-pip ca-certificates \
    && if [ "$COMPUTE_VARIANT" = intel ]; then apt-get install -y --no-install-recommends ocl-icd-libopencl1 intel-opencl-icd; fi \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 aionema && useradd --system --uid 10001 --gid aionema --home-dir /data aionema \
    && install -d -o aionema -g aionema /data /usr/share/doc/aionema
COPY --from=build /work/target/release/aionema /work/target/release/aionema-replay /work/target/release/aionema-ledger /work/target/release/aionema-study /work/target/release/aionema-attention /work/target/release/aionema-reflect /work/target/release/aionema-society /work/target/release/aionema-import /work/target/release/aionema-ethos /usr/local/bin/
COPY docs/guides/recall-policy.wat docs/guides/recall-policy.wasm /usr/share/doc/aionema/
COPY --from=build /work/LICENSE /usr/share/doc/aionema/LICENSE
COPY --from=build /work/packaging-notices/ /usr/share/doc/aionema/
USER 10001:10001
ENV AIONEMA_DATA=/data AIONEMA_LISTEN=0.0.0.0:8787
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8787
HEALTHCHECK --interval=10s --timeout=4s --start-period=5s --retries=3 CMD ["aionema","health"]
ENTRYPOINT ["aionema"]
CMD ["serve"]
