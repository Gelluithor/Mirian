# A systemd-booting image of a supported distribution, for testing install.sh
# and the installation wizard (see run.sh).
ARG IMAGE=debian:12
FROM ${IMAGE}
RUN if command -v apt-get >/dev/null; then \
        apt-get -o Acquire::Retries=5 update && \
        DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=5 install -y --no-install-recommends \
            systemd systemd-sysv dbus polkitd curl ca-certificates procps python3 && \
        apt-get clean; \
    else \
        dnf install -y --setopt=install_weak_deps=False --setopt=retries=5 systemd dbus polkit curl-minimal \
            ca-certificates procps-ng python3 shadow-utils util-linux && dnf clean all; \
    fi
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
