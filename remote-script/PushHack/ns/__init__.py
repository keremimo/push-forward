from . import (arrangement, born, browse, browser, clip, clip_edit, common, debug, device, hold, keep, listen, modes,
               notes, own, play, record, session, track, transport, undo, usage)

ALL = (common, transport, browser, browse, notes, listen, arrangement, debug, track, session, record,
       device, clip, clip_edit, modes, play, hold, keep, undo, own, usage, born)      # born: last, its tick comes after all others


def register_all(registry):
    for mod in ALL:
        mod.register(registry)
