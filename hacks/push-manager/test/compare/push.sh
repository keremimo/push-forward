# Sourced by run.sh, back.sh and the measuring scripts: what push.py needs, besides Python.
# Its C library is new enough for livedevice.so, as on the Push. Other tests of this repo use the image too
LIBC=debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
push_files() { # <repo> <new folder> <name of a container>: test bundles are made from livedevice.so, racks have the parameters of testdata
    mkdir -p "$2/libc" "$2/testdata"
    cp "$1/core/livedevice/vst3/livedevice.so" "$2" && cp "$1/hacks/push-manager/src/plugins/recipes.json" "$2/recipes-real.json" &&
        cp "$1"/hacks/push-manager/src/pluginracks/testdata/*.tsv "$2/testdata" &&
        docker run --rm --name "$3" --network none --platform linux/amd64 "$LIBC" sh -c 'cd /usr/lib/x86_64-linux-gnu && tar -chf - \
            ld-linux-x86-64.so.2 libc.so.6 libm.so.6 libpthread.so.0 libdl.so.2 librt.so.1 libutil.so.1 libresolv.so.2 libnss_files.so.2 libnss_dns.so.2 libstdc++.so.6 libgcc_s.so.1' |
        tar -xf - -C "$2/libc" && [ -s "$2/libc/libc.so.6" ]
}
