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
      org.opencontainers.image.version="0.1.0-beta.rc.3" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.source="https://github.com/Aionema/Aionema" \
      org.opencontainers.image.revision=$REVISION
RUN <<'SH'
set -eu
export DEBIAN_FRONTEND=noninteractive
# Use the distribution packages for host utilities. Leave the vendor stack
# shipped by CUDA, ROCm and oneAPI images at its matching version.
if [ -f /etc/apt/sources.list.d/ubuntu.sources ]; then
    set -- -o Dir::Etc::sourcelist=/etc/apt/sources.list.d/ubuntu.sources -o Dir::Etc::sourceparts=-
fi
apt-get "$@" update
apt-get "$@" install -y --no-install-recommends python3 python3-pip ca-certificates

# Fail a mismatched image build without touching any host GPU or kernel driver.
has_pair() {
    runtime=$1
    blas=$2
    shift 2
    for dir do
        if [ -r "$dir/$runtime" ] && [ -r "$dir/$blas" ]; then return 0; fi
    done
    return 1
}
case "$COMPUTE_VARIANT" in
    cpu) ;;
    cuda)
        set -- /usr/local/cuda/lib64 /usr/local/cuda/targets/*-linux/lib /usr/lib/*-linux-gnu /usr/lib64 /usr/lib
        has_pair libcudart.so.12 libcublas.so.12 "$@" || has_pair libcudart.so.13 libcublas.so.13 "$@"
        ;;
    rocm)
        test "$(dpkg --print-architecture)" = amd64
        set -- /opt/rocm/lib /opt/rocm/lib64 /usr/lib/x86_64-linux-gnu /usr/lib64 /usr/lib
        has_pair libamdhip64.so.6 librocblas.so.4 "$@" || has_pair libamdhip64.so.7 librocblas.so.5 "$@"
        ;;
    intel)
        apt-get "$@" install -y --no-install-recommends ocl-icd-libopencl1 intel-opencl-icd
        test -s /etc/OpenCL/vendors/intel.icd
        ;;
    opencl)
        apt-get "$@" install -y --no-install-recommends ocl-icd-libopencl1 mesa-opencl-icd
        test -s /etc/OpenCL/vendors/rusticl.icd
        ;;
    oneapi)
        test "$(dpkg --print-architecture)" = amd64
        ldconfig -p | grep -q 'libze_loader.so.1 ' || apt-get "$@" install -y --no-install-recommends libze1
        ldconfig -p | grep -q 'libze_intel_gpu.so.1 ' || apt-get "$@" install -y --no-install-recommends libze-intel-gpu1
        ;;
    *) echo "Unsupported COMPUTE_VARIANT" >&2; exit 1 ;;
esac
rm -rf /var/lib/apt/lists/*
groupadd --system --gid 10001 aionema
useradd --system --uid 10001 --gid aionema --home-dir /data aionema
install -d -o aionema -g aionema /data /usr/share/doc/aionema
SH
RUN --mount=type=bind,source=packaging/oneapi.cpp,target=/tmp/oneapi.cpp <<'SH'
set -eu
if [ "$COMPUTE_VARIANT" = oneapi ]; then
    install -d /usr/local/lib/aionema
    icpx -std=c++17 -fsycl -O2 -ffp-model=precise -fPIC -shared /tmp/oneapi.cpp \
        -o /usr/local/lib/aionema/libaionema_oneapi.so
    python3 -c 'import ctypes; ctypes.CDLL("/usr/local/lib/aionema/libaionema_oneapi.so").aionema_oneapi_project_v1'
fi
SH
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
