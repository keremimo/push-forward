#!/bin/bash
# Test that install.sh turns on Push's Plugins category, against a made-up Push. Run: make test-scripts
. "$(dirname "$0")/push_stub.sh"
FLAG="$D/show-plugins"

CASE="no plugins: no empty category"
push 3.23
run scripts/install.sh --yes || fail "exit $?"
[ ! -e "$FLAG" ] || fail "flag is there"
mkdir -p "$R/data/.vst3/notes"
run scripts/install.sh --yes || fail "exit $?"
[ ! -e "$FLAG" ] || fail "flag is there for a folder that is no plugin"

CASE="only another hack: nothing changes"
mkdir -p "$R/data/.vst3/Surge XT.vst3"
run scripts/install.sh --yes --hack push-catalog || fail "exit $?"
[ ! -e "$FLAG" ] || fail "flag is there"

CASE="dry run: nothing changes"
run scripts/install.sh --yes --dry-run || fail "exit $?"
[ ! -e "$FLAG" ] || fail "flag is there"

CASE="a plugin: flag is there before the Push app starts"
run scripts/install.sh --yes || fail "exit $?"
[ -f "$FLAG" ] || fail "no flag"
SET=$(grep -n 'show-plugins' "$LOG" | head -1 | cut -d: -f1)
START=$(grep -nF "$APPLY" "$LOG" | head -1 | cut -d: -f1)
[ -n "$SET" ] && [ -n "$START" ] && [ "$SET" -lt "$START" ] || fail "order: flag in line '$SET', apply in line '$START'"

CASE="again: flag stays as it is"
echo mine >"$FLAG"
run scripts/install.sh --yes || fail "exit $?"
eq flag "$(cat "$FLAG")" mine

CASE="flag cannot be made: the install goes on and says so"
rm -f "$FLAG"
echo "show-plugins" >"$LOG.cut"
run scripts/install.sh --yes || fail "exit $?"
rm -f "$LOG.cut"
has "Plugins category could not be turned on" || fail "text"
has "Installation complete!" || fail "not complete"

end_app
rm -rf "$R"
echo "category_test: ok"
