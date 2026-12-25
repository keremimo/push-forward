# Push Catalog: Rust, in daemon/. Needs Docker, no Rust
BINARY    := push-catalog
BUILD_DIR := build

VERSION   := $(or $(PUSH_HACK_VERSION),$(shell cat ../../VERSION))
# Product name, from brand.env
NAME      := $(shell . ../../brand.env && printf '%s' "$$NAME")
ifeq ($(NAME),)
$(error no NAME in brand.env)
endif
RUST      := PUSH_HACK_VERSION='$(VERSION)' PUSH_HACK_NAME='$(NAME)' ../../scripts/rust-program.sh

.PHONY: all build test-rust clean

all: build

build:
	@mkdir -p $(BUILD_DIR)
	$(RUST) push-catalog $(BUILD_DIR)/$(BINARY)
	@cp $(BUILD_DIR)/$(BINARY) $(BINARY)
	@echo "Done: $(BINARY)"

# Here, then on Linux (Docker): only there with the lock of the shell
test-rust:
	cargo test --locked -p push-catalog
	cargo clippy --locked -p push-catalog --all-targets -- -D warnings
	$(RUST) --test push-catalog

clean:
	rm -rf $(BUILD_DIR) $(BINARY)
