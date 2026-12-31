# Namespaces register their commands and topics here. No Live imports.
#
#   command  fn(song, msg) -> dict | None     runs on Live's engine thread
#   topic    fn(song) -> JSON-able value      polled each tick while subscribed

#
# A topic that gives None is not sent. NULL is: the client gets null, once.


class _Null(object):
    pass


NULL = _Null()


class Registry(object):
    def __init__(self):
        self._commands = {}
        self._topics = {}
        self._ticks = []
        self._renewed = set()
        self._again = set()
        self.log = lambda msg: None   # the hub points this at Live's log
        self.undo = lambda song: song.undo()   # a namespace with edits over many ticks has its own
        self.redo = lambda song: song.redo()
        self.undone = lambda song: None        # called behind an Undo or a Redo that a client asked for
        self.busy = lambda: False              # such an edit runs
        self.before = lambda song, ns, cmd, msg, client: None      # called before each command
        self.part = lambda song: False         # what comes next is a step of Undo of its own. False: not now
        self.start = lambda song: None         # called before anything is done with a Set
        self._forgets = []

    def command(self, ns, name, fn):
        self._commands[(ns, name)] = fn

    def topic(self, name, fn, every=1):
        """every: recompute at most once per this many ticks (about 10 per
        second). The hub also waits longer after a slow build, so a big Set
        never costs Live more than a few percent of the tick."""
        self._topics[name] = (fn, max(1, int(every)))

    def renew(self, name):
        """The topic changed because of a command: the hub builds it in this tick or the next."""
        self._renewed.add(name)

    def take_renewed(self, name):
        if name not in self._renewed:
            return False
        self._renewed.discard(name)
        return True

    def send_again(self, names):
        """Built and sent in the next tick, also if it is the same as before."""
        self._renewed.update(names)
        self._again.update(names)

    def take_again(self):
        names, self._again = self._again, set()
        return names

    def on_new_set(self, fn):
        """fn() runs when another Set is open: what was remembered of the old one is of no use."""
        self._forgets.append(fn)

    def new_set(self):
        for fn in self._forgets:
            fn()

    def on_tick(self, fn):
        """fn(song) runs once per Live tick, even with nobody connected."""
        self._ticks.append(fn)

    def tick_fns(self):
        return list(self._ticks)

    def find_command(self, ns, name):
        return self._commands.get((ns, name))

    def has_namespace(self, ns):
        return any(k[0] == ns for k in self._commands)

    def topic_fn(self, name):
        spec = self._topics.get(name)
        return spec[0] if spec else None

    def topic_every(self, name):
        return self._topics[name][1]

    def namespaces(self):
        return sorted(set(k[0] for k in self._commands))

    def topics(self):
        return sorted(self._topics)
