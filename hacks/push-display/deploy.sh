#!/usr/bin/env bash
# hacks/push-display/deploy.sh
# Deploy push_hook.so and add the start-guard line to /etc/init.d/push3.
#
# Usage:
#   ./deploy.sh           — build + deploy + restart Push3
#   ./deploy.sh --remove  — remove hook + restart Push3 cleanly
#   ./deploy.sh --no-build — skip build step
#
# WARNING: restarts Push3 (and therefore Live). Takes ~5s.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
source "${REPO_ROOT}/lib/common.sh"

PUSH_HACK_REMOTE_DIR="/data/push-hack"
REMOTE_DIR="${PUSH_HACK_REMOTE_DIR}/hacks/push-display"
HOOK_SO="${SCRIPT_DIR}/push_hook.so"
REMOTE_SO="${REMOTE_DIR}/push_hook.so"
SERVICE="/etc/init.d/$(service_name push-display)"

# Its actions change /etc/init.d/push3 and restart Push3. Also for --remove:
# the service on the Push can be missing or old.
copy_service() {
    local script
    script=$(render_initd_template "${SCRIPT_DIR}/service.initd" push-display "")
    push_copy_root "${script}" "${SERVICE}"
    push_exec_root "chmod 755 '${SERVICE}'"
    rm -f "${script}"
}

REMOVE=false
NO_BUILD=false

for arg in "$@"; do
    case "$arg" in
        --remove)   REMOVE=true ;;
        --no-build) NO_BUILD=true ;;
    esac
done

layout_number >/dev/null # stops if it is not good
check_host_key

# ── Remove mode ──────────────────────────────────────────────────────────────
if [[ "${REMOVE}" == true ]]; then
    info "Removing push-display hook..."
    copy_service
    # Else the next boot adds the line again
    remove_boot_links "$(service_name push-display)"
    push_exec_root "${SERVICE} stop" || die "The hook could not be removed, or Push3 did not restart: see above. If Live does not run, turn your Push off and on with its power button."
    remove_push3_copies
    success "Hook removed"
    exit 0
fi

# ── Build ─────────────────────────────────────────────────────────────────────
if [[ "${NO_BUILD}" == false ]]; then
    info "Building push_hook.so via Docker (linux/amd64)..."
    make -C "${SCRIPT_DIR}"
fi

[[ -f "${HOOK_SO}" ]] || die "push_hook.so not found — run make first"

# ── Deploy .so ────────────────────────────────────────────────────────────────
info "Deploying push_hook.so..."
push_exec_root "mkdir -p '${REMOTE_DIR}'"
drop_update_record push-display
push_replace_root "${HOOK_SO}" "${REMOTE_SO}" 755
push_guard_files "${SCRIPT_DIR}" "${REMOTE_DIR}"
copy_service
add_boot_links "$(service_name push-display)"
success "Deployed: ${REMOTE_SO}"

# ── Patch /etc/init.d/push3 ──────────────────────────────────────────────────
info "Patching /etc/init.d/push3..."
push_exec_root "${SERVICE} patch" || die "The start-guard line is not in /etc/init.d/push3, see above. Push3 was not restarted."

# ── Restart Push3 ────────────────────────────────────────────────────────────

echo ""
warn "About to restart Push3 (Live will restart, takes ~5s)."
read -r -p "Continue? [y/N] " confirm
[[ "${confirm}" == [yY] ]] || { info "Aborted — hook deployed but Push3 not restarted yet."; exit 0; }

info "Restarting Push3..."
push_exec_root "${SERVICE} apply" || die "Push3 did not restart, see above. Turn your Push off and on with its power button."
sleep 5

# ── Verify ───────────────────────────────────────────────────────────────────
info "Checking log..."
push_exec_root "tail -20 /data/push-hack/logs/push-hook.log 2>/dev/null || echo '(log empty — hook may not have loaded)'"

success "Done. Watch log with:"
echo "  ssh root@push.local 'tail -f /data/push-hack/logs/push-hook.log'"
