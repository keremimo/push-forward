BINARY    := push-manager
SRC_DIR   := src
BUILD_DIR := build

# Target: Ableton Push 3 (Intel x86_64 Linux)
GOOS      := linux
GOARCH    := amd64

# The exact Go, and nothing of this computer in the program: the same source gives the same
# bytes everywhere. GitHub reads .go-version too.
GO_VERSION := $(shell cat ../../.go-version)
ifeq ($(GO_VERSION),)
$(error no .go-version)
endif
export GOTOOLCHAIN := go$(GO_VERSION)
GO_BUILD   = go build -trimpath -buildvcs=false -ldflags "$(LDFLAGS)"

# Build flags: strip debug info to minimise size. Static comes from
# CGO_ENABLED=0 below: with gcc around (golang Docker image) Go links
# dynamically, and Push has no /lib64/ld-linux loader -- "No such file".
VERSION   := $(or $(PUSH_HACK_VERSION),$(shell cat ../../VERSION))
# Name and addresses, from brand.env
brand      = $(shell . ../../brand.env && printf '%s' "$$$(1)")
stamp      = -X 'push-manager/brand.$(1)=$(call brand,$(2))'
LDFLAGS   := -s -w -X main.buildVersion=$(VERSION) \
             $(call stamp,Name,NAME) $(call stamp,Slug,SLUG) $(call stamp,Repo,REPO) \
             $(call stamp,CatalogURL,CATALOG_URL) $(call stamp,HomeURL,HOME_URL) $(call stamp,HelpURL,HELP_URL) \
             $(call stamp,BridgeURL,BRIDGE_URL)
ifeq ($(call brand,NAME),)
$(error no NAME in brand.env)
endif

# Update address, and the keys that updates must be signed with: second line of
# each keys/*.pub. A bench build has its own from the environment, never ours:
# PUSH_HACK_UPDATE_URL, PUSH_HACK_RELEASE_KEYS (space between keys). Those can be
# the public test keys, so only with a version that ends in -bench.
ifneq ($(filter %-bench,$(VERSION)),)
KEYS      := $(PUSH_HACK_RELEASE_KEYS)
LDFLAGS   += -X 'push-manager/update.benchKeys=$(KEYS)' -X 'push-manager/brand.UpdateURL=$(PUSH_HACK_UPDATE_URL)'
else
ifneq ($(strip $(PUSH_HACK_RELEASE_KEYS)$(PUSH_HACK_UPDATE_URL)),)
$(error PUSH_HACK_RELEASE_KEYS and PUSH_HACK_UPDATE_URL need a PUSH_HACK_VERSION that ends in -bench, not $(VERSION))
endif
KEY_FILES := $(wildcard ../../keys/*.pub)
KEYS      := $(if $(KEY_FILES),$(shell awk 'FNR == 2' $(KEY_FILES)))
ifneq ($(words $(KEYS)),$(words $(KEY_FILES)))
$(error a file in keys/ has no key in its second line)
endif
LDFLAGS   += -X 'push-manager/update.releaseKeys=$(KEYS)' $(call stamp,UpdateURL,UPDATE_URL)
endif
# A bad key would mean no updates at all. Ed25519: 56 characters, RW first.
ifneq ($(shell for k in $(KEYS); do echo "$$k" | grep -qE '^RW[A-Za-z0-9+/]{54}$$' || echo bad; done),)
$(error not a minisign Ed25519 public key: $(KEYS))
endif

.PHONY: plugin-link all build build-local release-check rust test-rust test-drives test-live test-compare test-back clean fmt vet

all: build

build:
	@../../scripts/program-sources.sh check || true
	@echo "Building $(BINARY) for $(GOOS)/$(GOARCH)..."
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && \
	  CGO_ENABLED=0 GOOS=$(GOOS) GOARCH=$(GOARCH) \
	  $(GO_BUILD) \
	  -o ../$(BUILD_DIR)/$(BINARY) .
	@cp $(BUILD_DIR)/$(BINARY) $(BINARY)
	@echo "Done: $(BINARY)"

# Build for local machine (development / testing)
build-local:
	@echo "Building $(BINARY) for local machine..."
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && \
	  $(GO_BUILD) \
	  -o ../$(BUILD_DIR)/$(BINARY)-local .
	@echo "Done: $(BUILD_DIR)/$(BINARY)-local"

# For scripts/sign-release.sh: runs here, with the keys of the program
release-check:
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && $(GO_BUILD) -o ../$(BUILD_DIR)/release-check ./update/releasecheck

# The live link that is built into the part in Rust (Docker). After a change of crates/plugin-link: this, then rust
plugin-link:
	../../crates/plugin-link/build.sh $(CURDIR)/daemon/src/plugins/plugin-link.so
	../../scripts/program-sources.sh link >daemon/src/plugins/plugin-link.sources

# The part in Rust (Docker). It is committed: `make` needs only Go. Neither VERSION nor the name is in it
RUST_OUT  := $(SRC_DIR)/rustpart/program
rust:
	@mkdir -p $(BUILD_DIR)
	../../scripts/program-sources.sh >$(BUILD_DIR)/program.sources # before: somebody can change a file while it builds
	env -u PUSH_HACK_VERSION -u PUSH_HACK_NAME ../../scripts/rust-program.sh push-manager $(RUST_OUT)
	../../scripts/program-sources.sh program >>$(BUILD_DIR)/program.sources
	mv $(BUILD_DIR)/program.sources $(RUST_OUT).sources

# Its tests, only on Linux (Docker)
test-rust:
	../../scripts/rust-program.sh --clippy push-manager
	@# SYS_NICE: Live gets nice 0 back, as root on the Push can
	BOX_OPTIONS="--cap-add SYS_NICE" TEST_ARGS="-- --skip live::guard::tests --skip run::tests" ../../scripts/rust-program.sh --test push-manager
	@# Rosetta can stop a program for minutes when many processes start at once: these count seconds
	NATIVE=1 BOX_OPTIONS="--cap-add SYS_NICE" TEST_ARGS="--bin push-manager -- live:: run:: owner::" \
	  ../../scripts/rust-program.sh --test push-manager | tee /dev/stderr | grep "[1-9][0-9]* passed; 0 failed" >/dev/null
	@# with real drives, in a container of its own: it may mount
	BOX_OPTIONS="--cap-add SYS_ADMIN --security-opt apparmor=unconfined" \
	  TEST_ARGS="--bin push-manager -- --ignored --exact system::tests::real_drives" \
	  ../../scripts/rust-program.sh --test push-manager | tee /dev/stderr | grep "1 passed" >/dev/null
	@# drives that are pulled out, full, mounted in a folder, or hang (/dev/fuse): loop devices need --privileged
	BOX_OPTIONS=--privileged TEST_ARGS="--bin push-manager -- --ignored real_disks" \
	  ../../scripts/rust-program.sh --test push-manager | tee /dev/stderr | grep "[1-9][0-9]* passed; 0 failed" >/dev/null

# Live comes back when Push Manager is killed in the middle of a restart, or a script hangs: real
# processes, so only in a container. Two shells, because the Push may have either kind. Last line: only root
# can start Live at nice 0. Docker.
test-live:
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && CGO_ENABLED=0 GOOS=linux GOARCH=$$(go env GOHOSTARCH) go test -c -o ../$(BUILD_DIR)/live.test ./vst3scan
	sh ../../scripts/box.sh busybox:1.36 /t $(BUILD_DIR) live.test "--network none" ./live.test
	sh ../../scripts/box.sh debian:bookworm-slim /t $(BUILD_DIR) live.test "--network none" ./live.test
	BOX_USER=root sh ../../scripts/box.sh busybox:1.36 /t $(BUILD_DIR) live.test "--network none --cap-add SYS_NICE --cap-add SYS_RESOURCE -e PUSH_TEST_ROOT=1" ./live.test -test.run SameSurroundings

# Files on made-up USB drives (FAT, ext4): pulled out after the answer, full, mounted in a folder. Docker.
# --privileged: loop devices and mounts, only there
DRIVES    = BOX_USER=root sh ../../scripts/box.sh
DRIVE_OPT = --network none --privileged --tmpfs /small:size=4m -e PUSH_TEST_SMALL=/small -e PUSH_TEST_MOUNTS=1
test-drives:
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && CGO_ENABLED=0 GOOS=linux GOARCH=$$(go env GOHOSTARCH) go test -c -o ../$(BUILD_DIR)/drives.test .
	$(DRIVES) busybox:1.36 /t $(BUILD_DIR) drives.test "$(DRIVE_OPT) -e PUSH_TEST_DRIVE=vfat" ./drives.test -test.run 'Pulled|Drive|Disk'
	$(DRIVES) debian:bookworm-slim /t $(BUILD_DIR) drives.test "$(DRIVE_OPT) -e PUSH_TEST_DRIVE=ext4" ./drives.test -test.run 'Pulled|Drive|Disk'

# Two builds with the same requests: same answers, same files? 10 minutes, needs Docker.
# OLD, NEW: a program, with :go its Go code answers. NEW without :go must be Rust,
# else it fails: a build without the Rust part needs NEW=...:go. More: test/README.md
OLD ?= $(BINARY):go
NEW ?= $(BINARY)
test-compare:
	test/compare/run.sh "$(OLD)" "$(NEW)" test/compare/wanted.txt

# All that can go wrong with the part in Rust: Go must answer. Also updates. Docker, Go, python3, 10 minutes
test-back:
	test/back.sh

fmt:
	cd $(SRC_DIR) && go fmt ./...

vet:
	cd $(SRC_DIR) && go vet ./...

clean:
	rm -rf $(BUILD_DIR) $(BINARY)
