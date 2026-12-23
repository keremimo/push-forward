"""Python called Push3, hook in LD_PRELOAD. Argument: flag = script must run. writable (folder of logging), none (no flag) = it must not."""
import sys, threading, time, types
import logging

assert open("/proc/self/comm").read() == "Push3\n"
assert logging.__file__.endswith("/cpython/Lib/logging/__init__.py"), logging.__file__


class BrowserComponent:
    def __init__(self):
        self._faceless = True


module = types.ModuleType("Push2.browser_component")
module.BrowserComponent = BrowserComponent
sys.modules["Push2.browser_component"] = module
time.sleep(1.2)
o = BrowserComponent()
time.sleep(0.5)  # emulated on a Mac
flag = sys.argv[1] == "flag"
log = open("/data/push-hack/logs/push-hook.log").read()
assert o._faceless is not flag
assert threading.active_count() == 1 + flag
for line in "waiting for Push's browser", "Plugins category on":
    assert log.count("browser: " + line + "\n") == flag, log
assert ("logging is writable" in log) == (sys.argv[1] == "writable"), log
print("ok: real Python,", sys.argv[1])
