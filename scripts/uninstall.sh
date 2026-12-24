#!/usr/bin/env bash
# scripts/uninstall.sh — remove all push-hack hacks from Push
# Usage: ./scripts/uninstall.sh [options]
#
# Options:
#   --host <hostname>   Push hostname or IP (default: push.local)
#   --user <user>       SSH user (default: ableton)
#   --key  <path>       SSH key path
#   --hack <id>         Remove specific hack only
#   --purge             Also delete push-hack data directory (irreversible!)
#   --yes               Skip confirmation prompt

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
source "${SCRIPT_DIR}/../lib/common.sh"

# ── Defaults ──────────────────────────────────────────────────────────────────
SPECIFIC_HACK=""
PURGE=false
YES=false
DISPLAY_STOP_RC=0       # exit code of push-display's stop

# ── Arg parsing ───────────────────────────────────────────────────────────────
while [[ $# -gt 0 ]]; do
    case "$1" in
        --host)   PUSH_HOST="$2"; shift 2 ;;
        --user)   PUSH_USER="$2"; shift 2 ;;
        --key)    PUSH_SSH_KEY="$2"; shift 2 ;;
        --hack)   SPECIFIC_HACK="$2"; shift 2 ;;
        --purge)  PURGE=true; shift ;;
        --yes)    YES=true; shift ;;
        *) die "Unknown option: $1" ;;
    esac
done

# ── Confirm ───────────────────────────────────────────────────────────────────
confirm() {
    if [[ "${YES}" == true ]]; then
        return 0
    fi
    echo ""
    if [[ "${PURGE}" == true ]]; then
        echo -e "${RED}${BOLD}"
        echo "  ╔════════════════════════════════════════════════════════════════╗"
        echo "  ║                    !!! --purge WARNING !!!                     ║"
        echo "  ║                                                                ║"
        box_line "This will permanently delete ALL ${SLUG} data on Push:"
        echo "  ║  binaries, configs, logs, and any hack-specific files.         ║"
        echo "  ║  This action CANNOT be undone.                                 ║"
        echo "  ║                                                                ║"
        echo "  ║  Kept: your own plugins that Push Manager replaced. They move  ║"
        echo "  ║  to /data/push-hack-replaced-plugins first.                    ║"
        echo "  ╚════════════════════════════════════════════════════════════════╝"
        echo -e "${NC}"
    fi
    read -rp "  Remove ${SLUG} from ${PUSH_HOST}? [y/N] " ans
    [[ "${ans}" =~ ^[Yy]$ ]] || { info "Aborted."; exit 0; }
}

# ── Remove single hack ────────────────────────────────────────────────────────
remove_hack() {
    local hack_id="$1"
    local remote_hack_dir="${PUSH_HACK_REMOTE_DIR}/hacks/${hack_id}"

    info "Removing hack: ${hack_id}"

    # Its stop restarts the Push app, once. Say first that it is us.
    if [[ "${hack_id}" == "push-display" ]]; then
        push_exec_root "sh '${remote_hack_dir}/start-guard' planned" 2>/dev/null || true
    fi

    # Stop + remove service
    remove_service "${hack_id}" "${INIT:-sysvinit}"

    # Guard's folder is root's, ableton can not delete it
    if [[ "${hack_id}" == "push-display" ]]; then
        DISPLAY_STOP_RC="${SERVICE_STOP_RC:-0}"
        push_exec_root "rm -rf '${remote_hack_dir}'" 2>/dev/null || true
    fi

    # Remove hack directory from Push
    push_exec "rm -rf '${remote_hack_dir}'" 2>/dev/null || true
    success "Removed: ${hack_id}"
}

# ── Our lines in push3 ────────────────────────────────────────────────────────
# Before a purge: a second run needs the folder. Lines left are safe: no guard,
# so Push starts without the hook.
check_push3() {
    local state
    state=$(push_exec_root "
        [ -e /etc/init.d/push3 ] && grep -qE '# push-hack: push-display|export LD_PRELOAD.*push_hook' /etc/init.d/push3 || echo clean
    ") || true
    [[ "${state}" == "clean" ]] || die "${NAME}'s lines are still in /etc/init.d/push3. Your Push starts without ${NAME}'s screen. Run PUSH_HOST=${PUSH_HOST} hacks/push-display/deploy.sh --remove, then this script again."
    remove_push3_copies
}

# ── Push Hack's screen in the running Push app ────────────────────────────────
# With it, a system update can freeze the Push. So never "clean" before it is gone.
check_screen_gone() {
    local rest="Do not start an AbletonOS update now. Turn your Push off and on with its power button first. Then run this script again."
    case "$(screen_in_push3)" in
        none) ;;
        hook) die "${NAME}'s files are removed, but its screen still runs in the Push app. ${rest}" ;;
        *) die "${NAME}'s files are removed, but this script cannot check if its screen still runs. ${rest}" ;;
    esac
}

# ── PushHack Remote Script ────────────────────────────────────────────────────
# Removes only the PushHack folder. Other Remote Scripts, and an old
# PushHackBrowser or PushHackArrangement, are left alone.
remove_remote_script() {
    local dir="${USER_DATA}/Music/Ableton/User Library/Remote Scripts/PushHack"
    if push_exec "test -d '${dir}'" 2>/dev/null; then
        push_exec "rm -rf '${dir}'" 2>/dev/null || true
        success "Removed PushHack Remote Script (clear its slot in Live's Preferences)"
    fi
}

# ── Wi-Fi ─────────────────────────────────────────────────────────────────────
# While a plugin window is open, Push Manager has the Wi-Fi's power saving off. This file is left when it
# could not switch it on again (daemon/src/plugins/window/awake.rs). A restart of the Push does it too.
wifi_as_before() {
    push_exec_root "
        F='${PUSH_HACK_REMOTE_DIR}/plugin-window/wifi-power-save'
        W=\$(cat \"\$F\" 2>/dev/null) || exit 0
        case \$W in wlan[0-9]*) iw dev \"\$W\" set power_save on ;; esac
        rm -f \"\$F\"
    " 2>/dev/null || true
}

# ── Live links ────────────────────────────────────────────────────────────────
# Push Manager can put a bundle of ours in front of a plugin. The plugin itself is in .vst3-linked then.
# With --purge its Windows plugins go too: without Wine, which is in push-hack, they do nothing.
take_links_out() {
    local kept name purge=""
    # With --hack, push-hack and the Wine in it stay
    [[ "${PURGE}" != true || -n "${SPECIFIC_HACK}" ]] || purge=1
    if push_exec_root "[ -d '${USER_DATA}/.vst3-linked' ]" 2>/dev/null; then
        info "Putting your plugins back that a live link stands in front of..."
    elif [[ -z "${purge}" ]]; then
        return 0
    fi
    kept=$(push_exec_root "DATA='${USER_DATA}' PURGE='${purge}'
$(cat "${SCRIPT_DIR}/../lib/links-out.sh")") \
        || die "Not all plugins in ${USER_DATA}/.vst3 and ${USER_DATA}/.vst3-linked could be put back or removed. Nothing else was removed. Turn your Push off and on with its power button, then run this script again."
    while IFS= read -r name; do
        case "${name}" in
            "kept "*) warn "${name#kept }: this Windows plugin was changed, so it stays. It does not work without the Wine of ${NAME}." ;;
            "linked "*) warn "${name#linked }: you put another version in its place. It stays. The older one is in ${USER_DATA}/.vst3-linked." ;;
        esac
    done <<< "${kept}"
}

# ── Purge ─────────────────────────────────────────────────────────────────────
# Manage (Plugins page) puts the user's own plugins in plugins/replaced/. Last
# copy, so out of the way before anything is deleted. Root: push-manager runs
# as root, its folders are root's. Stopped first: a plugin job may still write.
save_replaced_plugins() {
    local svc saved
    svc=$(service_name push-manager)
    if [[ "${INIT}" == "systemd" ]]; then
        push_exec_root "systemctl stop ${svc} 2>/dev/null || true"
    else
        push_exec_root "/etc/init.d/${svc} stop >/dev/null 2>&1 || true"
    fi
    saved=$(push_exec_root "
        n=0
        while pidof push-manager >/dev/null 2>&1; do
            n=\$((n + 1))
            [ \$n -le 10 ] || { echo 'push-manager does not stop' >&2; exit 1; }
            sleep 1
        done
        from='${PUSH_HACK_REMOTE_DIR}/plugins/replaced'
        [ -d \"\$from\" ] || exit 0
        list=\$(ls -A \"\$from\") || exit 1
        [ -n \"\$list\" ] || exit 0
        to='${USER_DATA}/push-hack-replaced-plugins'
        free=\$to
        n=2
        while [ -e \"\$free\" ] || [ -L \"\$free\" ]; do
            free=\$to-\$n
            n=\$((n + 1))
        done
        mv \"\$from\" \"\$free\" && echo \"\$free\"
    ") || die "Your own plugins in ${PUSH_HACK_REMOTE_DIR}/plugins/replaced could not be moved. Nothing was deleted. Push Manager is stopped: turn Push off and on to start it again."
    [[ -z "${saved}" ]] || success "Your own plugins that Push Manager replaced are now in ${saved}"
}

# Push Manager gives plugins their maker's own preset files too, for the browser in their window. The list of
# them is in push-hack, so they go before it. Push Manager has stopped: save_replaced_plugins.
take_originals_out() {
    local kept
    kept=$(push_exec_root "DATA='${USER_DATA}'
$(cat "${SCRIPT_DIR}/../lib/originals-out.sh")") \
        || die "Not all preset files that ${NAME} made for plugins could be removed. ${PUSH_HACK_REMOTE_DIR} was not deleted. Run this script again."
    [[ "${kept}" != "kept "* ]] || info "Presets in folders of plugins that you changed: ${kept#kept }. They stay."
}

# ── Entry point ───────────────────────────────────────────────────────────────
main() {
    print_banner
    echo -e "${BOLD}=== ${SLUG} uninstaller ===${NC}"
    echo ""

    check_connection
    check_root_connection

    # Detect init system + user data dir
    INIT=$(detect_init_system)
    [[ "${INIT}" != "systemd" ]] && INIT="sysvinit"
    USER_DATA=$(detect_user_data_dir)
    PUSH_HACK_REMOTE_DIR="${USER_DATA}/push-hack"

    # Check push-hack is installed
    if ! push_exec "test -d '${PUSH_HACK_REMOTE_DIR}'" 2>/dev/null; then
        warn "${SLUG} does not appear to be installed (${PUSH_HACK_REMOTE_DIR} not found)"
        check_push3
        check_screen_gone
        success "Uninstall complete. Push is clean."
        exit 0
    fi

    confirm

    [[ -n "${SPECIFIC_HACK}" && "${SPECIFIC_HACK}" != "push-manager" ]] || take_links_out

    if [[ -n "${SPECIFIC_HACK}" ]]; then
        # Remove specific hack
        remove_hack "${SPECIFIC_HACK}"
        [[ "${SPECIFIC_HACK}" != "push-manager" ]] || { wifi_as_before; remove_remote_script; }
        [[ "${SPECIFIC_HACK}" != "push-display" ]] || check_push3
    else
        [[ "${PURGE}" == true ]] && save_replaced_plugins

        # Remove all push-hack services
        info "Scanning for installed push-hack services..."
        local services
        if [[ "${INIT}" == "systemd" ]]; then
            services=$(push_exec_root "systemctl list-units --type=service --all --no-pager 2>/dev/null | grep push-hack | awk '{print \$1}' | sed 's/\.service//'") || true
        else
            services=$(push_exec_root "ls /etc/init.d/ 2>/dev/null | grep '^push-hack-'") || true
        fi

        if [[ -n "${services}" ]]; then
            while IFS= read -r svc; do
                [[ -z "${svc}" ]] && continue
                local hack_id="${svc#push-hack-}"
                remove_hack "${hack_id}"
            done <<< "${services}"
        else
            warn "No push-hack services found on Push"
        fi

        check_push3
        wifi_as_before
        remove_remote_script

        # Remove top-level dirs (but not UserData content)
        if [[ "${PURGE}" == true ]]; then
            echo ""
            take_originals_out
            warn "Purging ${PUSH_HACK_REMOTE_DIR}..."
            push_exec_root "rm -rf '${PUSH_HACK_REMOTE_DIR:?}'" \
                || die "Not all of ${PUSH_HACK_REMOTE_DIR} could be deleted. Run this script again."
            success "Purged"
        else
            info "Leaving ${PUSH_HACK_REMOTE_DIR} intact (use --purge to delete)"
            info "Removing binaries only..."
            push_exec "find '${PUSH_HACK_REMOTE_DIR}/hacks' -maxdepth 2 -type f -not -name 'hack.json' -delete" 2>/dev/null || true
        fi
    fi

    echo ""
    [[ -n "${SPECIFIC_HACK}" && "${SPECIFIC_HACK}" != "push-display" ]] || check_screen_gone
    [[ "${DISPLAY_STOP_RC}" -eq 0 ]] || die "${NAME} is removed, but the Push app did not restart. Turn your Push off and on with its power button."
    if [[ -n "${SPECIFIC_HACK}" ]]; then
        success "${SPECIFIC_HACK} is removed. The rest of ${NAME} stays."
        echo ""
        return
    fi
    success "Uninstall complete. Push is clean."
    echo ""
    info "Verify: SSH into Push and run: ls /etc/init.d/ | grep '^push-hack-'"
    echo ""
}

main "$@"
