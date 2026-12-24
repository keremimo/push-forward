HOOK_SRC    = src/push_hook.c
HOOK_OUT    = push_hook.so
SPLASH_H    = src/splash_data.h
GEN_SPLASH  = gen_splash/gen_splash
# In a container, on a copy of the files
BOX         = sh ../../scripts/box.sh
GCC         = $(BOX) gcc:12-bullseye /work . "src test/filter_test.c" "--platform linux/amd64"

# Hook in Rust. Not the shipped one yet: `all` stays the C hook.
RUST_OUT    = build/push_hook_rust.so
RUST_PANIC  = build/push_hook_panic.so
RUST_IMAGE  = rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
RUST_SRC    = Cargo.toml Cargo.lock crates hacks/push-catalog/daemon hacks/push-manager/daemon hacks/push-manager/window hacks/push-display/hook \
              hacks/push-display/src/splash.bin hacks/push-display/src/splash_data.h

.PHONY: all splash clean test test-guard test-compare test-compare-self rust test-rust test-plugins bench-rust splash-bin

all: $(HOOK_OUT)

# Build push_hook.so (requires splash_data.h)
$(HOOK_OUT): $(HOOK_SRC) $(SPLASH_H)
	mkdir -p build
	$(GCC) sh -c 'gcc -shared -fPIC -o /tmp/hook.so $(HOOK_SRC) -ldl -lpthread -O2 \
	  -Wall -Wno-unused-function \
	  -D_GNU_SOURCE >&2 && cat /tmp/hook.so' >build/$@.new
	chmod 755 build/$@.new
	mv build/$@.new $@
	@echo "Built: $@  ($$(file $(HOOK_OUT) | grep -o 'ELF.*'))"

# Generate splash_data.h from the gen_splash Go tool
splash: $(SPLASH_H)

$(SPLASH_H): $(GEN_SPLASH)
	$(GEN_SPLASH)

# Build the gen_splash tool (runs on the build machine, not cross-compiled)
$(GEN_SPLASH): gen_splash/main.go gen_splash/go.mod gen_splash/go.sum
	cd gen_splash && go build -o gen_splash .

# Unit test of the filter logic, built and run in the same image
test:
	$(GCC) sh -c 'gcc -D_GNU_SOURCE -Wall -Wno-unused-function -Isrc -o /tmp/filter_test test/filter_test.c -ldl -lpthread && /tmp/filter_test'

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
# C against Rust, built first. Or two files as they are: make test-compare HOOK_A=old.so HOOK_B=new.so
HOOK_A = $(HOOK_OUT)
HOOK_B = $(RUST_OUT)
test-compare: $(if $(filter $(RUST_OUT),$(HOOK_B)),rust)
	test/compare/run.sh "$(HOOK_A)" "$(HOOK_B)"

# One hook against itself: check only the test
test-compare-self:
	test/compare/run.sh "$(HOOK_A)" "$(HOOK_A)"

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

rust:
	$(call cargo_so,$(RUST_OUT))
	@echo "Built: $(RUST_OUT)"

# Script that shows Plugins, in a real Python. 3.11: what the Push app has inside
PYTHON = python3.11
test-plugins:
	$(OK) plugins_test $(PYTHON) test/plugins_test.py

# What test-compare cannot do: file from outside, a panic in every function, errno, cancelled threads, full disk, 3 GiB
test-rust: rust test-plugins
	$(call cargo_so,$(RUST_PANIC),--features panic-test)
	sh test/exports_test.sh $(RUST_OUT)
	sh test/exports_test.sh $(RUST_PANIC) | grep 'test build'   # must see that this one is
	hook/test/run.sh extra $(RUST_OUT)
	hook/test/run.sh panic $(RUST_PANIC)

# C, then Rust, same container. Emulated on a Mac: only the relation counts.
bench-rust:
	hook/test/run.sh bench $(HOOK_OUT) $(RUST_OUT)

# After make splash. cargo test tells when splash.bin is old
splash-bin:
	sed -n '/splash_pixels\[/,$$p' $(SPLASH_H) | grep -o '0x[0-9A-Fa-f][0-9A-Fa-f]' | cut -c3- | head -n 327680 \
	  | xxd -r -p >src/splash.bin

clean:
	rm -f $(HOOK_OUT) $(SPLASH_H) $(GEN_SPLASH)
