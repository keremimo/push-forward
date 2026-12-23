HOOK_SRC    = src/push_hook.c
HOOK_OUT    = push_hook.so
SPLASH_H    = src/splash_data.h
GEN_SPLASH  = gen_splash/gen_splash
DOCKER      = docker run --rm --platform linux/amd64 \
                -v "$(CURDIR)":/work -w /work \
                gcc:12-bullseye

.PHONY: all splash clean test test-guard test-compare

all: $(HOOK_OUT)

# Build push_hook.so (requires splash_data.h)
$(HOOK_OUT): $(HOOK_SRC) $(SPLASH_H)
	$(DOCKER) gcc -shared -fPIC -o $@ $(HOOK_SRC) -ldl -lpthread -O2 \
	  -Wall -Wno-unused-function \
	  -D_GNU_SOURCE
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
	$(DOCKER) sh -c 'gcc -D_GNU_SOURCE -Wall -Wno-unused-function -Isrc -o /tmp/filter_test test/filter_test.c -ldl -lpthread && /tmp/filter_test'

# Start guard, watcher and service, in both shells. Then the install scripts. Not root: root can write read-only folders.
# /opt/push3: test put real programs there.
GUARD_RUN = docker run --rm --init --user 65534 --tmpfs /opt/push3:exec,mode=1777 -v "$(CURDIR)":/work:ro
test-guard:
	$(GUARD_RUN) debian:bookworm-slim sh /work/test/guard_test.sh
	$(GUARD_RUN) busybox:1.36 sh /work/test/guard_test.sh
	$(GUARD_RUN) debian:bookworm-slim sh /work/test/service_test.sh
	$(GUARD_RUN) busybox:1.36 sh /work/test/service_test.sh
	docker run --rm --init --user 65534 -v "$(CURDIR)/../..":/repo:ro debian:bookworm-slim \
	  bash /repo/hacks/push-display/test/install_test.sh

# Two builds of the hook, same input: every output must be the same (Docker, half a minute).
# make test-compare HOOK_A=old.so HOOK_B=new.so. No rebuild here: compare files as they are.
HOOK_A = $(HOOK_OUT)
HOOK_B = $(HOOK_OUT)
test-compare:
	test/compare/run.sh $(HOOK_A) $(HOOK_B)

clean:
	rm -f $(HOOK_OUT) $(SPLASH_H) $(GEN_SPLASH)
