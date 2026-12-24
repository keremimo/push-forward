# The Go of the releases, also for the tests
export GOTOOLCHAIN := go$(shell cat .go-version)

.PHONY: test test-manager test-remote-script test-scripts vet

test:
	cd core && go test ./...

test-manager:
	cd hacks/push-manager/src && go test ./semver ./update ./rscript ./wholefile ./plugintree ./vst3scan ./plugins ./pluginracks ./safestart
	cd hacks/push-manager/src/plugins/helper && for t in formats unpack plugin_job; do python3 -B test_$$t.py || exit 1; done

test-remote-script:
	cd remote-script && python3 -m unittest discover -s tests

# package-release.sh on a copy of the repo (needs make, python3), the keys in push-manager (Go), sign-release.sh in a
# clone (Go, git; real minisign with MINISIGN=...), the version of the committed programs, then install.sh --repair against a
# made-up Push. install and uninstall: make -C hacks/push-display test-guard
BOX = sh scripts/box.sh debian:bookworm-slim /repo . installer ""
# With the sources of the part in Rust of push-manager
BOX_RUST = sh scripts/box.sh debian:bookworm-slim /repo . "installer Cargo.toml Cargo.lock crates/push-draw crates/push-screen crates/push-shm crates/plugin-link core/livedevice/templates" ""
test-scripts:
	sh scripts/test/ok.sh package_test bash scripts/test/package_test.sh
	sh scripts/test/ok.sh release_keys_test bash scripts/test/release_keys_test.sh
	sh scripts/test/ok.sh sign_test bash scripts/test/sign_test.sh
	sh scripts/test/ok.sh programs_test $(BOX_RUST) sh /repo/scripts/test/programs_test.sh
	sh scripts/test/ok.sh repair_test $(BOX) bash /repo/scripts/test/repair_test.sh
	sh scripts/test/ok.sh links_test $(BOX) bash /repo/scripts/test/links_test.sh

vet:
	cd core && GOOS=linux GOARCH=amd64 go vet ./...
