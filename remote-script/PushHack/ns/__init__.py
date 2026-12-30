from . import (arrangement, browse, browser, clip, clip_edit, debug, device, keep, listen, modes,
               notes, own, play, record, session, track, transport, undo)

ALL = (transport, browser, browse, notes, listen, arrangement, debug, track, session, record,
       device, clip, clip_edit, modes, play, keep, undo, own)


def register_all(registry):
    for mod in ALL:
        mod.register(registry)
