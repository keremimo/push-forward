BINARY    := push-catalog
SRC_DIR   := src
BUILD_DIR := build

# Target: Ableton Push 3 Standalone (Intel x86_64 Linux)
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

VERSION   := $(or $(PUSH_HACK_VERSION),$(shell cat ../../VERSION))
# Product name, from brand.env
NAME      := $(shell . ../../brand.env && printf '%s' "$$NAME")
ifeq ($(NAME),)
$(error no NAME in brand.env)
endif
LDFLAGS   := -s -w -X main.buildVersion=$(VERSION) -X 'main.brandName=$(NAME)'

# Two builds for test-compare. Another one: make test-compare NEW=build/other
OLD       := test/compare/reference/push-catalog
NEW       := $(BINARY)

.PHONY: all build build-local embed fmt vet test-compare rust test-rust clean

all: build

# The canonical installer script lives at the hack root; copy it into src/ so
# go:embed bakes it into the binary (single self-contained artifact to deploy).
embed:
	@cp push-catalog.sh $(SRC_DIR)/push-catalog.sh

build: embed
	@echo "Building $(BINARY) for $(GOOS)/$(GOARCH)..."
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && CGO_ENABLED=0 GOOS=$(GOOS) GOARCH=$(GOARCH) $(GO_BUILD) -o ../$(BUILD_DIR)/$(BINARY) .
	@cp $(BUILD_DIR)/$(BINARY) $(BINARY)
	@echo "Done: $(BINARY)"

build-local: embed
	@mkdir -p $(BUILD_DIR)
	cd $(SRC_DIR) && $(GO_BUILD) -o ../$(BUILD_DIR)/$(BINARY)-local .
	@echo "Done: $(BUILD_DIR)/$(BINARY)-local"

fmt:
	cd $(SRC_DIR) && go fmt ./...

vet: embed
	cd $(SRC_DIR) && go vet ./...

# Same cases for two builds: all differences must be in wanted.txt (Docker, 3 minutes)
test-compare:
	test/compare/run.sh "$(OLD)" "$(NEW)" test/compare/wanted.txt

# Push Catalog in Rust. Not the shipped one yet: `all` stays the Go one. Other name than push-catalog:
# install.sh searches for that one.
RUST_OUT  := $(BUILD_DIR)/push-catalog-rust
RUST      := PUSH_HACK_VERSION='$(VERSION)' PUSH_HACK_NAME='$(NAME)' ../../scripts/rust-program.sh

rust:
	@mkdir -p $(BUILD_DIR)
	$(RUST) push-catalog $(RUST_OUT)
	@echo "Built: $(RUST_OUT)"

# Here, then on Linux (Docker): only there with the lock of the shell
test-rust:
	cargo test --locked -p push-catalog
	cargo clippy --locked -p push-catalog --all-targets -- -D warnings
	$(RUST) --test push-catalog

clean:
	rm -rf $(BUILD_DIR) $(BINARY) $(SRC_DIR)/push-catalog.sh
