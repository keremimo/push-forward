# banks: a device's parameters on pages with names, 8 on each, from the table that Live has for control surfaces.
#
# The table knows a parameter by its original name, and some knobs depend on the value of another parameter. Live's own
# code decides those. It gets a copy of the parameters, no real ones: it puts listeners on them, and nobody would take
# them off again. The copy also notes what was asked for, so we ask again only when one of those has changed.
#
# Not the table of Push itself (Push2.custom_bank_definitions): it is full of knobs that only Push's script has.
#
# What no bank can ever show comes behind them: the table has 8 of Meld's 129 parameters. Those pages stay as they are
# when a mode changes: a finger can be on one of their knobs, and it would turn another parameter.

import copy
from collections import OrderedDict

from .common import safe

SIZE = 8
MAX_BANKS = 64
MAX_KINDS = 8           # kinds of devices whose pages we keep: they take 10 ms to make
MAIN = -1               # a Max device's bank of the best ones
# Names in the table that only Push's own script has. Seen on a Push: 2 of 8 knobs of Main, none of Warp. All other
# devices of Live are fine. None: no such page
OURS = {"OriginalSimpler": {"Main": ("S Start", "S Length", "S Loop Length", "S Loop Fade", "Filter Freq", "Transpose",
                                     "Detune", "Volume"), "Warp": None}}

_table = None           # (definitions, the key of the parameters in a bank). (): this Live has none


def forget():
    global _table
    _table = None


def _live_table():
    global _table
    if _table is None:
        _table = ()                    # looked for once, also if that fails
        from ableton.v2.control_surface import default_bank_definitions as d
        _table = (d.BANK_DEFINITIONS, d.BANK_PARAMETERS_KEY)
    return _table


class _Copy(object):
    """A parameter as the table's code sees it."""

    def __init__(self, i, original, told, asked):
        self._i, self._told, self._asked = i, told, asked
        self.name, self.original_name = told["name"], original

    def __str__(self):
        self._asked[self._i] = self._told["display"]
        return self._told["display"]

    @property
    def value(self):
        str(self)
        return self._told["v"]

    def add_value_listener(self, fn): pass
    def remove_value_listener(self, fn): pass
    def value_has_listener(self, fn): return False


class _Host(object):
    def __init__(self, parameters):
        self.parameters = parameters


def _behind(shown, total):
    rest = [i for i in range(1, total) if i not in shown]           # 0 is Device On
    return [{"name": "More %d" % (n // SIZE + 1), "params": rest[n:n + SIZE]} for n in range(0, len(rest), SIZE)]


def _places(banks):
    return set(i for b in banks for i in b["params"])


class _Kind(object):
    """The pages of one kind of device."""

    def __init__(self, dev, pages):
        self._pages = pages
        self._names = [safe(lambda: p.original_name, p.name) for p in dev.parameters]
        self._place = {n: i for i, n in reversed(list(enumerate(self._names)))}        # the first of two, as Live
        self._asked, self._now, self._more = {}, None, None
        self._can = set(self._place.get(n) for _, slots in pages for slot in slots for n in self._can_show(slot))

    def _can_show(self, slot):
        """All names that this knob can get, in any mode. Not behind a parameter that this device has not."""
        if not hasattr(slot, "set_parameter_host"):
            return [str(slot)]
        cases = safe(lambda: [c["ResultingName"] for c in slot._conditions
                              if all(x["ConditionName"] in self._place for x in c["ConditionsListName"])], [])
        return cases + [safe(lambda: slot._default_parameter_name, "")]

    def banks(self, params):
        if self._now is None or any(params[i]["display"] != d for i, d in self._asked.items()):
            self._asked = {}
            host = _Host([_Copy(i, n, p, self._asked) for i, (n, p) in enumerate(zip(self._names, params))])
            self._now = [{"name": name, "params": [self._look(slot, host) for slot in slots]} for name, slots in self._pages]
            if self._more is None:
                self._more = _behind(self._can | _places(self._now), len(params))
        return self._now + self._more if any(i is not None for i in _places(self._now)) else None

    def _look(self, slot, host):
        if hasattr(slot, "set_parameter_host"):
            slot.set_parameter_host(host)
        return self._place.get(str(slot))


def _pages_of(kind):
    table = _live_table()
    if not table or kind not in table[0]:
        return None
    pages, ours = copy.deepcopy(table[0][kind]), OURS.get(kind, {})
    return [(str(name), list(ours.get(name) or pages[name][table[1]])[:SIZE])
            for name in pages.keys() if ours.get(name, "") is not None]


class Banks(object):
    def __init__(self):
        self._kinds = OrderedDict()        # (class, number of parameters): _Kind, or None

    def of(self, dev, params):
        """[{name, params: [a place in params, or None]}]. `params` is what own.device says. None: it has no banks."""
        if safe(lambda: dev.can_have_chains, False):
            return None
        if safe(lambda: dev.get_bank_count(), 0) > 0:
            return safe(lambda: _of_max(dev, len(params)))
        this = (dev.class_name, len(params))
        try:
            if this not in self._kinds:
                self._kinds[this] = None
                while len(self._kinds) > MAX_KINDS:
                    self._kinds.popitem(last=False)
                pages = _pages_of(dev.class_name)
                if pages:
                    self._kinds[this] = _Kind(dev, pages)
            self._kinds.move_to_end(this)
            kind = self._kinds[this]
            return kind.banks(params) if kind is not None else None
        except Exception:
            self._kinds[this] = None       # not again and again
            return None


def _of_max(dev, total):
    def bank(i, name):
        places = [int(n) for n in dev.get_bank_parameters(i)][:SIZE]
        return {"name": name, "params": [n if 0 <= n < total else None for n in places]}

    main = bank(MAIN, "Main")
    out = ([main] if any(n is not None for n in main["params"]) else []) + \
        [bank(i, str(dev.get_bank_name(i)) or "Bank %d" % (i + 1)) for i in range(min(MAX_BANKS, int(dev.get_bank_count())))]
    return out + _behind(_places(out), total)
