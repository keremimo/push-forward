package plugins

import (
	_ "embed"
	"encoding/json"
	"slices"
	"sync"
)

// Recipe: one plugin we can install. Each one was tried on a Push.
// How to write one: docs/plugin-recipes.md
type Recipe struct {
	ID       string         `json:"id"`
	Name     string         `json:"name"` // also the folder in PresetRoot
	Kind     string         `json:"kind"`
	Homepage string         `json:"homepage"`
	Package  Package        `json:"package"`
	Presets  []PresetSource `json:"presets"`
}

// Package: the maker's own file, one fixed version.
type Package struct {
	URL      string   `json:"url"`
	Version  string   `json:"version"`
	SHA256   string   `json:"sha256"`
	Size     int64    `json:"size"`
	System   string   `json:"system,omitempty"` // "windows": holds an installer. Bundles are in vst3/, presets in files/ after it ran
	Bundles  []string `json:"bundles"`          // paths inside
	ClassIDs []string `json:"class_ids"`        // one of them must be there
}

// PresetSource: one pack. No URL = inside the package.
type PresetSource struct {
	Name   string `json:"name"`
	From   string `json:"from"` // glob
	URL    string `json:"url"`
	SHA256 string `json:"sha256"`
	Size   int64  `json:"size"`
}

//go:embed recipes.json
var recipesJSON []byte

var recipes = sync.OnceValue(func() []Recipe {
	var rs []Recipe
	if err := json.Unmarshal(recipesJSON, &rs); err != nil {
		panic(err) // built in, tested
	}
	return rs
})

const divaClass = "D39D5B69D6AF42FA1234567844695661" // no recipe, but formats.py reads it

// pluginOf names the plugin of a class. "" = not known.
func pluginOf(classID string) string {
	if classID == divaClass {
		return "Diva"
	}
	for _, r := range recipes() {
		if slices.Contains(r.Package.ClassIDs, classID) {
			return r.Name
		}
	}
	return ""
}

func Recipes() []Recipe { return slices.Clone(recipes()) }
