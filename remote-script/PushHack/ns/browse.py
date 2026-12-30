# browse: Live's browser one folder at a time, and preview. Loading is in load.
#
# An item has a number of ours. It is valid until so many folders were opened after it.

from collections import OrderedDict

from .browser import live_browser
from .common import bad, safe, to_int
from .load import kind_of, load_on

ROOTS = ("sounds", "drums", "instruments", "audio_effects", "midi_effects", "max_for_live", "plugins", "clips",
         "samples", "packs", "user_library", "user_folders", "current_project", "colors")
PAGE = 100
MAX_OPEN = 512


class Browse(object):
    def __init__(self, get_browser=live_browser):
        self._browser = get_browser
        self._pages = OrderedDict()   # the number of the first item on a page -> its items
        self._next = 1
        self._presets = set()         # the devices with presets below them
        self._last = (-1, [])         # the folder that was opened last, and all in it: "Samples" takes 30 ms

    def _item(self, msg):
        n = to_int(msg.get("item"))
        for first, items in self._pages.items():
            if first <= n < first + len(items):
                return items[n - first]
        raise bad("gone")

    def _opens(self, item):
        """Most devices have presets below them. A look costs 0.7 ms, so once for each that has some."""
        if item.is_folder or not item.is_loadable:
            return True
        if not item.is_device:
            return False
        uri = item.uri
        if uri not in self._presets and safe(lambda: next(iter(item.iter_children), None)) is not None:
            self._presets.add(uri)
        return uri in self._presets

    def _roots(self):
        """[(key, item)]: the names are in Live's language, the keys are not."""
        b, out = self._browser(), []
        for key in ROOTS:
            r = safe(lambda: getattr(b, key))
            if r is not None:
                out += [(key, x) for x in ([r] if hasattr(r, "children") else safe(lambda: list(r), []))]
        return out

    def _told(self, n, x, key):
        out = {"item": n, "name": x.name, "folder": self._opens(x), "loadable": bool(x.is_loadable),
               "device": bool(x.is_device)}
        kind = None if key else kind_of(x)
        out.update({"key": key} if key else {"kind": kind} if kind else {})
        return out

    def open(self, song, msg):
        """{item, offset, count}. No item: the roots."""
        folder = msg.get("item")
        item = None if folder is None else self._item(msg)
        offset, count = to_int(msg.get("offset", 0)), to_int(msg.get("count", PAGE))
        if offset < 0 or count < 1:
            raise bad("bad_arg")
        if not offset or self._last[0] != folder:
            self._last = folder, self._roots() if item is None else [(None, x) for x in item.children]
        inside = self._last[1]
        page = inside[offset:offset + min(count, PAGE)]
        first = self._next
        self._next += max(1, len(page))
        self._pages[first] = [x for _, x in page]
        if len(self._pages) > MAX_OPEN:
            self._pages.popitem(last=False)
        return {"item": folder, "name": "" if item is None else item.name, "total": len(inside),
                "items": [self._told(first + i, x, key) for i, (key, x) in enumerate(page)]}

    def preview(self, song, msg):
        item = self._item(msg)
        self._browser().preview_item(item)

    def preview_stop(self, song, msg):
        self._browser().stop_preview()

    def load_on(self, song, msg):
        """{item, track} and where on it: see load."""
        return load_on(song, self._browser(), self._item(msg), msg)


def register(reg):
    b = Browse()
    reg.command("browser", "open", b.open)
    reg.command("browser", "preview", b.preview)
    reg.command("browser", "preview_stop", b.preview_stop)
    reg.command("browser", "load_on", b.load_on)
