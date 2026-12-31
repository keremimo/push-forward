# Screen hook: Rust, in hook/. Needs Docker, no Rust
HOOK_OUT    = push_hook.so
# In a container, on a copy of the files
BOX         = sh ../../scripts/box.sh
RUST_PANIC  = build/push_hook_panic.so
RUST_THROUGH = build/push_hook_through.so
RUST_IMAGE  = rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
RUST_SRC    = Cargo.toml Cargo.lock crates hacks/push-catalog/daemon hacks/push-manager/daemon hacks/push-manager/window hacks/push-display/hook

.PHONY: all build clean test-guard test-compare test-rust test-plugins bench-rust

all: build

# $(call cargo_so,out,cargo arguments). Sources in as tar, result out on stdout: a shared folder can show
# an old state for a moment. RUST_SRC is from the root of the repo. RUSTUP_TOOLCHAIN: no download because of rust-toolchain.toml.
define cargo_so
	mkdir -p build/cargo
	BOX_USER=root $(BOX) $(RUST_IMAGE) /w ../.. "$(RUST_SRC)" "--platform linux/amd64 \
	  -e RUSTUP_TOOLCHAIN=1.92.0 -e CARGO_HOME=/cargo -v $(CURDIR)/build/cargo:/cargo" \
	  sh -ec 'cargo build --release --locked -p push-hook $(2) >&2; \
	    cat target/release/libpush_hook.so' >$(1).new
	chmod 755 $(1).new
	mv $(1).new $(1)
endef

# The two builds that only tests use, in one container: what they share is built once. Out as tar
define cargo_test_so
	mkdir -p build/cargo
	BOX_USER=root $(BOX) $(RUST_IMAGE) /w ../.. "$(RUST_SRC)" "--platform linux/amd64 \
	  -e RUSTUP_TOOLCHAIN=1.92.0 -e CARGO_HOME=/cargo -v $(CURDIR)/build/cargo:/cargo" \
	  sh -ec 'for V in panic through; do \
	      cargo build --release --locked -p push-hook --features $$V-test >&2; \
	      cp target/release/libpush_hook.so /tmp/push_hook_$$V.so; done; \
	    chmod 755 /tmp/push_hook_*.so; tar -C /tmp -cf - push_hook_panic.so push_hook_through.so' >build/test_so.tar
	tar -C build -xf build/test_so.tar
	rm build/test_so.tar
endef

build:
	mkdir -p build
	$(call cargo_so,build/$(HOOK_OUT))
	cp build/$(HOOK_OUT) $(HOOK_OUT)
	@echo "Built: $(HOOK_OUT)"

# Start guard, watcher and service, in both shells. Then the install scripts. Not root: root can write read-only folders.
# /opt/push3: test put real programs there.
OK = sh ../../scripts/test/ok.sh
GUARD_FILES = "start-guard guard-watch known-os service.initd test" "--tmpfs /opt/push3:exec,mode=1777"
IN_DEBIAN = $(BOX) debian:bookworm-slim /work . $(GUARD_FILES)
IN_BUSYBOX = $(BOX) busybox:1.36 /work . $(GUARD_FILES)
test-guard:
	$(OK) guard_test $(IN_DEBIAN) sh /work/test/guard_test.sh
	$(OK) guard_test $(IN_BUSYBOX) sh /work/test/guard_test.sh
	$(OK) service_test $(IN_DEBIAN) sh /work/test/service_test.sh
	$(OK) service_test $(IN_BUSYBOX) sh /work/test/service_test.sh
	$(OK) install_test $(BOX) debian:bookworm-slim /repo ../.. installer "" \
	  bash /repo/hacks/push-display/test/install_test.sh

# Two builds of the hook, same input: every output must be the same (Docker, half a minute).
# make test-compare HOOK_A=before.so. No HOOK_A: the file against itself, checks only the test
HOOK_A = $(HOOK_OUT)
HOOK_B = $(HOOK_OUT)
test-compare:
	test/compare/run.sh "$(HOOK_A)" "$(HOOK_B)"

# Script that shows Plugins, in a real Python. What the Push app has inside: 3.11 on AbletonOS 3, 3.14 on 4.2
PYTHONS = 3.11 3.14
test-plugins:
	$(MAKE) -j2 $(PYTHONS:%=test-plugins-%)
test-plugins-%:
	$(OK) plugins_test python$* test/plugins_test.py

# The logic, on this computer. Then the file push_hook.so, what test-compare cannot do: file from outside,
# a panic in every function, errno, cancelled threads, full disk, 3 GiB
test-rust: test-plugins
	cargo test --locked -p push-hook
	$(cargo_test_so)
	sh test/exports_test.sh $(HOOK_OUT)
	sh test/exports_test.sh $(RUST_PANIC) | grep 'test build'   # must see that this one is
	hook/test/run.sh extra $(HOOK_OUT)
	hook/test/run.sh panic $(RUST_PANIC) $(RUST_THROUGH)

# Speed of two builds, same container. Emulated on a Mac: only the relation counts.
bench-rust:
	hook/test/run.sh bench $(HOOK_A) $(HOOK_B)

clean:
	rm -rf $(HOOK_OUT) build
