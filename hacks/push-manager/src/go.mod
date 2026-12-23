module push-manager

go 1.25.0

require golang.org/x/image v0.41.0

require (
	github.com/federico-pepe/ableton-push-hack/core v0.0.0
	github.com/jedisct1/go-minisign v0.3.2
)

require (
	golang.org/x/crypto v0.52.0 // indirect
	golang.org/x/sys v0.45.0 // indirect
	golang.org/x/text v0.37.0 // indirect
)

replace github.com/federico-pepe/ableton-push-hack/core => ../../../core
