// origin.go -- one gate for all routes: a page of another web site cannot
// change anything. Other port = other site, also on same Push: a hack's page
// asks its own server, server asks push-manager. Hacks and curl send no
// Origin and no Sec-Fetch-Site: they pass.
package main

import (
	"net/http"
	"strings"
)

// getActs: routes that act on GET too. Handlers take any method, old hacks
// may use GET, so handlers stay. New route that acts: ask for POST instead.
var getActs = map[string]bool{
	"/api/delete":          true,
	"/api/unmount":         true,
	"/api/live/play":       true,
	"/api/live/stop":       true,
	"/api/surface/session": true, // new session throws out the app's own
}

// refuseCrossSite answers 403 before the handler runs. Every method but GET,
// HEAD and OPTIONS is checked, so new routes are covered.
func refuseCrossSite(next http.Handler) http.Handler {
	var p http.CrossOriginProtection
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if p.Check(r) != nil || browserGetActs(r) {
			folderFail(w, http.StatusForbidden, "This request comes from another web site.")
			return
		}
		next.ServeHTTP(w, r)
	})
}

// browserGetActs: <img src=".../api/unmount?..."> on any page sends no Origin,
// and no Sec-Fetch-Site to plain http. Looks like curl, but every browser says
// Mozilla/. Own page uses POST and DELETE here, so no browser GET is good.
func browserGetActs(r *http.Request) bool {
	return (r.Method == http.MethodGet || r.Method == http.MethodHead) && getActs[r.URL.Path] &&
		strings.HasPrefix(r.UserAgent(), "Mozilla/")
}

// webHandler: all that sits around the routes.
func webHandler(routes http.Handler) http.Handler {
	return withCORS(withLogging(refuseCrossSite(routes)))
}
