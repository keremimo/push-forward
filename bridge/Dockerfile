# Jammy: glibc 2.35, as on the Push. Wine from WineHQ, the version that runs there.
FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f

# Snapshot: same packages on every day. apt checks Ubuntu's signature, so TLS without check is fine
# here: no certificates in the image yet. Snapshot is slow, so curl takes from the normal archive
# what is still there. apt looks only at the size of such a file, so we check the SHA-256: LIST is
# the SHA-256 of the list of all packages with their SHA-256. New packages: build, take it from the error.
ARG LIST=78fdfd71ef62b793b68cf91c0ae0c230510691c422f0e1c0dd88985e2692678a
RUN set -e; \
    for pocket in jammy jammy-updates jammy-security; do \
        echo "deb http://snapshot.ubuntu.com/ubuntu/20261222T000000Z $pocket main universe"; \
    done >/etc/apt/sources.list; \
    printf 'Acquire::https::Verify-Peer "false";\nAcquire::Retries "20";\n' >/etc/apt/apt.conf.d/99snapshot; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl; \
    set -- g++ g++-mingw-w64-x86-64-posix git meson ninja-build patch pkg-config procps xvfb \
        libdbus-1-dev libx11-dev libxcb1-dev \
        libunwind8 libfreetype6 libfontconfig1 libxext6 libxcursor1 libxi6 libxrandr2 libxrender1 \
        libxcomposite1 libxfixes3 libxinerama1; \
    cd /var/cache/apt/archives; \
    apt-get install -y --no-install-recommends --print-uris -o Acquire::ForceHash=SHA256 "$@" | \
        sed -n "s/^'\(http[^']*\)' \([^ ]*\) [0-9]* SHA256:/\1 \2 /p" | LC_ALL=C sort >/tmp/uris; \
    [ -s /tmp/uris ] || { echo 'apt gave no list of packages'; exit 1; }; \
    awk '{ print $3 "  " $2 }' /tmp/uris >/tmp/sums; \
    echo "$LIST  /tmp/sums" | sha256sum -c - || { sha256sum /tmp/sums; exit 1; }; \
    xargs -P 12 -L 1 sh -c 'now=http://archive.ubuntu.com/ubuntu/pool/${0#*/pool/}; \
        curl -fsSL -o "$1" "$now" || curl -fsSL --retry 9 -o "$1" "$0" || \
        { echo "$1: not on archive.ubuntu.com and not on snapshot.ubuntu.com"; exit 1; }' </tmp/uris; \
    sha256sum --quiet -c /tmp/sums; \
    apt-get install -y --no-install-recommends "$@"; \
    apt-get clean; \
    rm -rf /var/lib/apt/lists/* /tmp/uris /tmp/sums

RUN set -e; cd /tmp; \
    get() { \
        curl -fsSLO "https://dl.winehq.org/wine-builds/ubuntu/pool/main/w/wine-staging/$1"; \
        echo "$2  $1" | sha256sum -c -; \
        dpkg-deb -x "$1" /; \
        rm "$1"; \
    }; \
    get wine-staging-amd64_9.21~jammy-1_amd64.deb a38ce8d2a370c5795ff635002484d8b0a3e1bad79412e5ae192d90c28a58d577; \
    get wine-staging_9.21~jammy-1_amd64.deb 7dfbecc1dd366beab284148a0862041450780d4397606c6a2f64c346bc1e541b; \
    get wine-staging-dev_9.21~jammy-1_amd64.deb 57812270d1c18bde80a0b12c86c835305da5bd159cbb8de48163ace229ec1a27; \
    [ -e /opt/wine-staging/bin/wine ] || ln -s wine64 /opt/wine-staging/bin/wine

ENV PATH=/opt/wine-staging/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
