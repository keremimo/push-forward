#!/bin/sh
# In place of rust-program.sh: a "program" that is only what the Makefile stamps into the real one. For
# tests of the scripts: no Docker, and a build takes no time.
printf '%s\n' "$PUSH_HACK_VERSION" "$PUSH_HACK_UPDATE_URL $PUSH_HACK_RELEASE_KEYS" "$PUSH_HACK_NAME" >"$2"
