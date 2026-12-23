// Drawing: chosen cases and 200 random ones for each function.
package cases

import (
	"bytes"
	"fmt"
	"hash/fnv"
	"image"
	"image/color"
	"math"
	"math/rand/v2"
	"testing"

	"github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/gfx"
	"github.com/federico-pepe/ableton-push-hack/core/gfx/layout"
	"github.com/federico-pepe/ableton-push-hack/core/gfx/text"
	"github.com/federico-pepe/ableton-push-hack/core/gfx/widgets"
	"github.com/federico-pepe/ableton-push-hack/core/push3"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
)

const random = 200

type rgba = color.NRGBA

var (
	unset = rgba{}
	red   = rgba{255, 0, 0, 255}
	glass = rgba{200, 100, 50, 128}
	std   = widgets.Default
	// All colours differ, some are see-through or not set: a wrong field shows.
	odd = widgets.Theme{
		Black: rgba{1, 2, 3, 255}, White: rgba{250, 251, 252, 255}, Gray: rgba{99, 98, 97, 200}, DarkGray: rgba{31, 32, 33, 255},
		Select: rgba{0, 90, 200, 128}, DirColor: rgba{180, 210, 255, 255}, Accent: rgba{200, 40, 41, 255},
		OnColor: rgba{10, 220, 30, 255}, OffColor: rgba{220, 10, 30, 90},
		CrumbBg: rgba{44, 45, 46, 255}, CrumbCol: rgba{180, 181, 182, 255}, StatusBg: rgba{}, StatusCol: rgba{120, 230, 160, 255},
	}
)

// dice: random arguments, the same at each run.
type dice struct{ *rand.Rand }

func diceFor(name string) dice {
	h := fnv.New64a()
	h.Write([]byte(name))
	return dice{rand.New(rand.NewPCG(h.Sum64(), 1))}
}

func (d dice) in(lo, hi int) int { return lo + d.IntN(hi-lo+1) }
func (d dice) yes() bool         { return d.IntN(2) == 0 }
func (d dice) colour() rgba {
	switch n := d.IntN(20); {
	case n == 0:
		return unset
	case n < 4:
		return rgba{uint8(d.IntN(256)), uint8(d.IntN(256)), uint8(d.IntN(256)), uint8(d.IntN(256))}
	case n < 10:
		return push3.ColorForIndex(uint8(d.IntN(128))).RGB
	}
	return rgba{uint8(d.IntN(256)), uint8(d.IntN(256)), uint8(d.IntN(256)), 255}
}
func (d dice) theme() widgets.Theme {
	if d.yes() {
		return odd
	}
	return std
}
func (d dice) text(most int) string {
	r := make([]rune, d.IntN(most+1))
	for i := range r {
		r[i] = rune(d.in(32, 126))
		if d.IntN(30) == 0 {
			r[i] = []rune("é€\n\t😀\x00\x7f…ß")[d.IntN(9)]
		}
	}
	return string(r)
}
func (d dice) frac() float64 { return d.Float64()*1.4 - 0.2 }
func (d dice) knob() widgets.Knob {
	k := widgets.Knob{Label: d.text(8), Value: d.Float64()*300 - 100, Min: float64(d.in(-64, 0)), Max: float64(d.in(-10, 127)), ValueScale: d.in(-1, 3), Bipolar: d.yes()}
	if d.yes() {
		k.Color = d.colour()
	}
	return k
}
func (d dice) row() widgets.ListRow {
	r := widgets.ListRow{Text: d.text(24), Bg: d.colour(), TextCol: d.colour()}
	if d.yes() {
		r.Icon = icons[d.IntN(len(icons))]
	}
	return r
}
func (d dice) rows(most int) []widgets.ListRow {
	r := make([]widgets.ListRow, d.IntN(most+1))
	for i := range r {
		r[i] = d.row()
	}
	return r
}
func (d dice) header() widgets.HeaderCol {
	return widgets.HeaderCol{Col: d.in(0, 7), Label: d.text(14), Toggle: d.yes(), On: d.yes(), Name: d.text(12), Value: d.text(12), ValueColor: d.colour()}
}

// icons: full, holes, see-through, other sizes.
var icons = []*image.NRGBA{icon(13, 13, 0), icon(13, 13, 1), icon(20, 7, 2), icon(1, 1, 0), icon(0, 0, 0)}

func icon(w, h, kind int) *image.NRGBA {
	m := image.NewNRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			c := rgba{uint8(x * 19), uint8(y * 19), 200, 255}
			if kind == 1 && (x+y)%3 == 0 {
				c.A = 0
			} else if kind == 2 {
				c.A = uint8((x*w + y) * 11)
			}
			m.SetNRGBA(x, y, c)
		}
	}
	return m
}

type img = *image.NRGBA

// shows draws the first throw of the dice that changes the picture.
func shows(m img, throw func() func(m img)) {
	for {
		draw, on := throw(), &image.NRGBA{Pix: bytes.Clone(m.Pix), Stride: m.Stride, Rect: m.Rect}
		rec.Try(func() { draw(on) })
		if !bytes.Equal(on.Pix, m.Pix) {
			draw(m)
			return
		}
	}
}

// how one function is tried: draw for case i of the random ones, and chosen ones
type trial struct {
	name   string
	w, h   int // canvas
	random func(d dice, m img)
	chosen map[string]func(m img)
	order  []string
}

func (t *trial) add(name string, f func(m img)) {
	if t.chosen == nil {
		t.chosen = map[string]func(m img){}
	}
	t.chosen[name] = f
	t.order = append(t.order, name)
}

// boxes gives a rectangle of each kind: nothing, over each edge, outside, all.
func boxes(w, h int, f func(name string, x, y, bw, bh int)) {
	for _, b := range []struct {
		name       string
		x, y, w, h int
	}{
		{"inside", 10, 9, 31, 17}, {"no width", 5, 5, 0, 9}, {"no height", 5, 5, 9, 0}, {"negative size", 30, 30, -9, -9},
		{"one pixel", 3, 4, 1, 1}, {"over left", -7, 8, 20, 15}, {"over top", 8, -7, 20, 15}, {"over right", w - 9, 8, 20, 15},
		{"over bottom", 8, h - 6, 20, 15}, {"over all", -5, -5, w + 10, h + 10}, {"outside left", -50, 5, 20, 20},
		{"outside right", w + 1, 5, 20, 20}, {"far away", 1000000, -1000000, 20, 20}, {"last pixel", w - 1, h - 1, 1, 1},
	} {
		f(b.name, b.x, b.y, b.w, b.h)
	}
}

var alphabet = func() (s string) {
	for c := ' '; c <= '~'; c++ {
		s += string(c)
	}
	return s
}()

var texts = []struct{ name, s string }{
	{"empty", ""}, {"space", " "}, {"word", "Track 1"}, {"long", alphabet + alphabet}, {"not ASCII", "Grüße 😀 …"}, {"control", "a\tb\nc\x00d\x7f"},
}

func trials() (all []*trial) {
	fn := func(name string, w, h int, random func(d dice, m img)) *trial {
		t := &trial{name: name, w: w, h: h, random: random}
		all = append(all, t)
		return t
	}

	t := fn("FillRect", 80, 40, func(d dice, m img) {
		gfx.FillRect(m, d.in(-20, 90), d.in(-20, 50), d.in(-3, 60), d.in(-3, 40), d.colour())
	})
	boxes(80, 40, func(n string, x, y, w, h int) { t.add(n, func(m img) { gfx.FillRect(m, x, y, w, h, red) }) })
	t.add("see-through", func(m img) { gfx.FillRect(m, 5, 5, 30, 20, glass) })
	t.add("almost clear", func(m img) { gfx.FillRect(m, 5, 5, 30, 20, rgba{255, 200, 3, 1}) })
	t.add("colour not set", func(m img) { gfx.FillRect(m, 5, 5, 30, 20, unset) })

	t = fn("DrawIcon", 80, 40, func(d dice, m img) { gfx.DrawIcon(m, icons[d.IntN(len(icons))], d.in(-15, 80), d.in(-15, 40)) })
	for i, ic := range icons {
		t.add(fmt.Sprint("icon ", i), func(m img) { gfx.DrawIcon(m, ic, 20, 10) })
	}
	for _, p := range []struct {
		n    string
		x, y int
	}{{"left", -6, 9}, {"top", 9, -6}, {"right", 75, 9}, {"bottom", 9, 35}, {"outside", -40, 9}} {
		t.add(p.n, func(m img) { gfx.DrawIcon(m, icons[1], p.x, p.y) })
	}

	t = fn("Draw", 120, 24, func(d dice, m img) { text.Draw(m, d.in(-20, 120), d.in(-3, 36), d.text(18), d.colour()) })
	for _, s := range texts {
		t.add(s.name, func(m img) { text.Draw(m, 3, 14, s.s, red) })
	}
	for _, c := range alphabet {
		t.add(fmt.Sprintf("letter %02x", c), func(m img) { text.Draw(m, 5, 14, string(c), rgba{255, 255, 255, 255}) })
	}
	for _, p := range []struct {
		n    string
		x, y int
	}{{"left", -3, 14}, {"top", 5, 4}, {"right", 90, 14}, {"bottom", 5, 28}, {"above", 5, -9}, {"far away", -1000000, 1000000}} {
		t.add(p.n, func(m img) { text.Draw(m, p.x, p.y, "Edge gjq", red) })
	}
	t.add("see-through", func(m img) { text.Draw(m, 5, 14, "Glass", glass) })
	t.add("colour not set", func(m img) { text.Draw(m, 5, 14, "Nothing", unset) })

	t = fn("DrawScaled", 160, 60, func(d dice, m img) {
		text.DrawScaled(m, d.in(-30, 120), d.in(-3, 70), d.in(-1, 4), d.text(9), d.colour())
	})
	for _, scale := range []int{-1, 0, 1, 2, 3, 4} {
		t.add(fmt.Sprint("scale ", scale), func(m img) { text.DrawScaled(m, 4, 50, scale, "Aj1", red) })
	}
	for _, s := range texts {
		t.add(s.name, func(m img) { text.DrawScaled(m, 3, 30, 2, s.s, red) })
	}
	t.add("see-through", func(m img) { text.DrawScaled(m, 5, 34, 2, "Glass", glass) })
	t.add("colour not set", func(m img) { text.DrawScaled(m, 5, 34, 2, "Nothing", unset) })
	t.add("edges", func(m img) { text.DrawScaled(m, -9, 9, 3, "Out of the picture", red) })

	t = fn("DrawBorder", 80, 40, func(d dice, m img) {
		widgets.DrawBorder(m, d.in(-20, 90), d.in(-20, 50), d.in(-3, 60), d.in(-3, 40), d.colour())
	})
	boxes(80, 40, func(n string, x, y, w, h int) { t.add(n, func(m img) { widgets.DrawBorder(m, x, y, w, h, red) }) })

	t = fn("DrawHLine", 80, 40, func(d dice, m img) {
		widgets.DrawHLine(m, d.in(-20, 90), d.in(-2, 42), d.in(-3, 100), d.colour())
	})
	boxes(80, 40, func(n string, x, y, w, _ int) { t.add(n, func(m img) { widgets.DrawHLine(m, x, y, w, red) }) })

	t = fn("DrawVLine", 80, 40, func(d dice, m img) {
		widgets.DrawVLine(m, d.in(-2, 82), d.in(-20, 50), d.in(-3, 60), d.colour())
	})
	boxes(80, 40, func(n string, x, y, _, h int) { t.add(n, func(m img) { widgets.DrawVLine(m, x, y, h, red) }) })

	fracs := []float64{-1, 0, 0.001, 0.25, 0.5, 0.999, 1, 2, math.Inf(1), math.Inf(-1)}
	t = fn("DrawMeter", 80, 40, func(d dice, m img) {
		widgets.DrawMeter(m, d.in(-20, 70), d.in(-9, 40), d.in(-3, 90), d.in(-3, 30), d.frac(), d.colour(), d.colour())
	})
	boxes(80, 40, func(n string, x, y, w, h int) {
		t.add(n, func(m img) { widgets.DrawMeter(m, x, y, w, h, 0.4, red, glass) })
	})
	for _, f := range fracs {
		t.add(fmt.Sprint("filled ", f), func(m img) { widgets.DrawMeter(m, 7, 7, 61, 9, f, red, unset) })
	}

	t = fn("DrawMeterV", 80, 40, func(d dice, m img) {
		widgets.DrawMeterV(m, d.in(-20, 70), d.in(-9, 40), d.in(-3, 90), d.in(-3, 30), d.frac(), d.colour(), d.colour())
	})
	boxes(80, 40, func(n string, x, y, w, h int) {
		t.add(n, func(m img) { widgets.DrawMeterV(m, x, y, w, h, 0.4, red, glass) })
	})
	for _, f := range fracs {
		t.add(fmt.Sprint("filled ", f), func(m img) { widgets.DrawMeterV(m, 7, 3, 9, 33, f, red, unset) })
	}

	t = fn("DrawHeader", 120, 40, func(d dice, m img) {
		widgets.DrawHeader(m, d.theme(), d.in(-9, 40), d.in(-3, 130), d.in(-3, 30), d.text(18))
	})
	for _, s := range texts {
		t.add(s.name, func(m img) { widgets.DrawHeader(m, odd, 4, 110, 16, s.s) })
	}

	t = fn("DrawStatusBar", 120, 40, func(d dice, m img) {
		widgets.DrawStatusBar(m, d.theme(), d.in(-9, 40), d.in(-3, 130), d.in(-3, 30), d.text(18), d.yes())
	})
	for _, s := range texts {
		t.add(s.name, func(m img) { widgets.DrawStatusBar(m, std, 4, 110, 16, s.s, false) })
		t.add(s.name+", error", func(m img) { widgets.DrawStatusBar(m, odd, 4, 110, 16, s.s, true) })
	}

	t = fn("DrawArc", 80, 60, func(d dice, m img) {
		widgets.DrawArc(m, d.in(-5, 85), d.in(-5, 65), d.in(-1, 40), d.frac(), d.colour())
	})
	for _, f := range fracs {
		t.add(fmt.Sprint("turned ", f), func(m img) { widgets.DrawArc(m, 40, 30, 21, f, red) })
	}
	for _, r := range []int{-3, 0, 1, 2, 29, 60} {
		t.add(fmt.Sprint("radius ", r), func(m img) { widgets.DrawArc(m, 40, 30, r, 0.7, red) })
	}
	t.add("over the corner", func(m img) { widgets.DrawArc(m, 2, 2, 15, 1, glass) })

	t = fn("DrawPadGrid", 80, 60, func(d dice, m img) {
		cols, rows := d.in(0, 9), d.in(0, 9)
		c := make([]rgba, cols*rows)
		for i := range c {
			c[i] = d.colour()
		}
		widgets.DrawPadGrid(m, d.in(-9, 40), d.in(-9, 30), d.in(-1, 12), cols, rows, func(col, row int) rgba { return c[row*cols+col] })
	})
	grid := func(c, r int) rgba { return rgba{uint8(c * 30), uint8(r * 30), 90, 255} }
	t.add("pads", func(m img) { widgets.DrawPadGrid(m, 3, 2, 7, 8, 8, grid) })
	t.add("cells of 2", func(m img) { widgets.DrawPadGrid(m, 3, 2, 2, 8, 8, grid) })
	t.add("none", func(m img) { widgets.DrawPadGrid(m, 3, 2, 7, 0, 8, grid) })
	t.add("over the edges", func(m img) { widgets.DrawPadGrid(m, -9, -9, 15, 8, 8, grid) })

	knobs := []struct {
		name string
		k    widgets.Knob
	}{
		{"empty", widgets.Knob{}}, {"least", widgets.Knob{Label: "Vol", Max: 127}}, {"most", widgets.Knob{Label: "Vol", Value: 127, Max: 127}},
		{"middle", widgets.Knob{Label: "Pan", Min: -64, Max: 64, Color: red}}, {"middle, two ways", widgets.Knob{Label: "Pan", Min: -64, Max: 64, Bipolar: true}},
		{"left, two ways", widgets.Knob{Value: -20, Min: -64, Max: 64, Bipolar: true}}, {"right, two ways", widgets.Knob{Value: 33.3, Min: -64, Max: 64, Bipolar: true, Color: glass}},
		{"below", widgets.Knob{Value: -9, Max: 127}}, {"above", widgets.Knob{Value: 200, Max: 127}}, {"no range", widgets.Knob{Value: 5, Min: 9, Max: 9}},
		{"half up", widgets.Knob{Value: 0.5, Max: 4}}, {"half down", widgets.Knob{Value: 2.5, Max: 4}}, {"minus zero", widgets.Knob{Value: -0.3, Min: -1, Max: 1}},
		{"large text", widgets.Knob{Label: "Big", Value: 42, Max: 127, ValueScale: 2}}, {"long text", widgets.Knob{Label: "A much too long name é", Value: 1e9, Max: 2e9}},
	}
	knob := func(name string, draw func(m img, t widgets.Theme, x, y, r int, k widgets.Knob)) {
		t := fn(name, 100, 90, func(d dice, m img) { draw(m, d.theme(), d.in(-5, 105), d.in(-5, 95), d.in(-1, 35), d.knob()) })
		for _, k := range knobs {
			t.add(k.name, func(m img) { draw(m, odd, 50, 35, 24, k.k) })
		}
		t.add("theme of the program", func(m img) { draw(m, std, 50, 35, 24, knobs[3].k) })
		t.add("radius 0", func(m img) { draw(m, std, 50, 35, 0, knobs[3].k) })
	}
	knob("DrawKnob", widgets.DrawKnob)
	knob("DrawKnobFull", widgets.DrawKnobFull)
	knob("DrawKnobArc", widgets.DrawKnobArc)

	t = fn("DrawFader", 100, 90, func(d dice, m img) {
		widgets.DrawFader(m, d.theme(), d.in(-9, 90), d.in(-9, 60), d.in(-3, 40), d.in(-3, 70), d.knob())
	})
	for _, k := range knobs {
		t.add(k.name, func(m img) { widgets.DrawFader(m, odd, 40, 20, 14, 50, k.k) })
	}

	t = fn("DrawEnvelope", 100, 60, func(d dice, m img) {
		p := make([]float64, d.in(0, 7))
		for i := range p {
			p[i] = d.frac()
		}
		widgets.DrawEnvelope(m, d.in(-9, 40), d.in(-9, 30), d.in(-3, 110), d.in(-3, 50), p, d.colour())
	})
	for _, p := range []struct {
		n string
		p []float64
	}{{"none", nil}, {"one", []float64{0.5}}, {"flat", []float64{0.5, 0.5}}, {"steep", []float64{0, 1, 0, 1}}, {"ADSR", []float64{0, 1, 0.6, 0.6, 0}}, {"outside", []float64{-1, 2, 0.3}}} {
		t.add(p.n, func(m img) { widgets.DrawEnvelope(m, 5, 5, 88, 48, p.p, red) })
	}
	t.add("no width", func(m img) { widgets.DrawEnvelope(m, 5, 5, 0, 48, []float64{0, 1, 0}, glass) })

	t = fn("DrawBreadcrumbBar", 120, 40, func(d dice, m img) {
		widgets.DrawBreadcrumbBar(m, d.theme(), d.in(-9, 40), d.in(-3, 130), d.text(18), d.text(3))
	})
	for _, s := range texts {
		t.add(s.name, func(m img) { widgets.DrawBreadcrumbBar(m, odd, 4, 110, s.s, "") })
		t.add("status "+s.name, func(m img) { widgets.DrawBreadcrumbBar(m, std, 4, 110, "Files", s.s) })
	}

	some := []widgets.ListRow{{Text: "One", Bg: red, TextCol: rgba{0, 255, 0, 255}}, {Text: "Two", Icon: icons[1], TextCol: red}, {Icon: icons[2], Text: "Three, a long name that does not fit"}, {}, {Text: "Five", TextCol: glass}}
	t = fn("DrawListRows", 160, 90, func(d dice, m img) {
		shows(m, func() func(m img) {
			th, y, w, rowH, maxY, rows, cursor, scroll := d.theme(), d.in(-9, 40), d.in(0, 170), d.in(3, 24), d.in(-9, 100), d.rows(9), d.in(-1, 9), d.in(0, 5)
			return func(m img) { widgets.DrawListRows(m, th, y, w, rowH, maxY, rows, cursor, scroll) }
		})
	})
	list := func(name string, y, w, rowH, maxY int, rows []widgets.ListRow, cursor, scroll int) {
		t.add(name, func(m img) { widgets.DrawListRows(m, odd, y, w, rowH, maxY, rows, cursor, scroll) })
	}
	list("none", 5, 150, 16, 85, nil, 0, 0)
	list("all", 5, 150, 16, 85, some, 1, 0)
	list("one too many", 5, 150, 18, 85, some, 4, 0)
	list("scrolled", 5, 150, 18, 85, some, 4, 1)
	list("scrolled past the end", 5, 150, 18, 85, some, 4, 9)
	list("no cursor", 5, 150, 18, 85, some, -1, 0)
	list("no room", 80, 150, 18, 40, some, 0, 0)

	t = fn("DrawListCols", 160, 60, func(d dice, m img) {
		shows(m, func() func(m img) {
			th, y, h, colW, maxX, rows, cursor, scroll := d.theme(), d.in(-9, 30), d.in(0, 60), d.in(5, 60), d.in(-9, 170), d.rows(9), d.in(-1, 9), d.in(0, 5)
			return func(m img) { widgets.DrawListCols(m, th, y, h, colW, maxX, rows, cursor, scroll) }
		})
	})
	cols := func(name string, y, h, colW, maxX int, rows []widgets.ListRow, cursor, scroll int) {
		t.add(name, func(m img) { widgets.DrawListCols(m, odd, y, h, colW, maxX, rows, cursor, scroll) })
	}
	cols("none", 5, 30, 40, 160, nil, 0, 0)
	cols("all", 5, 30, 32, 160, some, 1, 0)
	cols("scrolled", 5, 30, 40, 160, some, 4, 1)
	cols("scrolled past the end", 5, 30, 40, 160, some, 4, 9)
	cols("no room", 5, 30, 40, 20, some, 0, 0)

	t = fn("DrawScrollbar", 80, 60, func(d dice, m img) {
		widgets.DrawScrollbar(m, d.theme(), d.in(-9, 30), d.in(0, 70), d.in(0, 90), d.in(0, 60), d.in(0, 9), d.in(0, 60))
	})
	bar := func(name string, total, vis, scroll int) {
		t.add(name, func(m img) { widgets.DrawScrollbar(m, odd, 5, 55, 70, total, vis, scroll) })
	}
	bar("nothing", 0, 7, 0)
	bar("all fits", 7, 7, 0)
	bar("top", 8, 7, 0)
	bar("end", 20, 7, 13)
	bar("small thumb", 5000, 7, 2500)

	t = fn("DrawScrollbarH", 80, 60, func(d dice, m img) {
		widgets.DrawScrollbarH(m, d.theme(), d.in(-9, 30), d.in(0, 90), d.in(0, 65), d.in(0, 60), d.in(0, 9), d.in(0, 60))
	})
	barH := func(name string, total, vis, scroll int) {
		t.add(name, func(m img) { widgets.DrawScrollbarH(m, odd, 5, 75, 50, total, vis, scroll) })
	}
	barH("nothing", 0, 7, 0)
	barH("all fits", 7, 7, 0)
	barH("start", 8, 7, 0)
	barH("end", 20, 7, 13)
	barH("small thumb", 5000, 7, 2500)

	t = fn("RenderList", 200, 90, func(d dice, m img) {
		v := widgets.ListView{Rows: d.rows(12), Cursor: d.in(-1, 12), Scroll: d.in(0, 6), Breadcrumb: d.text(20), Status: d.text(2), EmptyText: d.text(9)}
		widgets.RenderList(m, d.theme(), v, d.in(-5, 30), d.in(20, 210), d.in(6, 24), d.in(20, 100))
	})
	full := func(name string, v widgets.ListView) {
		t.add(name, func(m img) { widgets.RenderList(m, std, v, 4, 200, 16, 86) })
	}
	full("empty", widgets.ListView{Breadcrumb: "Files"})
	full("empty, with text", widgets.ListView{Breadcrumb: "Files", EmptyText: "(empty)"})
	full("status", widgets.ListView{Breadcrumb: "Files", Status: "Copied", Rows: some})
	full("scrolled", widgets.ListView{Breadcrumb: "Files", Rows: some, Scroll: 1, Cursor: 3})

	t = fn("RenderListH", 200, 90, func(d dice, m img) {
		v := widgets.HListView{Cols: d.rows(12), Cursor: d.in(-1, 12), Scroll: d.in(0, 6), Breadcrumb: d.text(20), Status: d.text(2), EmptyText: d.text(9)}
		widgets.RenderListH(m, d.theme(), v, d.in(-5, 30), d.in(20, 210), d.in(6, 50), d.in(9, 70), d.in(20, 210))
	})
	fullH := func(name string, v widgets.HListView) {
		t.add(name, func(m img) { widgets.RenderListH(m, std, v, 4, 200, 30, 60, 200) })
	}
	fullH("empty", widgets.HListView{Breadcrumb: "Files"})
	fullH("empty, with text", widgets.HListView{Breadcrumb: "Files", EmptyText: "(empty)"})
	fullH("status", widgets.HListView{Breadcrumb: "Files", Status: "Copied", Cols: some})
	fullH("scrolled", widgets.HListView{Breadcrumb: "Files", Cols: some, Scroll: 1, Cursor: 3})

	t = fn("DrawKVRows", 160, 90, func(d dice, m img) {
		r := make([]widgets.KVRow, d.IntN(7))
		for i := range r {
			r[i] = widgets.KVRow{Label: d.text(8), Value: d.text(12), ValueCol: d.colour()}
		}
		widgets.DrawKVRows(m, d.theme(), d.in(-9, 40), d.in(0, 170), d.in(0, 30), d.in(0, 90), d.in(0, 100), r)
	})
	kv := []widgets.KVRow{{Label: "Intercept", Value: "ON", ValueCol: red}, {Label: "Forward", Value: "OFF"}, {}}
	t.add("none", func(m img) { widgets.DrawKVRows(m, std, 5, 150, 20, 70, 80, nil) })
	t.add("all", func(m img) { widgets.DrawKVRows(m, std, 5, 150, 20, 70, 80, kv) })
	t.add("one just fits", func(m img) { widgets.DrawKVRows(m, odd, 5, 150, 20, 70, 25, kv) })
	t.add("no room", func(m img) { widgets.DrawKVRows(m, odd, 5, 150, 20, 70, 24, kv) })

	t = fn("DrawBotStrip", 240, 30, func(d dice, m img) {
		var b [8]widgets.SoftButton
		for i := range b {
			if d.IntN(3) > 0 {
				b[i] = widgets.SoftButton{Label: d.text(6), State: widgets.SoftButtonState(d.in(0, 3)), Group: d.in(0, 9)}
				if d.yes() {
					b[i].Color = d.colour()
				}
			}
		}
		widgets.DrawBotStrip(m, d.theme(), d.in(-5, 20), d.in(0, 250), d.in(3, 40), d.in(-1, 24), b, d.text(9))
	})
	strip := func(name string, hint string, b ...widgets.SoftButton) {
		t.add(name, func(m img) {
			widgets.DrawBotStrip(m, std, 6, 240, 30, 18, [8]widgets.SoftButton(append(b, make([]widgets.SoftButton, 8-len(b))...)), hint)
		})
	}
	strip("empty", "")
	strip("hint", "press")
	strip("states", "", widgets.SoftButton{Label: "A"}, widgets.SoftButton{Label: "B", State: widgets.SoftOn}, widgets.SoftButton{Label: "C", State: widgets.SoftOff}, widgets.SoftButton{Label: "D", State: widgets.SoftConfirm})
	strip("own colours", "", widgets.SoftButton{Label: "A", Color: red}, widgets.SoftButton{Label: "B", State: widgets.SoftOn, Color: glass}, widgets.SoftButton{Label: "C", State: widgets.SoftConfirm, Color: red})
	strip("groups", "", widgets.SoftButton{Label: "1", Group: 1}, widgets.SoftButton{Label: "2", Group: 2}, widgets.SoftButton{Label: "3", Group: 3}, widgets.SoftButton{Label: "4", Group: 4}, widgets.SoftButton{Label: "5", Group: 5}, widgets.SoftButton{Label: "", Group: 1})
	strip("too long", "a hint that is too long", widgets.SoftButton{Label: "Much too long"})
	t.add("strip in the colour of a button", func(m img) {
		same := odd
		same.Accent = same.DarkGray
		widgets.DrawBotStrip(m, same, 6, 240, 30, 18, [8]widgets.SoftButton{{Label: "X", State: widgets.SoftConfirm}}, "")
	})

	t = fn("DimImage", 40, 20, func(d dice, m img) { widgets.DimImage(m, d.frac()) })
	for _, k := range []float64{-1, 0, 0.4, 0.5, 0.999, 1, 2} {
		t.add(fmt.Sprint("keep ", k), func(m img) { widgets.DimImage(m, k) })
	}

	t = fn("DrawOnOffBox", 80, 30, func(d dice, m img) {
		widgets.DrawOnOffBox(m, d.theme(), d.in(-9, 80), d.in(-9, 30), d.text(6), d.yes())
	})
	for _, s := range texts {
		t.add(s.name+", on", func(m img) { widgets.DrawOnOffBox(m, std, 4, 5, s.s, true) })
		t.add(s.name+", off", func(m img) { widgets.DrawOnOffBox(m, odd, 4, 5, s.s, false) })
	}

	t = fn("DrawTouchHeader", 480, 60, func(d dice, m img) {
		c := make([]widgets.HeaderCol, d.IntN(9))
		for i := range c {
			c[i] = d.header()
		}
		widgets.DrawTouchHeader(m, d.theme(), c)
	})
	head := func(name string, c ...widgets.HeaderCol) {
		t.add(name, func(m img) { widgets.DrawTouchHeader(m, std, c) })
	}
	head("none")
	head("button", widgets.HeaderCol{Label: "Loop"})
	head("switch", widgets.HeaderCol{Col: 1, Label: "Loop", Toggle: true}, widgets.HeaderCol{Col: 2, Label: "Loop", Toggle: true, On: true})
	head("knob", widgets.HeaderCol{Col: 7, Name: "Loop Start", Value: "97.1.1"}, widgets.HeaderCol{Col: 3, Name: "Gain", Value: "-3 dB", ValueColor: red})
	head("no name", widgets.HeaderCol{Col: 4, Label: "Only", Value: "not shown"})
	head("too long", widgets.HeaderCol{Label: "A very long button", Toggle: true, Name: "A very long knob", Value: "a very long value"})
	return all
}

func TestDraw(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("draw.txt")()
	rec.Theme("default", std)
	rec.Theme("odd", odd)
	run := func(f *trial, name, ground string, draw func(m img)) {
		rec.Case(f.name + "/" + name)
		m := rec.Canvas(f.w, f.h, ground)
		draw(m)
		rec.End(m, nil)
	}
	for _, f := range trials() {
		for _, n := range f.order {
			run(f, n, "pattern", f.chosen[n])
		}
		run(f, "on a clear picture", "clear", f.chosen[f.order[0]])
		d := diceFor(f.name)
		for i := 0; i < random; i++ {
			run(f, fmt.Sprint("random ", i), "pattern", func(m img) { f.random(d, m) })
		}
	}
	pure()
	codec()
}

// pure: functions that give a number or a text.
func pure() {
	d := diceFor("pure")
	each := func(name string, f func(i int)) {
		rec.Case(name)
		for i := 0; i < random; i++ {
			f(i)
		}
	}
	each("Width", func(i int) {
		s := d.text(30)
		if i < len(texts) {
			s = texts[i].s
		}
		rec.Line("Width", []any{s}, text.Width(s))
	})
	each("WidthScaled", func(int) {
		s, n := d.text(30), d.in(-1, 5)
		rec.Line("WidthScaled", []any{s, n}, text.WidthScaled(s, n))
	})
	each("Truncate", func(i int) {
		s, n := d.text(30), d.in(-2, 34)
		if i < 24 {
			s, n = texts[i%6].s, i/6*3-1 // -1, 2, 5, 8
		}
		rec.Line("Truncate", []any{s, n}, text.Truncate(s, n))
	})
	each("ColWidth", func(int) {
		w := d.in(-9, 1000)
		rec.Line("ColWidth", []any{w}, layout.ColWidth(w))
	})
	each("ColSpan", func(int) {
		w, a, n := d.in(-9, 1000), d.in(-1, 9), d.in(-1, 9)
		x, cw := layout.ColSpan(w, a, n)
		rec.Line("ColSpan", []any{w, a, n}, []int{x, cw})
	})
	each("Content", func(int) {
		w, h, b := d.in(0, 1000), d.in(0, 200), layout.Bars{TopH: d.in(0, 120), BottomH: d.in(0, 120)}
		r := layout.Content(w, h, b)
		rec.Line("Content", []any{w, h, b}, []int{r.Min.X, r.Min.Y, r.Max.X, r.Max.Y})
	})
}

// codec: picture to bytes for the screen and back.
func codec() {
	for _, s := range []struct {
		name string
		w, h int
	}{{"screen", 960, 160}, {"half", 480, 80}, {"double", 1920, 320}, {"one pixel", 1, 1}, {"odd size", 333, 77}, {"tall", 50, 700}} {
		rec.Case("ToBGR565/" + s.name)
		m := rec.Canvas(s.w, s.h, "pattern")
		px := display.ToBGR565(m)
		rec.Line("ToBGR565", []any{}, rec.Hash(px))
		rec.End(m, px[:display.FrameBytes])
	}
	rec.Case("ToBGR565/one line more") // Go's slow way
	m := rec.Canvas(960, 161, "pattern")
	px := display.ToBGR565(m)
	rec.Line("ToBGR565", []any{}, rec.Hash(px))
	rec.End(m, px[:display.FrameBytes])

	rec.Case("EncodeFrame/screen")
	m = rec.Canvas(960, 160, "pattern")
	frame := make([]byte, display.FrameBytes)
	display.EncodeFrame(m, frame)
	rec.Line("EncodeFrame", []any{}, rec.Hash(frame))
	rec.End(m, frame)

	rec.Case("FromBGR565/every colour") // pixel n has the value n*7, all 65536 come
	for i := 0; i < len(frame)/2; i++ {
		frame[i*2], frame[i*2+1] = byte(i*7), byte(i*7>>8)
	}
	rec.Line("input", "word n is n*7 mod 65536, low byte first", len(frame)/2)
	back := display.FromBGR565(frame)
	rec.Line("FromBGR565", []any{rec.Hash(frame)}, rec.Hash(back.Pix))
	rgb := image.NewRGBA(image.Rect(0, 0, 960, 160))
	display.DecodeRGBA(frame, rgb)
	rec.Line("DecodeRGBA", []any{rec.Hash(frame)}, rec.Hash(rgb.Pix))
	wire := make([]byte, len(frame))
	display.ToWire(wire, frame)
	rec.Line("ToWire", []any{rec.Hash(frame)}, rec.Hash(wire))
	rec.Stop()
}
