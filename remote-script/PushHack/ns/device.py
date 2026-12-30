# device: devices on a track (and inside racks), their parameters, the selected
# device, and the basic edits (select, delete, move, rack chains).
#
# A device is named by "track" and "device" (index on the track) or by "path":
# [device, chain, device, ...] to walk into racks. Parameter values are raw
# (between min and max); `display` is Live's text for the value. Parameter 0 is
# "Device On" in Live.

from ..errors import CommandError
from .common import (MAX_DEPTH, bad, chain_of, clamp, device_of, id_of, index_of, known,
                     param_of, parent_of, safe, to_float, to_int, track_around, track_of)

MAX_PARAMS = 128
MAX_PLUGINS = 32   # in one rack: a drum kit can hold 128


def _chains(dev):
    return safe(lambda: list(dev.chains), [])


def summary(i, dev):
    d = {"i": i, "name": safe(lambda: dev.name, ""),
         "class": safe(lambda: dev.class_name, ""),
         "kind": safe(lambda: int(dev.type), 0),
         "active": bool(safe(lambda: dev.is_active, True)),
         "params": len(safe(lambda: list(dev.parameters), [])),
         "chains": len(_chains(dev))}
    if id_of(dev) is not None:
        d["id"] = known("device", dev)
    if safe(lambda: dev.can_have_drum_pads, False):
        d["drum_pads"] = True
    d["collapsed"] = bool(safe(lambda: dev.view.is_collapsed, False))
    return d


def list_(song, msg):
    """Devices on a track, or inside a rack when `path` ends on a rack."""
    track = track_of(song, msg.get("track"))
    path = msg.get("path")
    if path:
        rack = device_of(song, {"track": msg.get("track"), "path": path})
        chains = _chains(rack)
        ci = to_int(msg.get("chain", 0), "bad_device")
        if not 0 <= ci < len(chains):
            raise bad("bad_device")
        devices = list(chains[ci].devices)
    else:
        devices = list(track.devices)
    return {"devices": [summary(i, d) for i, d in enumerate(devices)]}


def param(i, p):
    out = {"i": i, "name": safe(lambda: p.name, ""),
           "v": round(float(p.value), 5), "min": float(p.min), "max": float(p.max),
           "default": safe(lambda: float(p.default_value)),
           "display": safe(lambda: str(p.str_for_value(p.value)), ""),
           "quantized": bool(safe(lambda: p.is_quantized, False)),
           "auto": safe(lambda: int(p.automation_state), 0),
           "enabled": bool(safe(lambda: p.is_enabled, True))}
    if out["quantized"]:
        out["items"] = safe(lambda: [str(x) for x in p.value_items], [])
    return out


def params(song, msg):
    dev = device_of(song, msg)
    off = max(0, to_int(msg.get("offset", 0)))
    n = clamp(to_int(msg.get("count", MAX_PARAMS)), 1, MAX_PARAMS)
    ps = list(dev.parameters)
    return {"name": safe(lambda: dev.name, ""), "total": len(ps),
            "params": [param(off + i, p) for i, p in enumerate(ps[off:off + n])]}


def _told(p, i):
    out = param(i, p)
    if i is None:
        del out["i"]
        out["id"] = known("param", p)
    return out


def _param_named(song, msg):
    """(parameter, its index). By "param_id" the index is None: nobody needs it."""
    if "param_id" in msg:
        return param_of(song, msg), None
    ps = list(device_of(song, msg).parameters)
    i = to_int(msg.get("index"), "bad_param")
    if not 0 <= i < len(ps):
        raise bad("bad_param")
    return ps[i], i


def set_param(song, msg):
    """Set parameter `index` (or the one with the number `param_id`) to `value`
    (raw), or to `norm` (0..1 of its range)."""
    p, i = _param_named(song, msg)
    if not safe(lambda: p.is_enabled, True):
        raise bad("param_disabled")
    lo, hi = float(p.min), float(p.max)
    if "norm" in msg:
        v = lo + clamp(to_float(msg["norm"]), 0.0, 1.0) * (hi - lo)
    elif "value" in msg:
        v = clamp(to_float(msg["value"]), lo, hi)
    else:
        raise bad("bad_arg")
    if safe(lambda: p.is_quantized, False):
        v = float(round(v))
    p.value = v
    return _told(p, i)


def reset_param(song, msg):
    """Back to the start value. Live has none for a list of choices."""
    p, i = _param_named(song, msg)
    if not safe(lambda: p.is_enabled, True):
        raise bad("param_disabled")
    v = safe(lambda: float(p.default_value))
    if v is None:
        raise CommandError("refused", {"name": "default"})
    p.value = v
    return _told(p, i)


def set_active(song, msg):
    """Turn a device on or off (its "Device On" parameter)."""
    dev = device_of(song, msg)
    ps = list(dev.parameters)
    if not ps:
        raise bad("bad_param")
    ps[0].value = 1.0 if msg.get("on", True) else 0.0


def select(song, msg):
    dev = device_of(song, msg)
    by_id = "device_id" in msg and "track" not in msg
    song.view.selected_track = track_around(song, dev) if by_id else track_of(song, msg.get("track"))
    song.view.select_device(dev)


def _path_to(track, dev):
    """The "path" of a device: up from it through chains and racks to its track.
    None if it cannot be named, for example on a return chain of a rack."""
    path = []
    for _ in range(MAX_DEPTH):
        i = index_of(safe(lambda: list(track.devices), []), dev)
        if i >= 0:
            return [i] + path
        chain = safe(lambda: dev.canonical_parent)
        rack = safe(lambda: chain.canonical_parent)
        if chain is None or rack is None:
            return None
        i = index_of(safe(lambda: list(chain.devices), []), dev)
        c = index_of(_chains(rack), chain)
        if i < 0 or c < 0:
            return None
        path = [c, i] + path
        dev = rack
    return None


def selected(song, msg=None):
    """Which device is selected in Live: track reference and device index. Inside
    a rack the index is -1, and "path" names it."""
    from .track import ref_of
    track = song.view.selected_track
    dev = safe(lambda: track.view.selected_device)
    if dev is None:
        return {"track": ref_of(song, track), "device": -1}
    out = {"track": ref_of(song, track),
           "device": index_of(list(track.devices), dev),
           "name": safe(lambda: dev.name, "")}
    path = _path_to(track, dev) if out["device"] < 0 else None
    if path is not None:
        out["path"] = path
    return out


def _plugins_in(dev, path, out):
    if len(out) >= MAX_PLUGINS or (path and len(path) > 2 * MAX_DEPTH):
        return
    if safe(lambda: dev.class_name) == "PluginDevice":
        name = safe(lambda: dev.name, "")
        # `name` can be the user's own word for it, this one is the plugin's
        out.append({"path": path, "name": name,
                    "plugin": safe(lambda: str(dev.class_display_name)) or name})
        return
    for c, chain in enumerate(_chains(dev)):
        for i, d in enumerate(safe(lambda: list(chain.devices), [])):
            _plugins_in(d, path + [c, i] if path else None, out)


def plugins(song, msg=None):
    """The plugins of the selection: the selected device, or all in a selected rack."""
    from .track import ref_of
    track = song.view.selected_track
    dev = safe(lambda: track.view.selected_device)
    out = []
    if dev is not None:
        _plugins_in(dev, _path_to(track, dev), out)
    return {"track": ref_of(song, track),
            "name": safe(lambda: dev.name, "") if dev is not None else "",
            "plugins": out}


def selected_with_params(song):
    """The selected device with its parameters: what Push shows under the knobs."""
    sel = selected(song)
    if sel["device"] < 0:
        return sel
    track = track_of(song, sel["track"])
    dev = list(track.devices)[sel["device"]]
    sel["params"] = [param(i, p) for i, p in enumerate(list(dev.parameters)[:MAX_PARAMS])]
    return sel


def delete(song, msg):
    """Delete a device from a track, or from inside a rack (path), or by device_id."""
    if "device_id" in msg:
        dev = device_of(song, msg)
        holder = parent_of(dev)
        holder.delete_device(index_of(list(holder.devices), dev))
        return
    path = msg.get("path")
    if path and len(path) > 1:
        parent_path = path[:-1]
        if len(parent_path) % 2 == 0:  # [dev, chain]: the chain holds the device
            rack = device_of(song, {"track": msg.get("track"), "path": parent_path[:-1]})
            chain = _chains(rack)[to_int(parent_path[-1], "bad_device")]
            chain.delete_device(to_int(path[-1], "bad_device"))
            return
        raise bad("bad_device")
    track = track_of(song, msg.get("track"))
    i = to_int(msg.get("device") if not path else path[0], "bad_device")
    if not 0 <= i < len(list(track.devices)):
        raise bad("bad_device")
    track.delete_device(i)


def move(song, msg):
    """Move a device to another place on the same track (or another track).
    {device_id, by: -1 | 1}: one place, also in a rack."""
    dev = device_of(song, msg)
    if "by" in msg:
        return _move_by(song, dev, to_int(msg["by"]))
    dest = track_of(song, msg.get("to_track", msg.get("track")))
    pos = to_int(msg.get("to_index"), "bad_device")
    if not 0 <= pos <= len(list(dest.devices)):
        raise bad("bad_device")
    song.move_device(dev, dest, pos)


def _move_by(song, dev, by):
    if by not in (-1, 1):
        raise bad("bad_arg")
    holder = parent_of(dev)
    beside = list(holder.devices)
    i = index_of(beside, dev)
    if 0 <= i + by < len(beside):
        try:
            # the place counts with the device still there: 2 is behind the next one
            song.move_device(dev, holder, i + by + (1 if by > 0 else 0))
        except RuntimeError:       # an effect does not go before the instrument
            raise CommandError("refused", {"name": "by"})
    return {"index": index_of(list(holder.devices), dev)}


def chains(song, msg):
    dev = device_of(song, msg)
    return {"chains": [{"i": i, "name": safe(lambda: c.name, ""), "mute": bool(safe(lambda: c.mute, False)),
                        "solo": bool(safe(lambda: c.solo, False)),
                        "color": safe(lambda: int(c.color), 0),
                        "devices": len(safe(lambda: list(c.devices), []))}
                       for i, c in enumerate(_chains(dev))]}


def _chain_named(song, msg):
    if "chain_id" in msg:
        return chain_of(song, msg)
    cs = _chains(device_of(song, msg))
    i = to_int(msg.get("chain"), "bad_device")
    if not 0 <= i < len(cs):
        raise bad("bad_device")
    return cs[i]


def set_chain(song, msg):
    """Any of: mute, solo, name, volume, pan (raw values of the chain's mixer)."""
    c = _chain_named(song, msg)
    mix = {k: (getattr(c.mixer_device, p), to_float(msg[k]))
           for k, p in (("volume", "volume"), ("pan", "panning")) if k in msg}
    done = []
    for key in ("mute", "solo"):
        if key in msg:
            setattr(c, key, bool(msg[key]))
            done.append(key)
    if "name" in msg:
        c.name = str(msg["name"])[:64]
        done.append("name")
    for key, (p, v) in mix.items():
        p.value = clamp(v, float(p.min), float(p.max))
        done.append(key)
    if not done:
        raise bad("no_changes")
    return {"changed": done}


def register(reg):
    reg.command("device", "list", list_)
    reg.command("device", "params", params)
    reg.command("device", "set_param", set_param)
    reg.command("device", "reset_param", reset_param)
    reg.command("device", "set_active", set_active)
    reg.command("device", "select", select)
    reg.command("device", "selected", selected)
    reg.command("device", "plugins", plugins)
    reg.command("device", "delete", delete)
    reg.command("device", "move", move)
    reg.command("device", "chains", chains)
    reg.command("device", "set_chain", set_chain)
    reg.topic("device", selected_with_params, every=2)
