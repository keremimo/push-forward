// origin.go -- one gate for all routes: a page of another web site cannot
// change anything, and cannot read files. Other port = other site, also on same Push: a hack's page
// asks its own server, server asks push-manager. Hacks and curl send no
// Origin and no Sec-Fetch-Site: they pass.
package main

import (
	"net/http"
	"net/url"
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

// privateReads: files, and the hotspot password. All other GET routes stay open
// to every page.
var privateReads = map[string]bool{"/api/roots": true, "/api/list": true, "/api/download": true, "/api/stats": true}

// ownReads stands in for withCORS on privateReads. May read: no browser, own
// page, and page of a hack on this Push (same host, other port). Others: 403
// before the handler runs.
func ownReads(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("Vary", "Origin")
		// <img> and <script> of a foreign page send no Origin, and to plain http no
		// Sec-Fetch-Site: looks like curl. These two tell the browser to drop the answer.
		h.Set("Cross-Origin-Resource-Policy", "same-site")
		h.Set("X-Content-Type-Options", "nosniff")
		origin := r.Header.Get("Origin")
		if origin == "" && r.Header.Get("Sec-Fetch-Site") == "cross-site" || origin != "" && !sameHost(origin, r.Host) {
			folderFail(w, http.StatusForbidden, "This request comes from another web site.")
			return
		}
		if origin != "" {
			h.Set("Access-Control-Allow-Origin", origin)
			h.Set("Access-Control-Allow-Methods", "GET, OPTIONS")
			h.Set("Access-Control-Allow-Headers", "Content-Type")
		}
		if r.Method == http.MethodOptions {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// sameHost: port does not count. "null" (sandbox, file) has no host.
func sameHost(origin, host string) bool {
	from, err := url.Parse(origin)
	if err != nil || from.Scheme != "http" && from.Scheme != "https" {
		return false
	}
	to, err := url.Parse("http://" + host)
	return err == nil && to.Hostname() != "" && strings.EqualFold(from.Hostname(), to.Hostname())
}

// webHandler: all that sits around the routes.
func webHandler(routes http.Handler) http.Handler {
	routes = refuseCrossSite(routes)
	own, open := withLogging(ownReads(routes)), withCORS(withLogging(routes))
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if privateReads[r.URL.Path] {
			own.ServeHTTP(w, r)
			return
		}
		open.ServeHTTP(w, r)
	})
}
