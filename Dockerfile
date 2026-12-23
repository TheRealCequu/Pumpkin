FROM ubuntu:26.04

ARG TARGETARCH
ARG TARGETVARIANT
ARG PHYNIX_TAG=latest
ARG USE_X64_V3=auto
# For Bukkit, Spigot, Paper and Folia plugins. Without it the image is about 200 MB smaller.
ARG JAVA=true

RUN apt-get -o Acquire::Retries=3 update && \
    DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3 install -y --no-install-recommends curl ca-certificates netcat-openbsd \
        $([ "${JAVA}" = "true" ] && echo openjdk-25-jre-headless) && \
    case "${TARGETARCH}" in \
        "amd64") \
            if [ "${TARGETVARIANT}" = "v3" ] || [ "${USE_X64_V3}" = "true" ]; then \
                BIN_ARCH="X64-v3"; \
            elif [ "${USE_X64_V3}" = "auto" ] && /lib64/ld-linux-x86-64.so.2 --help 2>/dev/null | grep -q "x86-64-v3 (supported"; then \
                BIN_ARCH="X64-v3"; \
            else \
                BIN_ARCH="X64"; \
            fi \
            ;; \
        "arm64") BIN_ARCH="ARM64" ;; \
        *) echo "Unsupported architecture: ${TARGETARCH}" && exit 1 ;; \
    esac && \
    if [ "${PHYNIX_TAG}" = "latest" ]; then \
        DOWNLOAD_URL="https://github.com/TheRealCequu/PhynixMC/releases/latest/download/phynix-${BIN_ARCH}-Linux"; \
    else \
        DOWNLOAD_URL="https://github.com/TheRealCequu/PhynixMC/releases/download/${PHYNIX_TAG}/phynix-${BIN_ARCH}-Linux"; \
    fi && \
    curl -fsSL --retry 3 "${DOWNLOAD_URL}" -o /usr/local/bin/phynix && \
    chmod +x /usr/local/bin/phynix && \
    apt-get purge -y --auto-remove curl && \
    rm -rf /var/lib/apt/lists/* && \
    groupadd -g 2613 phynix && \
    useradd -u 2613 -g phynix -m -d /phynix phynix && \
    chown -R phynix:phynix /phynix

WORKDIR /phynix
USER phynix:phynix

ENV RUST_BACKTRACE=1
EXPOSE 25565 19132 19132/udp

ENTRYPOINT [ "phynix" ]

HEALTHCHECK --interval=30s --timeout=3s --retries=3 \
    CMD nc -z 127.0.0.1 25565 || exit 1
