from . import (arrangement, browser, clip, debug, device, listen, modes, notes,
               play, session, track, transport)

ALL = (transport, browser, notes, listen, arrangement, debug, track, session,
       device, clip, modes, play)


def register_all(registry):
    for mod in ALL:
        mod.register(registry)
