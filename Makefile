.PHONY: test test-manager test-remote-script vet

test:
	cd core && go test ./...

test-manager:
	cd hacks/push-manager/src && go test ./semver ./update ./rscript ./plugintree ./vst3scan ./plugins ./pluginracks ./safestart
	cd hacks/push-manager/src/plugins/helper && for t in formats unpack plugin_job; do python3 -B test_$$t.py || exit 1; done

test-remote-script:
	cd remote-script && python3 -m unittest discover -s tests

vet:
	cd core && GOOS=linux GOARCH=amd64 go vet ./...
