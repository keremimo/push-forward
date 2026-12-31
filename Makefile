.PHONY: test test-manager test-remote-script test-scripts test-hacks test-all brand

# Name of brand.env into the marked places of the texts for users
brand:
	. ./brand.env && for F in README.md MANUAL.md; do \
	  sed "s|<!-- brand -->[^<]*<!-- /brand -->|<!-- brand -->$$NAME<!-- /brand -->|g" $$F >$$F.new && mv $$F.new $$F || exit 1; done

# The crates that add-ons are made with. Needs only Rust
CRATES = -p push-app -p push-device -p push-draw -p push-map -p push-midi -p push-rack -p push-screen
test:
	cargo test --locked $(CRATES)
	cargo clippy --locked --all-targets $(CRATES) -- -D warnings

# The Python helpers of Push Manager. Its Rust: make -C hacks/push-manager test-rust
test-manager:
	cd hacks/push-manager/src/plugins/helper && for t in formats unpack plugin_job; do python3 -B test_$$t.py || exit 1; done

test-remote-script:
	cd remote-script && python3 -m unittest discover -s tests

# package-release.sh on a copy of the repo (needs make, python3), the keys for push-manager, sign-release.sh in a
# clone (Rust, git; real minisign with MINISIGN=...), the version of the committed programs, then install.sh --repair against a
# made-up Push, and moves to and from the original. install and uninstall: make -C hacks/push-display test-guard
BOX = sh scripts/box.sh debian:bookworm-slim /repo . installer ""
# With the sources of push-manager
BOX_RUST = sh scripts/box.sh debian:bookworm-slim /repo . "installer LICENSE THIRD-PARTY.txt keys Cargo.toml Cargo.lock crates/push-draw crates/push-map crates/push-midi crates/push-app crates/push-rack crates/push-screen crates/push-shm crates/plugin-link crates/web-view" ""
test-scripts:
	sh scripts/test/ok.sh package_test bash scripts/test/package_test.sh
	sh scripts/test/ok.sh release_keys_test bash scripts/test/release_keys_test.sh
	sh scripts/test/ok.sh sign_test bash scripts/test/sign_test.sh
	sh scripts/test/ok.sh programs_test $(BOX_RUST) sh /repo/scripts/test/programs_test.sh
	sh scripts/test/ok.sh repair_test $(BOX) bash /repo/scripts/test/repair_test.sh
	sh scripts/test/ok.sh links_test $(BOX) bash /repo/scripts/test/links_test.sh
	sh scripts/test/ok.sh category_test $(BOX) bash /repo/scripts/test/category_test.sh
	sh scripts/test/ok.sh name_test bash scripts/test/name_test.sh
	sh scripts/test/ok.sh leftovers_test bash scripts/test/leftovers_test.sh
	sh scripts/test/ok.sh moveover_test bash scripts/test/moveover_test.sh

# What community hacks rely on, against the committed programs (Docker; half a minute): docs/contract.md
test-hacks:
	sh scripts/test/ok.sh contract_test bash scripts/test/contract_test.sh

# Before a release. Docker, Rust, python3; not after each change. The Rust tests start from nothing:
# what earlier runs built is thrown away first
test-all: test test-manager test-remote-script test-hacks test-scripts
	scripts/third-party.sh check
	scripts/rust-program.sh --forget
	$(MAKE) -C hacks/push-display test-guard test-rust
	$(MAKE) -C hacks/push-manager test-rust test-rust-long test-rust-push
	$(MAKE) -C hacks/push-catalog test-rust
