class CommandError(Exception):
    """A command failed with a protocol error code (not a crash)."""

    def __init__(self, code, data=None):
        Exception.__init__(self, code)
        self.code = code
        self.data = data   # optional detail sent with the error (e.g. valid names)


class Later(Exception):
    """Not in this tick. The hub asks again in the next one, and the client's other commands wait behind it.
    go(song) goes on in place of the command. None: the command starts anew."""

    def __init__(self, go=None):
        Exception.__init__(self, "later")
        self.go = go
