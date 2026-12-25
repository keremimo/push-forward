#!/usr/bin/env python3
"""slots.py WebView2.h > src/slots.rs: names of all methods in their order, and the numbers of the
interfaces. From Microsoft's SDK (nuget.org, Microsoft.Web.WebView2 1.0.2903.40, build/native/include)."""
import re
import sys

KINDS = """ICoreWebView2 ICoreWebView2Controller ICoreWebView2ControllerOptions ICoreWebView2Environment ICoreWebView2Settings
ICoreWebView2WebResourceRequestedEventArgs ICoreWebView2WebResourceRequest ICoreWebView2WebResourceResponse
ICoreWebView2HttpRequestHeaders ICoreWebView2HttpResponseHeaders ICoreWebView2HttpHeadersCollectionIterator
ICoreWebView2WebMessageReceivedEventArgs ICoreWebView2NavigationStartingEventArgs ICoreWebView2ContentLoadingEventArgs
ICoreWebView2DOMContentLoadedEventArgs ICoreWebView2NavigationCompletedEventArgs ICoreWebView2Deferral""".split()

text = open(sys.argv[1], encoding="utf-8-sig", errors="replace").read()
body = r'MIDL_INTERFACE\("([^"]*)"\)\s*(\w+) : public (\w+)\s*\{\s*public:(.*?)\n    \};'
faces = {}
for number, name, base, methods in re.findall(body, text, re.S):
    faces[name] = (number, base, re.findall(r"HRESULT STDMETHODCALLTYPE (\w+)\(", methods))


def chain(name):
    all = []
    while name in faces:
        all.insert(0, name)
        name = faces[name][1]
    return all


print("//! Made by slots.py from Microsoft's WebView2.h. Do not edit.\n")
print("use crate::com::Names;\n")
for kind in KINDS:
    newest = max((n for n in faces if re.fullmatch(kind + r"_?\d*", n)), key=lambda n: len(chain(n)))
    all = chain(newest)
    const = re.sub(r"(?<=[a-z])(?=[A-Z])", "_", kind.removeprefix("ICoreWebView2") or "View").upper()
    print(f"pub const {const}: Names = Names {{\n    ids: &[")
    for name in all:
        print(f"        0x{faces[name][0].replace('-', '')},")
    print("    ],\n    methods: &[")
    for name in all:
        for method in faces[name][2]:
            print(f'        "{method}",')
    print("    ],\n};")
