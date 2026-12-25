package main

// ui_safestart.go -- "Prepare for update" on the SYSTEM tab, button 1. Two
// presses, like the VST3 switch. When prepared: the tab says so, and one press
// takes it back. Same work and same lock as the routes in safestart_http.go.
//
// Text here reaches the screen: ASCII only (see CLAUDE.md).

import (
	"image"
	"log"
	"strings"
	"sync"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/gfx/widgets"

	"push-manager/safestart"
	"push-manager/vst3scan"
)

const (
	prepLabel     = "PREPARE UPDATE" // "Prepare for update" is wider than the button
	prepBusyLabel = "..."
	prepNoteFor   = 30 * time.Second
	prepRest      = 500 * time.Millisecond // after a run: a quick press is not for the new button
	prepRowH      = 16
	prepLineLen   = (suiW - 16) / 7 // font is 7 px wide
	prepMaxLines  = 4
)

// prepTexts by State.Prepared. The first three also in ui/app.js.
var prepTexts = map[string]string{
	safestart.Restart:   "Not ready yet: turn your Push off and on with its power button. Then start the update in Push's settings.",
	safestart.Starting:  "Not ready yet: the Push app does not run. Wait until your Push has started.",
	safestart.Unchecked: "Not ready: Push Hack cannot check if its screen is off. Do not start the update. Run uninstall.sh from a computer first.",
	safestart.Ready:     "Ready for an AbletonOS update. Start the update in Push's settings.",
}

var prepAsk = []string{
	"Prepare for update?",
	"Hacks stop now, and Push Hack's screen is off after the next start. Continue?",
	"",
	"Press button 1 again to confirm. Any other key cancels.",
}

// updatePrep is the button and what it has to say.
type updatePrep struct {
	mu        sync.Mutex
	state     safestart.State
	loaded    bool
	busy      bool
	ended     time.Time // of the last run
	runs      int       // +1 per run: a state read before its end is old
	prompt    vst3scan.Prompt
	note      string
	noteUntil time.Time
}

// prepared: the next start leaves the screen off. Not yet "ready": prepTexts
// says that. Caller holds u.mu.
func (u *updatePrep) prepared() bool { return u.state.Prepared != "" }

// refresh reads the state. File reads: never from the frame loop.
func (u *updatePrep) refresh() {
	u.mu.Lock()
	runs := u.runs
	u.mu.Unlock()
	st := safeStart.State()
	u.mu.Lock()
	changed := false
	if !u.busy && runs == u.runs {
		was := u.prepared()
		changed = !u.loaded || was != (st.Prepared != "")
		u.state, u.loaded = st, true
		if changed {
			u.prompt.Cancel() // it asked about the old state
		}
	}
	u.mu.Unlock()
	if changed {
		shadowUIRefreshBotLEDs()
	}
}

func (u *updatePrep) say(note string) {
	u.mu.Lock()
	u.note, u.noteUntil = note, time.Now().Add(prepNoteFor)
	u.mu.Unlock()
}

func (u *updatePrep) cancelAsk() bool {
	u.mu.Lock()
	defer u.mu.Unlock()
	asked := u.prompt.Active(time.Now())
	u.prompt.Cancel()
	return asked
}

// otherKey ends the question and the note.
func (u *updatePrep) otherKey() {
	u.mu.Lock()
	u.note = ""
	u.mu.Unlock()
	if u.cancelAsk() {
		go shadowUIRefreshBotLEDs()
	}
}

// press: asks, prepares, or takes it back. One run at a time.
func (u *updatePrep) press() {
	u.mu.Lock()
	if u.busy || !u.loaded || time.Since(u.ended) < prepRest {
		u.mu.Unlock()
		return
	}
	u.note = ""
	cancel := u.prepared()
	run := cancel || u.prompt.Press(time.Now())
	u.busy = run
	u.mu.Unlock()
	go shadowUIRefreshBotLEDs()
	if !run {
		time.AfterFunc(vst3ConfirmTTL+200*time.Millisecond, shadowUIRefreshBotLEDs)
		return
	}
	go u.run(cancel)
}

func (u *updatePrep) run(cancel bool) {
	path, own := "/api/safestart/prepare", handleSafeStartPrepare
	if cancel {
		path, own = "/api/safestart/on", handleSafeStartOn
	}
	err := askSafeStart(path, own)
	st := safeStart.State()
	switch {
	case err != nil:
		log.Printf("safestart: %v", err)
		u.say(err.Error())
	case cancel && st.Next == "on":
		u.say("Cancelled. Nothing else to do.")
	case cancel:
		u.say("Push Hack's screen is off after the next start (" + st.Reason + "). Open Push Manager in a browser.")
	}
	u.mu.Lock()
	u.state, u.busy, u.ended = st, false, time.Now()
	u.runs++
	u.mu.Unlock()
	shadowUIRefreshBotLEDs()
}

func (u *updatePrep) button() (b widgets.SoftButton, led uint8) {
	u.mu.Lock()
	defer u.mu.Unlock()
	switch {
	case !u.loaded:
		return b, 0
	case u.busy:
		return widgets.SoftButton{Label: prepBusyLabel}, 0
	case u.prepared():
		return widgets.SoftButton{Label: "CANCEL"}, suiBotWhite
	case u.prompt.Active(time.Now()):
		return widgets.SoftButton{Label: "CONFIRM?", State: widgets.SoftConfirm}, suiBotGreen
	}
	return widgets.SoftButton{Label: prepLabel}, suiBotWhite
}

// lines: what the band says now. nil = no band.
func (u *updatePrep) lines(now time.Time) (out []string) {
	u.mu.Lock()
	defer u.mu.Unlock()
	if u.busy {
		return []string{"Working..."}
	}
	if u.note != "" && now.Before(u.noteUntil) {
		out = prepLines(u.note)
	}
	if u.prepared() {
		text, ok := prepTexts[u.state.Prepared]
		if !ok {
			text = prepTexts[safestart.Unchecked]
		}
		out = append(out, prepLines(text)...)
	}
	return out
}

// prepLines breaks text at spaces, for the screen. The end of a very long one
// is cut.
func prepLines(s string) (out []string) {
	line := ""
	for _, w := range strings.Fields(s) {
		w = asciiLine(w, prepLineLen)
		switch {
		case line == "":
			line = w
		case len(line)+1+len(w) <= prepLineLen:
			line += " " + w
		case len(out) == prepMaxLines-1:
			return append(out, truncate(line+strings.Repeat(" ", prepLineLen), prepLineLen))
		default:
			out, line = append(out, line), w
		}
	}
	if line != "" {
		out = append(out, line)
	}
	return out
}

// prepBandTop: the band ends above the update bar, which may cover the last px.
func prepBandTop(lines int) int { return suiContentBot - updBarH - lines*prepRowH }

// draw puts the question over the facts, or the band under them.
func (u *updatePrep) draw(img *image.NRGBA) {
	now := time.Now()
	u.mu.Lock()
	asks := !u.busy && !u.prepared() && u.prompt.Active(now)
	u.mu.Unlock()
	if asks {
		fillRect(img, 0, suiContentY, suiW, suiContentH, suiBlack)
		fillRect(img, 0, suiContentY, suiW, 2, suiAccent)
		for i, l := range prepAsk {
			col := suiWhite
			if i == 0 {
				col = suiAccent
			}
			drawText(img, 16, suiContentY+20+i*17, l, col)
		}
		return
	}
	lines := u.lines(now)
	if len(lines) == 0 {
		return
	}
	y := prepBandTop(len(lines))
	if top := suiContentY + 4; y > top { // no half line of facts above the band
		cut := y - (y-top)%16
		fillRect(img, 0, cut, suiW, y-cut, suiBlack)
	}
	fillRect(img, 0, y, suiW, len(lines)*prepRowH, updYellow)
	for i, l := range lines {
		drawText(img, 8, y+(i+1)*prepRowH-4, l, updDark)
	}
}
