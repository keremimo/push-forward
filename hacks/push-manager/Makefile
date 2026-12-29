BINARY    := push-manager
BUILD_DIR := build

VERSION   := $(or $(PUSH_HACK_VERSION),$(shell cat ../../VERSION))
# Name and addresses, from brand.env
brand      = $(shell . ../../brand.env && printf '%s' "$$$(1)")
ifeq ($(call brand,NAME),)
$(error no NAME in brand.env)
endif

# Update address, and the keys that updates must be signed with: second line of
# each keys/*.pub. A bench build has its own from the environment, never ours:
# PUSH_HACK_UPDATE_URL, PUSH_HACK_RELEASE_KEYS (space between keys). Those can be
# the public test keys, so only with a version that ends in -bench.
ifneq ($(filter %-bench,$(VERSION)),)
KEYS      := $(PUSH_HACK_RELEASE_KEYS)
UPDATE_URL := $(PUSH_HACK_UPDATE_URL)
else
ifneq ($(strip $(PUSH_HACK_RELEASE_KEYS)$(PUSH_HACK_UPDATE_URL)),)
$(error PUSH_HACK_RELEASE_KEYS and PUSH_HACK_UPDATE_URL need a PUSH_HACK_VERSION that ends in -bench, not $(VERSION))
endif
KEY_FILES := $(wildcard ../../keys/*.pub)
KEYS      := $(if $(KEY_FILES),$(shell awk 'FNR == 2' $(KEY_FILES)))
ifneq ($(words $(KEYS)),$(words $(KEY_FILES)))
$(error a file in keys/ has no key in its second line)
endif
UPDATE_URL := $(call brand,UPDATE_URL)
endif
# A bad key would mean no updates at all. Ed25519: 56 characters, RW first.
ifneq ($(shell for k in $(KEYS); do echo "$$k" | grep -qE '^RW[A-Za-z0-9+/]{54}$$' || echo bad; done),)
$(error not a minisign Ed25519 public key: $(KEYS))
endif

# All that is in the program and not in its sources. daemon/src/brand.rs reads it
STAMP      = PUSH_HACK_VERSION='$(VERSION)' PUSH_HACK_NAME='$(call brand,NAME)' PUSH_HACK_SLUG='$(call brand,SLUG)' PUSH_HACK_SPLASH='$(call brand,SPLASH)' \
             PUSH_HACK_UPDATE_URL='$(UPDATE_URL)' PUSH_HACK_BRIDGE_URL='$(call brand,BRIDGE_URL)' PUSH_HACK_CATALOG_URL='$(call brand,CATALOG_URL)' \
             PUSH_HACK_HOME_URL='$(call brand,HOME_URL)' PUSH_HACK_HELP_URL='$(call brand,HELP_URL)' \
             PUSH_HACK_RELEASE_KEYS='$(KEYS)'

.PHONY: plugin-link web-view all build release-check test-rust test-rust-long test-rust-push clean

all: build

# Needs Docker. The same sources give the same bytes everywhere. The number of the sources first: somebody
# can change a file while it builds.
build:
	@mkdir -p $(BUILD_DIR)
	../../scripts/program-sources.sh >$(BUILD_DIR)/$(BINARY).sources
	$(STAMP) ../../scripts/rust-program.sh $(BINARY) $(BUILD_DIR)/$(BINARY)
	cp $(BUILD_DIR)/$(BINARY) $(BINARY)
	../../scripts/program-sources.sh program >>$(BUILD_DIR)/$(BINARY).sources
	mv $(BUILD_DIR)/$(BINARY).sources $(BINARY).sources
	@echo "Done: $(BINARY)"

# For scripts/sign-release.sh: runs here, with the version and the keys of the program. Needs Rust, no Docker.
# CARGO_TARGET_DIR: another folder than target/ of the repo
release-check:
	@mkdir -p $(BUILD_DIR)
	$(STAMP) cargo build --locked --release -p release-check --manifest-path ../../Cargo.toml
	cp "$${CARGO_TARGET_DIR:-../../target}/release/release-check" $(BUILD_DIR)/release-check

# The live link that is built into the program (Docker). After a change of crates/plugin-link: this, then make
plugin-link:
	../../crates/plugin-link/build.sh $(CURDIR)/daemon/src/plugins/plugin-link.so
	../../scripts/program-sources.sh link >daemon/src/plugins/plugin-link.sources

# The library for plugins that show a web page, built into the program too. After a change of crates/web-view
web-view:
	../../crates/web-view/build.sh $(CURDIR)/daemon/src/plugins/window/web-view.dll
	../../scripts/program-sources.sh view >daemon/src/plugins/window/web-view.sources

# Its tests, only on Linux (Docker), on this computer's own processor: our code has nothing in it that
# depends on the processor, and as x86-64 programs under Rosetta the same tests take three times as long.
# What they built stays (scripts/rust-program.sh), so each stage after the first builds nothing.
# As on the Push: test-rust-push
test-rust:
	NATIVE=1 ../../scripts/rust-program.sh --clippy push-manager
	@# SYS_NICE: Live gets nice 0 back, as root on the Push can
	NATIVE=1 BOX_OPTIONS="--cap-add SYS_NICE" ../../scripts/rust-program.sh --test push-manager
	@# with real drives, in a container of its own: it may mount
	NATIVE=1 BOX_OPTIONS="--cap-add SYS_ADMIN --security-opt apparmor=unconfined" \
	  TEST_ARGS="--bin push-manager -- --ignored --exact system::tests::real_drives" \
	  ../../scripts/rust-program.sh --test push-manager | tee /dev/stderr | grep "1 passed" >/dev/null
	@# drives that are pulled out, full, mounted in a folder, or hang (/dev/fuse): loop devices need --privileged.
	@# One at a time: some look at what is not written yet, and a sync of another test writes it
	NATIVE=1 BOX_OPTIONS=--privileged TEST_ARGS="--bin push-manager -- --ignored --test-threads=1 real_disks" \
	  ../../scripts/rust-program.sh --test push-manager | tee /dev/stderr | grep "[1-9][0-9]* passed; 0 failed" >/dev/null

# Tests that take minutes, before a release (make test-all): their names begin with slow_
test-rust-long:
	NATIVE=1 TEST_ARGS="--bin push-manager -- --ignored slow_" \
	  ../../scripts/rust-program.sh --test push-manager | tee /dev/stderr | grep "[1-9][0-9]* passed; 0 failed" >/dev/null

# The same as x86-64 programs, as on the Push. Before a release (make test-all). On a Mac this is Rosetta.
# Rosetta can stop a program for minutes when many processes start at once: the tests that count seconds
# are left out here. And its translator is in the memory of each process, 9 MB more: so is the test of memory
test-rust-push:
	../../scripts/rust-program.sh --clippy push-manager
	BOX_OPTIONS="--cap-add SYS_NICE" TEST_ARGS="-- --skip live::guard::tests --skip run::tests --skip tests::many_connections_need_little_memory" \
	  ../../scripts/rust-program.sh --test push-manager

clean:
	rm -rf $(BUILD_DIR) $(BINARY)
