//go:build newer

package main

import (
	"image"

	"github.com/federico-pepe/ableton-push-hack/core/pmclient"
)

func newer() {
	pm := pmclient.New(base)
	call("Push 2", func() error { return pm.Push(picture(2)) })
	call("Push gray", func() error { return pm.Push(image.NewGray(image.Rect(0, 0, 100, 100))) })
	a := pmclient.New(base)
	a.App = "one"
	session("app RunSurface pads 85,100", a, []int{85, 100}, pmclient.SurfaceHandler{Pads: true})
}
