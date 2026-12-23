// Tables: colours, button numbers, pads, encoders and the letters of the screen font.
package cases

import (
	"image"
	"sort"
	"strings"
	"testing"

	"github.com/federico-pepe/ableton-push-hack/core/gfx/text"
	"github.com/federico-pepe/ableton-push-hack/core/push3"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
)

func TestTables(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("tables.txt")()

	rec.Case("ColorForIndex")
	for i := 0; i < 256; i++ {
		e := push3.ColorForIndex(uint8(i))
		rec.Line("ColorForIndex", []any{i}, []any{e.Index, e.Name, e.RGB})
	}
	rec.Case("ColorByName")
	var names []string
	for n := range push3.NamedColors {
		names = append(names, n)
	}
	sort.Strings(names)
	for _, n := range append(names, "Red", "DK_WINE", "", "no such colour", " red") {
		i, ok := push3.ColorByName(n)
		rec.Line("ColorByName", []any{n}, []any{i, ok})
	}
	rec.Case("Palette")
	for _, e := range push3.Palette {
		rec.Line("Palette", e.Index, e.Name, e.RGB)
	}

	rec.Case("button numbers") // constants of core/push3/buttons.go, listed by overlay.py
	for _, c := range push3.RecConsts {
		rec.Line(c.Name, c.Value)
	}
	rec.Case("LEDButtons")
	for _, cc := range push3.LEDButtons {
		rec.Line("LEDButtons", cc)
	}
	rec.Case("numbers in a row")
	for n := 0; n < 8; n++ {
		rec.Line("CCScreenTopN", []any{n}, push3.CCScreenTopN(n))
		rec.Line("CCScreenBotN", []any{n}, push3.CCScreenBotN(n))
		rec.Line("CCEncoderN", []any{n}, push3.CCEncoderN(n))
		rec.Line("NoteEncoderTouchN", []any{n}, push3.NoteEncoderTouchN(n))
	}
	rec.Case("each byte")
	for i := 0; i < 256; i++ {
		b := uint8(i)
		col, row := push3.PadCoord(b)
		rec.Line("IsPadNote", []any{i}, push3.IsPadNote(b))
		rec.Line("PadCoord", []any{i}, []int{col, row})
		rec.Line("IsEncoderCC", []any{i}, push3.IsEncoderCC(b))
		rec.Line("IsRGBButton", []any{i}, push3.IsRGBButton(b))
		rec.Line("DecodeRel", []any{i}, push3.DecodeRel(b))
	}
	rec.Case("PadNote")
	for row := 0; row < 8; row++ {
		for col := 0; col < 8; col++ {
			rec.Line("PadNote", []any{col, row}, push3.PadNote(col, row))
		}
	}
	d := diceFor("remap")
	rec.Case("ScaleVal")
	for i := 0; i < random; i++ {
		v, lo, hi := uint8(d.IntN(128)), uint8(d.IntN(128)), uint8(d.IntN(128))
		rec.Line("ScaleVal", []any{v, lo, hi}, push3.ScaleVal(v, lo, hi))
	}
	rec.Case("ClampInt")
	for i := 0; i < random; i++ {
		v, lo, hi := d.in(-200, 200), d.in(-99, 99), d.in(-99, 99)
		rec.Line("ClampInt", []any{v, lo, hi}, push3.ClampInt(v, lo, hi))
	}

	// Tamzen, as Draw shows it. Each letter: 7 x 13, base line under row 10.
	rec.Stop() // the calls of Draw here are no facts
	type glyph struct {
		c    string
		rows []string
	}
	var font []glyph
	for c := ' '; c <= '~'; c++ {
		if string(c) != strings.ToUpper(string(c)) {
			continue // never drawn
		}
		m := image.NewNRGBA(image.Rect(0, 0, 21, 40)) // letter at 7, 10. Room around it
		text.Draw(m, 7, 20, string(c), red)
		rows := make([]string, 13)
		for y := 0; y < 40; y++ {
			for x := 0; x < 21; x++ {
				p := m.NRGBAAt(x, y)
				if p != unset && p != red {
					t.Fatalf("%q: a pixel that is half on", c)
				}
				if x >= 7 && x < 14 && y >= 10 && y < 23 {
					rows[y-10] += map[bool]string{false: ".", true: "#"}[p == red]
				} else if p == red {
					t.Fatalf("%q: a pixel at %d,%d, outside of 7 x 13", c, x-7, y-10)
				}
			}
		}
		font = append(font, glyph{string(c), rows})
	}
	rec.Case("font")
	for _, g := range font {
		rec.Line("Tamzen", g.c, g.rows)
	}
}
