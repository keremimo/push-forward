// Writes the two screen fonts as bits, for crates/push-draw/src/fonts.bin. fonts.sh runs it.
// Tamzen: ' ' to '~'. Then basicfont: ' ' to '~' and the box for all other characters. Each
// letter: 13 bytes, one for a row, top first. Bit 6 is the left pixel. The base line is under
// row 10.
package main

import (
	"fmt"
	"image"
	"image/color"
	"os"
	"strings"

	"golang.org/x/image/font"
	"golang.org/x/image/font/basicfont"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	"github.com/federico-pepe/ableton-push-hack/core/gfx/text"
)

const w, h, ascent = 7, 13, 11

func stop(format string, a ...any) {
	fmt.Fprintf(os.Stderr, "fonts: "+format+"\n", a...)
	os.Exit(1)
}

// letter gives the rows of one letter. draw puts it at x, y (base line).
func letter(name string, draw func(m *image.NRGBA, x, y int)) (rows [h]byte) {
	const x0, y0 = 14, 13
	m := image.NewNRGBA(image.Rect(0, 0, 5*w, 3*h))
	draw(m, x0, y0+ascent)
	for y := 0; y < 3*h; y++ {
		for x := 0; x < 5*w; x++ {
			switch p := m.NRGBAAt(x, y); {
			case p == color.NRGBA{}:
			case p != color.NRGBA{255, 255, 255, 255}:
				stop("%s: a pixel that is neither on nor off", name)
			case x < x0 || x >= x0+w || y < y0 || y >= y0+h:
				stop("%s: a pixel outside of 7 x 13", name)
			default:
				rows[y-y0] |= 1 << (w - 1 - (x - x0))
			}
		}
	}
	return rows
}

func main() {
	ttf, err := os.ReadFile(os.Args[1])
	if err != nil {
		stop("%v", err)
	}
	parsed, err := opentype.Parse(ttf)
	if err != nil {
		stop("%v", err)
	}
	// Same options as face7x13 in core/gfx/text. Checked below
	tamzen, err := opentype.NewFace(parsed, &opentype.FaceOptions{Size: 13, DPI: 72, Hinting: font.HintingFull})
	if err != nil {
		stop("%v", err)
	}
	if m := tamzen.Metrics(); m.Ascent.Ceil() != ascent || m.Descent.Ceil() != h-ascent {
		stop("Tamzen: another size: %v", m)
	}
	white := color.NRGBA{255, 255, 255, 255}
	with := func(f font.Face, c rune) [h]byte {
		if a, ok := f.GlyphAdvance(c); !ok && c != '\ufffd' || a != fixed.I(w) {
			stop("%q: not 7 wide", c)
		}
		return letter(fmt.Sprintf("%q", c), func(m *image.NRGBA, x, y int) {
			(&font.Drawer{Dst: m, Src: image.White, Face: f, Dot: fixed.P(x, y)}).DrawString(string(c))
		})
	}
	var out []byte
	for c := ' '; c <= '~'; c++ {
		rows := with(tamzen, c)
		if s := string(c); s == strings.ToUpper(s) { // text.Draw has no small letters
			if rows != letter(s, func(m *image.NRGBA, x, y int) { text.Draw(m, x, y, s, white) }) {
				stop("%q: text.Draw draws another letter", c)
			}
		}
		for d := ' '; d <= '~'; d++ {
			if tamzen.Kern(c, d) != 0 {
				stop("%q%q: moved together", c, d)
			}
		}
		out = append(out, rows[:]...)
	}
	for c := ' '; c <= '~'; c++ {
		rows := with(basicfont.Face7x13, c)
		out = append(out, rows[:]...)
	}
	rows := with(basicfont.Face7x13, '\ufffd')
	out = append(out, rows[:]...)
	if _, err := os.Stdout.Write(out); err != nil {
		stop("%v", err)
	}
}
