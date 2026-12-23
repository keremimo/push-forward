package main

import "testing"

func TestPickVerb(t *testing.T) {
	for _, c := range []struct {
		repair, suspend, resume bool
		want                    string
		bad                     bool
	}{
		{want: ""},
		{repair: true, want: "repair"},
		{suspend: true, want: "suspend"},
		{resume: true, want: "resume"},
		{suspend: true, resume: true, bad: true},
		{repair: true, suspend: true, resume: true, bad: true},
	} {
		got, err := pickVerb(c.repair, c.suspend, c.resume)
		if got != c.want || (err != nil) != c.bad {
			t.Errorf("pickVerb(%v, %v, %v) = %q, %v", c.repair, c.suspend, c.resume, got, err)
		}
	}
}
