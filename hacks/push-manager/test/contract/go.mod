module contract

go 1.25.0

// The oldest core that hacks in the catalog can use. Never `go mod tidy` here: it looks at newer_test.go
// too, and takes a newer one
require github.com/federico-pepe/ableton-push-hack/core v0.3.0
