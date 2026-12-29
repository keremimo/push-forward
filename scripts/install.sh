#!/usr/bin/env bash
# scripts/install.sh — deploy push-hack hacks to Push via SSH
# Usage: ./scripts/install.sh [options]
#
# Options:
#   --host <hostname>     Push hostname or IP (default: push.local)
#   --user <user>         SSH user (default: ableton)
#   --key  <path>         SSH key path
#   --hack <id>           Deploy specific hack only (default: all enabled)
#   --build               Build from source (default: deploy pre-built binaries)
#   --bench               Allow a bench build (version ends in -bench). For tests only:
#                         everybody has the key of its updates
#   --repair              After a system update: bring back Push Hack's startup part.
#                         Copies no programs, deletes nothing
#   --dry-run             Print actions without executing
#   --yes                 Skip disclaimer and SSH wizard (for scripted use)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
unset CATALOG_URL # only the one in brand.env counts
source "${SCRIPT_DIR}/../lib/common.sh"

# ── Defaults ──────────────────────────────────────────────────────────────────
SPECIFIC_HACK=""
NO_BUILD=true
BENCH=false
REPAIR=false
REPAIR_OPEN=false       # repair changed something and is not done
HACKS_NOTE=""           # repair: why the hacks are not on
DRY_RUN=false
YES=false
APPLY_DISPLAY=false     # push-display installed: main does "apply" last

# ── Arg parsing ───────────────────────────────────────────────────────────────
while [[ $# -gt 0 ]]; do
    case "$1" in
        --host)      PUSH_HOST="$2"; shift 2 ;;
        --user)      PUSH_USER="$2"; shift 2 ;;
        --key)       PUSH_SSH_KEY="$2"; shift 2 ;;
        --hack)      SPECIFIC_HACK="$2"; shift 2 ;;
        --build)     NO_BUILD=false; shift ;;
        --bench)     BENCH=true; shift ;;
        --repair)    REPAIR=true; shift ;;
        --dry-run)   DRY_RUN=true; shift ;;
        --yes)       YES=true; shift ;;
        *) die "Unknown option: $1" ;;
    esac
done

if [[ "${REPAIR}" == true ]] && [[ -n "${SPECIFIC_HACK}" || "${NO_BUILD}" == false ]]; then
    die "--repair does not go together with --hack or --build."
fi

# It goes into push-catalog's hack.json. Without it the Catalog has no list.
if [[ "${REPAIR}" == false && -z "${CATALOG_URL:-}" && ( -z "${SPECIFIC_HACK}" || "${SPECIFIC_HACK}" == "push-catalog" ) ]]; then
    die "No catalog address: CATALOG_URL in brand.env is empty. Nothing was changed."
fi

layout_number >/dev/null # stops if it is not good

# Which file goes on the Push: the one in the hack's folder. A Makefile copies it there from
# build/, which git ignores, so that one can be old, or a bench build. With --build: the
# newer one, make has just written it.
hack_binary() { # <hack folder> <name of the program>
    local file="$1/$2" built="$1/build/$2"
    if [[ -f "${built}" ]] && [[ ! -f "${file}" || ( "${NO_BUILD}" == false && "${built}" -nt "${file}" ) ]]; then
        file="${built}"
    fi
    [[ ! -f "${file}" ]] || echo "${file}"
}

# The program is for the Push, so it cannot run here and say its version: look into it.
stop_on_bench() {
    local dir name file
    local hint="It is for tests only. Nothing was changed. To install it all the same, add --bench."
    if [[ "${NO_BUILD}" == false ]]; then
        [[ "${PUSH_HACK_VERSION:-$(cat "${REPO_ROOT}/VERSION")}" != *-bench ]] || die "This is a bench build. ${hint}"
        return 0
    fi
    for dir in "${REPO_ROOT}"/hacks/${SPECIFIC_HACK:-*}; do # no quotes: * must work
        [[ -f "${dir}/hack.json" ]] || continue
        name=$(hack_json_field "${dir}/hack.json" "binary")
        file=$(hack_binary "${dir}" "${name:-none}")
        [[ -n "${file}" ]] || continue
        if LC_ALL=C grep -qaE '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)*-bench' "${file}"; then
            die "${file#"${REPO_ROOT}/"} is a bench build. ${hint}"
        fi
    done
}
[[ "${REPAIR}" == true || "${BENCH}" == true ]] || stop_on_bench

maybe() {
    if [[ "${DRY_RUN}" == true ]]; then
        echo -e "${YELLOW}[dry-run]${NC} $*"
    else
        "$@"
    fi
}

# ── Disclaimer ────────────────────────────────────────────────────────────────
check_disclaimer() {
    [[ "${YES}" == true ]] && return 0
    echo -e "${RED}${BOLD}"
    echo "  ╔════════════════════════════════════════════════════════════════╗"
    echo "  ║                                                                ║"
    echo "  ║                        !!! WARNING !!!                         ║"
    echo "  ║                                                                ║"
    box_line "${NAME} is an UNOFFICIAL, UNSUPPORTED project."
    echo "  ║  Ableton, Live and Push are trademarks of Ableton AG. This     ║"
    echo "  ║  project is not made, supported or approved by Ableton.        ║"
    echo "  ║                                                                ║"
    echo "  ║  Installing this software modifies your Push 3 device.         ║"
    echo "  ║  You assume ALL risk. The authors accept NO liability for      ║"
    echo "  ║  any damage, data loss, or voided warranty that may result.    ║"
    echo "  ║                                                                ║"
    echo "  ║  Proceed only if you understand and accept these risks.        ║"
    echo "  ╚════════════════════════════════════════════════════════════════╝"
    echo -e "${NC}"
    echo -n "  Type \"Yes\" to accept and continue: "
    read -r response </dev/tty
    if [[ "${response}" != "Yes" ]]; then
        echo ""
        echo "  Installation aborted."
        echo ""
        exit 1
    fi
    echo ""
}

# ── SSH wizard ────────────────────────────────────────────────────────────────
ssh_wizard() {
    echo -e "${BOLD}── SSH Key Setup ──────────────────────────────────────────────────${NC}"
    echo ""
    echo "  ${SLUG} connects to Push 3 over SSH. Let's set that up."
    echo ""

    # Step 1: locate or generate key
    if [[ -f "${HOME}/.ssh/id_rsa.pub" ]]; then
        info "Found existing SSH key: ~/.ssh/id_rsa.pub"
    else
        info "No SSH key found — generating one now..."
        ssh-keygen -t rsa -N "" -f "${HOME}/.ssh/id_rsa"
        success "Key generated: ~/.ssh/id_rsa.pub"
    fi

    # Step 2: show key + copy to clipboard
    echo ""
    info "Your public key:"
    echo ""
    cat "${HOME}/.ssh/id_rsa.pub"
    echo ""
    if command -v pbcopy &>/dev/null; then
        pbcopy < "${HOME}/.ssh/id_rsa.pub"
        success "Public key copied to clipboard"
    fi

    # Step 3: guide user to Push web UI
    echo ""
    echo -e "  ${BOLD}Add this key to Push 3:${NC}"
    echo ""
    echo -e "  1. Open your browser and go to:  ${CYAN}http://push.local/ssh${NC}"
    echo "  2. Paste your public key and save."
    echo ""
    echo -n "  Press ENTER once the key has been added to Push... "
    read -r _ </dev/tty
    echo ""

    # Step 4: ensure ~/.ssh/config has push*.local entry
    local ssh_config="${HOME}/.ssh/config"
    local host_entry="Host push*.local
  AddKeysToAgent yes
  UseKeychain yes"

    if [[ -f "${ssh_config}" ]] && grep -q "Host push\*\.local" "${ssh_config}" 2>/dev/null; then
        info "SSH config already has push*.local entry"
    else
        touch "${ssh_config}"
        printf "\n%s\n" "${host_entry}" >> "${ssh_config}"
        chmod 600 "${ssh_config}"
        success "Added push*.local entry to ~/.ssh/config"
    fi

    echo ""
    success "SSH setup complete — retrying connection..."
    echo ""
}

# ── Build hack ────────────────────────────────────────────────────────────────
build_hack() {
    local hack_id="$1"
    local hack_dir="${REPO_ROOT}/hacks/${hack_id}"

    if [[ ! -f "${hack_dir}/Makefile" ]]; then
        warn "No Makefile found for hack '${hack_id}', skipping build"
        return 0
    fi

    info "Building ${hack_id}..."
    if ! make -C "${hack_dir}" 2>&1; then
        die "Build failed for hack '${hack_id}'"
    fi
    success "Built ${hack_id}"
}

# ── Deploy hack ───────────────────────────────────────────────────────────────
deploy_hack() {
    local hack_id="$1"
    local hack_dir="${REPO_ROOT}/hacks/${hack_id}"
    local hack_json="${hack_dir}/hack.json"
    local remote_hack_dir="${PUSH_HACK_REMOTE_DIR}/hacks/${hack_id}"
    local log_dir="${PUSH_HACK_REMOTE_DIR}/logs"

    # Validate hack dir
    [[ -d "${hack_dir}" ]] || die "Hack directory not found: ${hack_dir}"
    [[ -f "${hack_json}" ]] || die "hack.json not found: ${hack_json}"

    # Check enabled
    local enabled
    enabled=$(hack_json_field "${hack_json}" "enabled")
    if [[ "${enabled}" == "false" ]]; then
        warn "Hack '${hack_id}' is disabled in hack.json, skipping"
        return 0
    fi

    # Get metadata
    local port
    port=$(hack_json_field "${hack_json}" "port")
    local binary_name
    binary_name=$(hack_json_field "${hack_json}" "binary")

    local port_display=""
    [[ -n "${port}" && "${port}" != "0" && "${port}" != "null" ]] && port_display=" (port ${port})"
    info "Deploying hack: ${hack_id}${port_display}"

    # Find binary (skipped when binary field is empty — e.g. udev-only hacks)
    local binary_path=""
    if [[ -n "${binary_name}" ]]; then
        binary_path=$(hack_binary "${hack_dir}" "${binary_name}")
        if [[ -z "${binary_path}" ]]; then
            die "Binary '${binary_name}' not found in ${hack_dir}. Run make first."
        fi
    fi

    # Create remote directories
    maybe push_exec "mkdir -p '${remote_hack_dir}' '${log_dir}'"

    # Ensure the hack dir is owned by the on-device runtime user. A prior
    # root-owned `.so` copy (via push_copy_root) or a standalone deploy.sh run
    # can leave the dir as root:root; the mkdir above is then a no-op and the
    # non-root hack.json copy below fails with "Permission denied". Normalise
    # ownership as root. Hardcoded to "ableton" — the device's fixed runtime
    # user — rather than ${PUSH_USER}: PUSH_USER is whichever SSH login was
    # used to reach the device (e.g. "root" via --user for a first-boot
    # bootstrap) and must never leak into the *owner* the deployed files end
    # up with, or push-display's hook (running as ableton) loses write access
    # to its own hack dir.
    maybe push_exec_root "chown 'ableton:users' '${remote_hack_dir}'"

    # Stop service first so running binary isn't locked during copy.
    # Not push-display: its stop restarts Live, and its files are replaced with mv.
    local svc_name
    svc_name=$(service_name "${hack_id}")
    if [[ "${INIT}" == "systemd" ]]; then
        maybe push_exec_root "systemctl stop '${svc_name}'" 2>/dev/null || true
    elif [[ "${hack_id}" != "push-display" ]]; then
        maybe push_exec_root "/etc/init.d/${svc_name} stop" 2>/dev/null || true
    fi

    # Copy binary (skipped when not applicable)
    # Use root SCP for .so files — they are owned by root on the target
    if [[ -n "${binary_path}" ]]; then
        info "  Copying binary..."
        if [[ "${binary_name}" == *.so ]]; then
            maybe push_replace_root "${binary_path}" "${remote_hack_dir}/${binary_name}" 755
        else
            maybe push_copy "${binary_path}" "${remote_hack_dir}/${binary_name}"
            maybe push_exec_root "chmod +x '${remote_hack_dir}/${binary_name}'"
        fi
    fi

    if [[ "${hack_id}" == "push-display" ]]; then
        info "  Copying start guard..."
        maybe push_guard_files "${hack_dir}" "${remote_hack_dir}"
    fi

    # Copy extra files (e.g. udev .rules files)
    for extra_file in "${hack_dir}"/*.rules; do
        [[ -f "${extra_file}" ]] || continue
        info "  Copying $(basename "${extra_file}")..."
        maybe push_copy "${extra_file}" "${remote_hack_dir}/$(basename "${extra_file}")"
    done

    # Copy remote-script payload dir (e.g. an Ableton Live MIDI Remote Script).
    # The hack's service.initd is responsible for installing it into Live's
    # User Library on start. push_copy uses scp -r, so directories work.
    if [[ -d "${hack_dir}/remote-script" ]]; then
        info "  Copying remote-script payload..."
        # Remove the remote dir first — scp -r into an existing dir nests the
        # source as <dst>/remote-script/remote-script and leaves stale top-level
        # files behind on re-deploy.
        maybe push_exec "rm -rf '${remote_hack_dir}/remote-script'"
        maybe push_copy "${hack_dir}/remote-script" "${remote_hack_dir}/remote-script"
    fi

    # Copy hack.json (with resolved paths)
    info "  Copying config..."
    local tmp_json tmp_json2
    tmp_json=$(mktemp)
    tmp_json2=$(mktemp)
    # Inject resolved remote paths after the opening brace (hack.json always
    # starts with a bare "{" on its own line) — no python/jq needed.
    {
        head -n 1 "${hack_json}"
        printf '  "_push_hack_dir": "%s",\n' "${PUSH_HACK_REMOTE_DIR}"
        printf '  "_hack_dir": "%s",\n' "${remote_hack_dir}"
        tail -n +2 "${hack_json}"
    } > "${tmp_json}"
    # Resolve placeholders: ${USER_DATA} -> detected user data dir,
    # ${CATALOG_URL} -> brand.env
    sed -e "s|\${USER_DATA}|${PUSH_HACK_REMOTE_DIR%/push-hack}|g" \
        -e "s|\${CATALOG_URL}|$(sed 's/[&|]/\\&/g' <<<"${CATALOG_URL}")|g" \
        "${tmp_json}" > "${tmp_json2}"
    maybe push_copy "${tmp_json2}" "${remote_hack_dir}/hack.json"
    rm -f "${tmp_json}" "${tmp_json2}"

    # Generate and install service (systemd or init.d)
    install_hack_service "${hack_id}" "${hack_dir}" "${remote_hack_dir}" "${binary_name}" "${port}"

    success "Deployed: ${hack_id}"
}

# ── Service installation (systemd or init.d) ─────────────────────────────────
install_hack_service() {
    local hack_id="$1"
    local hack_dir="$2"
    local remote_hack_dir="$3"
    local binary_name="$4"
    local port="$5"
    local log_path="${PUSH_HACK_REMOTE_DIR}/logs/${hack_id}.log"

    if [[ "${INIT}" == "systemd" ]]; then
        # ── systemd path ──────────────────────────────────────────────────
        local svc_name
        svc_name=$(service_name "${hack_id}")
        local tmp_service
        tmp_service=$(mktemp)
        local service_template="${hack_dir}/${hack_id}.service"

        if [[ -f "${service_template}" ]]; then
            sed \
                -e "s|{{HACK_DIR}}|${remote_hack_dir}|g" \
                -e "s|{{BINARY}}|${binary_name}|g" \
                -e "s|{{LOG_DIR}}|${PUSH_HACK_REMOTE_DIR}/logs|g" \
                -e "s|{{PORT}}|${port}|g" \
                "${service_template}" > "${tmp_service}"
        else
            cat > "${tmp_service}" <<EOF
[Unit]
Description=push-hack: ${hack_id}
After=network.target

[Service]
Type=simple
ExecStart=${remote_hack_dir}/${binary_name} -config ${remote_hack_dir}/hack.json
Restart=on-failure
RestartSec=10
Nice=19
MemoryMax=64M
StandardOutput=append:${log_path}
StandardError=append:${log_path}
WorkingDirectory=${remote_hack_dir}

[Install]
WantedBy=multi-user.target
EOF
        fi

        info "  Installing systemd unit..."
        maybe push_copy_root "${tmp_service}" "${PUSH_SYSTEMD_DIR}/${svc_name}.service"
        rm -f "${tmp_service}"
        maybe push_exec_root "systemctl daemon-reload"
        maybe push_exec_root "systemctl enable '${svc_name}'"
        maybe push_exec_root "systemctl stop '${svc_name}'" 2>/dev/null || true
        maybe push_exec_root "systemctl start '${svc_name}'"

    else
        # ── init.d path ───────────────────────────────────────────────────
        local initd_script
        local custom_initd="${hack_dir}/service.initd"
        if [[ -f "${custom_initd}" ]]; then
            # Hack provides its own init.d template
            initd_script=$(render_initd_template "${custom_initd}" "${hack_id}" "${port}")
        else
            initd_script=$(generate_initd_script \
                "${hack_id}" \
                "${remote_hack_dir}/${binary_name}" \
                "${remote_hack_dir}/hack.json" \
                "${log_path}")
        fi

        info "  Installing init.d script..."
        maybe push_copy_root "${initd_script}" "/etc/init.d/$(service_name "${hack_id}")"
        rm -f "${initd_script}"
        maybe push_exec_root "chmod +x /etc/init.d/$(service_name "${hack_id}")"

        # Enable at boot
        maybe add_boot_links "$(service_name "${hack_id}")"

        # Restarts Live: once, when all else is done
        if [[ "${hack_id}" == "push-display" ]]; then
            APPLY_DISPLAY=true
            return 0
        fi

        maybe push_exec_root "/etc/init.d/$(service_name "${hack_id}") stop 2>/dev/null || true"
        maybe push_exec_root "/etc/init.d/$(service_name "${hack_id}") start"
    fi

    check_service "${hack_id}"
}

# ── Verify ────────────────────────────────────────────────────────────────────
check_service() {
    local hack_id="$1"
    local log_path="${PUSH_HACK_REMOTE_DIR}/logs/${hack_id}.log"
    if [[ "${DRY_RUN}" == false ]]; then
        sleep 2
        local status
        status=$(service_status "${hack_id}" "${INIT}")
        if [[ "${status}" == "active" ]]; then
            success "  Service $(service_name "${hack_id}"): active ✓"
        else
            warn "  Service $(service_name "${hack_id}"): ${status} (check: ${log_path})"
        fi
    fi
}

# ── Push's screen: the line in push3, and the one restart ─────────────────────
apply_display() {
    echo ""
    info "Adding ${NAME}'s screen. Live and the Push app restart now, once."
    local rc=0
    maybe push_exec_root "/etc/init.d/$(service_name push-display) apply" || rc=$?
    case "${rc}" in
        0) ;;
        3 | 4)
            REPAIR_OPEN=false
            [[ -z "${HACKS_NOTE}" ]] || error "${HACKS_NOTE}"
            die "The Push app does not run. Turn your Push off and on with its power button."
            ;;
        5)
            warn "Your Push has no 'timeout' program, so the start check is not safe. ${NAME}'s screen is off after the next start. Turn your Push off and on with its power button. Before an AbletonOS update, use uninstall.sh."
            return 0
            ;;
        *) die "${NAME}'s screen could not be set up. If Live does not run, turn your Push off and on with its power button." ;;
    esac
    check_service push-display
}

# Push shows its Plugins category only with this file, and an uninstall takes it.
# Push app reads it at its start: call before the apply. No plugins: no empty category.
# In daemon/src/setup/install.rs too: change both.
show_plugins_category() {
    maybe push_exec_root "
        F='${PUSH_HACK_REMOTE_DIR}/hacks/push-display/show-plugins'
        [ ! -e \"\$F\" ] && [ ! -L \"\$F\" ] || exit 0
        for P in '${USER_DATA}/.vst3/'*.vst3; do
            [ -e \"\$P\" ] || continue
            : >\"\$F\" && chown ableton:users \"\$F\" && chmod 644 \"\$F\"
            exit
        done" \
        || warn "Push's own Plugins category could not be turned on. To try again, run this script again."
}

# What holds the screen off after the apply. The install leaves guard/off alone.
say_screen_off() {
    [[ "${DRY_RUN}" == false ]] || return 0
    case "$(push_exec_root "cat '${PUSH_HACK_REMOTE_DIR}/hacks/push-display/guard/off' 2>/dev/null" || true)" in
        update) warn "You pressed Prepare for update before, so ${NAME}'s screen and your add-ons are still off. To bring them back, run ./scripts/install.sh --repair." ;;
        crashes) warn "Live or the Push app stopped several times, so ${NAME}'s screen stays off. To turn it on, use Try again in Push Manager." ;;
    esac
}

# ── AbletonOS version ─────────────────────────────────────────────────────────
# start-guard on the Push decides, by the same list.
os_is_known() {
    local version="$1" allowed
    [[ -n "${version}" ]] || return 1
    grep -qxF -e "${version}" "${REPO_ROOT}/hacks/push-display/known-os" && return 0
    # User said yes to it before
    allowed=$(push_exec "cat '${PUSH_HACK_REMOTE_DIR}/hacks/push-display/guard/allowed-os' 2>/dev/null") || true
    [[ "${allowed}" == "${version}" ]]
}

# $1 = version, $2 = what to say of the rest
say_new_version() {
    if [[ -z "$1" ]]; then
        # Push Manager can not turn it on then
        warn "The version of AbletonOS cannot be read, so ${NAME}'s screen stays off."
    else
        warn "AbletonOS $1 is new to ${NAME}. $2 stays off until you turn it on in Push Manager."
    fi
}

check_os_version() {
    local version
    version=$(push_os_version)
    os_is_known "${version}" && return 0
    say_new_version "${version}" "Everything is installed, but ${NAME}'s screen"
}

# ── What is there already ─────────────────────────────────────────────────────
# Ours says its name. The original ends with an error: it does not know -product.
# Ours from before that flag counts as the original too.
check_found() {
    local found answer=""
    found=$(push_exec_root "
        P='${PUSH_HACK_REMOTE_DIR}/hacks/push-manager/push-manager'
        [ -x \"\$P\" ] || exit 0
        N=\$(\"\$P\" -product 2>/dev/null) || N=
        V=\$(\"\$P\" -version 2>/dev/null) || V=
        echo \"\$N|\$V\"
    ") || die "Your Push could not be checked. Nothing was changed."
    [[ -n "${found}" ]] || return 0
    if [[ "${found}" != "|"* ]]; then
        info "Found on your Push: ${found%%|*} ${found#*|}"
        return 0
    fi
    info "Found on your Push: Push Hack by Federico Pepe ${found#|}"
    echo "  Your add-ons, plugins and files stay. Its programs are replaced."
    [[ "${YES}" == false && "${DRY_RUN}" == false ]] || return 0
    echo -n "  Go on? [y/N] "
    read -r answer || true
    echo ""
    [[ "${answer}" =~ ^[Yy]$ ]] || die "Nothing was changed."
}

# ── PushHack Remote Script ────────────────────────────────────────────────────
# One script for every hack that needs Live. It goes to Live's User Library; the
# user still picks "PushHack" in a control-surface slot once and restarts Live.
# An old PushHackBrowser or PushHackArrangement is only reported, never removed:
# a hack that was not updated yet may still need it.
install_remote_script() {
    local src="${REPO_ROOT}/remote-script/PushHack"
    if [[ ! -d "${src}" ]]; then
        warn "remote-script/PushHack not found — skipping the Remote Script"
        return 0
    fi
    local lib="${USER_DATA}/Music/Ableton/User Library/Remote Scripts"
    echo ""
    echo -e "${BOLD}── PushHack Remote Script ─────────────────────────────${NC}"
    local stage
    stage=$(mktemp -d)
    (cd "${REPO_ROOT}/remote-script" && COPYFILE_DISABLE=1 tar -cf - \
        --exclude='__pycache__' --exclude='*.pyc' --exclude='.DS_Store' --exclude='._*' PushHack) \
        | tar -xf - -C "${stage}"
    maybe push_exec "mkdir -p '${lib}' && rm -rf '${lib}/PushHack'"
    maybe push_copy "${stage}/PushHack" "${lib}/PushHack"
    rm -rf "${stage}"
    success "Copied to ${lib}/PushHack"
    if [[ "${DRY_RUN}" == false ]]; then
        local old
        for old in PushHackBrowser PushHackArrangement; do
            if push_exec "test -d '${lib}/${old}'" 2>/dev/null; then
                warn "Old Remote Script found: ${old}. Select PushHack in Live instead, then remove ${old}."
            fi
        done
    fi
    info "In Live: Preferences > Link, Tempo & MIDI > pick PushHack in a free control-surface slot (Input and Output: None), then restart Live."
}

# ── Repair ────────────────────────────────────────────────────────────────────
# A system update removes our files in /etc and leaves /data. Order matters:
# look and ask first, change after that, the one restart last.
check_core_files() {
    local result
    info "Checking ${NAME}'s files on your Push..."
    result=$(push_exec_root "
        bad=
        cd '${PUSH_HACK_REMOTE_DIR}/hacks' 2>/dev/null || { echo 'checked: push-manager push-catalog push-display'; exit 0; }
        for h in push-manager push-catalog; do
            [ -s \$h/hack.json ] || bad=\"\$bad \$h/hack.json\"
            v=\$(\$h/\$h -version 2>/dev/null) && [ -n \"\$v\" ] || bad=\"\$bad \$h/\$h\"
        done
        [ -s push-display/push_hook.so ] || bad=\"\$bad push-display/push_hook.so\"
        echo \"checked:\$bad\"
    ") || true
    case "${result}" in
        "checked:") ;;
        "checked:"*) die "Missing or damaged on your Push:${result#checked:}. Nothing was changed. Run ./scripts/install.sh for a full install." ;;
        *) die "${NAME}'s files on your Push could not be checked. Nothing was changed." ;;
    esac
}

repair_end() {
    [[ "${REPAIR_OPEN}" == true ]] || return 0
    [[ "${DRY_RUN}" == true ]] || warn "Run --repair again. It is safe to repeat."
    exit 1 # bash 3.2 ends with 0 after an unset variable
}

repair() {
    local version allow="" answer="" hacks_rc=0 hack_id
    local guard="${PUSH_HACK_REMOTE_DIR}/hacks/push-display/guard"

    check_core_files

    version=$(push_os_version)
    if ! os_is_known "${version}"; then
        # --yes is no yes to this. The version goes into a command: plain text only.
        if [[ "${YES}" == false && "${version}" =~ ^[0-9A-Za-z._-]+$ ]]; then
            echo -n "  AbletonOS ${version} is new to ${NAME}. Turn ${NAME}'s screen on anyway? [y/N] "
            read -r answer || true
            echo ""
        fi
        if [[ "${answer}" =~ ^[Yy]$ ]]; then
            allow="${version}"
        else
            say_new_version "${version}" "${NAME}'s screen"
        fi
    fi

    # From here on it can stop in the middle: connection lost, Ctrl-C
    REPAIR_OPEN=true
    trap repair_end EXIT

    maybe drop_update_record repair

    info "Copying start guard..."
    maybe push_exec_root "mkdir -p '${PUSH_HACK_REMOTE_DIR}/logs' '${guard}'"
    maybe push_guard_files "${REPO_ROOT}/hacks/push-display" "${PUSH_HACK_REMOTE_DIR}/hacks/push-display"
    if [[ -n "${allow}" ]]; then
        maybe push_exec_root "echo '${allow}' > '${guard}/allowed-os.new' && mv -f '${guard}/allowed-os.new' '${guard}/allowed-os'"
    fi
    # The update is over. Before Push Manager starts: it reads this then.
    maybe push_exec_root "if [ \"\$(cat '${guard}/off' 2>/dev/null)\" = update ]; then rm -f '${guard}/starts' '${guard}/off'; fi"

    for hack_id in push-manager push-catalog push-display; do
        info "Service: ${hack_id}"
        install_hack_service "${hack_id}" "${REPO_ROOT}/hacks/${hack_id}" \
            "${PUSH_HACK_REMOTE_DIR}/hacks/${hack_id}" \
            "$(hack_json_field "${REPO_ROOT}/hacks/${hack_id}/hack.json" "binary")" \
            "$(hack_json_field "${REPO_ROOT}/hacks/${hack_id}/hack.json" "port")"
    done

    info "Bringing back your add-ons..."
    maybe push_exec_root "'${PUSH_HACK_REMOTE_DIR}/hacks/push-catalog/push-catalog' -repair" || hacks_rc=$?
    case "${hacks_rc}" in
        # Push Manager's note "your hacks are off"
        0) maybe push_exec_root "rm -f '${guard}/suspended'" ;;
        255) die "The connection to your Push was lost." ;;
        75) HACKS_NOTE="Push Catalog was busy, so your add-ons were not turned on. Run --repair again." ;;
        # Go's flag package: does not know -repair
        2) HACKS_NOTE="The Catalog on your Push is too old to bring back your add-ons. Run ./scripts/install.sh, then this again." ;;
        *) HACKS_NOTE="Not every add-on could be turned on, see above. Run --repair again." ;;
    esac

    apply_display

    say_screen_off

    REPAIR_OPEN=false
    echo ""
    [[ -z "${HACKS_NOTE}" ]] || die "${HACKS_NOTE} All else is repaired."
    if [[ "${DRY_RUN}" == true ]]; then
        info "Dry run: nothing was changed."
    else
        success "Repair complete!"
    fi
    echo ""
}

# ── Entry point ───────────────────────────────────────────────────────────────
main() {
    print_banner
    [[ "${REPAIR}" == true ]] || check_disclaimer # accepted at the install

    # If SSH isn't working yet, walk the user through key setup
    if [[ "${DRY_RUN}" == false && "${YES}" == false ]]; then
        check_host_key
        [[ "${SSH_RC}" -eq 0 ]] || ssh_wizard
    fi

    echo ""
    echo -e "${BOLD}=== ${SLUG} installer ===${NC}"
    echo ""

    check_connection
    check_root_connection

    # Detect init system
    INIT=$(detect_init_system)
    info "Init system: ${INIT}"
    if [[ "${INIT}" != "systemd" && "${INIT}" != "sysvinit" && "${INIT}" != "openrc" ]]; then
        warn "Unknown init system '${INIT}' — will attempt init.d fallback"
        INIT="sysvinit"
    fi

    # Detect user data dir (update remote dir if needed)
    USER_DATA=$(detect_user_data_dir)
    PUSH_HACK_REMOTE_DIR="${USER_DATA}/push-hack"
    info "Install target: ${PUSH_HACK_REMOTE_DIR}"

    if [[ "${REPAIR}" == true ]]; then
        repair
        return
    fi

    check_found

    if [[ -z "${SPECIFIC_HACK}" || "${SPECIFIC_HACK}" == "push-display" ]]; then
        check_os_version
    fi

    # Create top-level structure. On a freshly factory-reset device the data
    # dir may not yet be writable by the deploy user, so plain mkdir as
    # ableton fails with "Permission denied". Fall back to creating it as
    # root, then hand ownership to ableton — never leave it root-owned, or
    # later per-hack writes (and push-display's hook) inherit the same
    # "Permission denied".
    if ! maybe push_exec "mkdir -p '${PUSH_HACK_REMOTE_DIR}/hacks' '${PUSH_HACK_REMOTE_DIR}/logs'"; then
        warn "mkdir as ${PUSH_USER:-ableton} failed — retrying as root, then handing ownership to ableton"
        maybe push_exec_root "mkdir -p '${PUSH_HACK_REMOTE_DIR}/hacks' '${PUSH_HACK_REMOTE_DIR}/logs'"
        maybe push_exec_root "chown -R ableton:users '${PUSH_HACK_REMOTE_DIR}'"
    fi

    # Collect hacks to deploy
    local hacks_to_deploy=()
    if [[ -n "${SPECIFIC_HACK}" ]]; then
        hacks_to_deploy=("${SPECIFIC_HACK}")
    else
        while IFS= read -r -d '' hack_json; do
            hack_id=$(basename "$(dirname "${hack_json}")")
            hacks_to_deploy+=("${hack_id}")
        done < <(find "${REPO_ROOT}/hacks" -maxdepth 2 -name "hack.json" -print0)
    fi

    if [[ ${#hacks_to_deploy[@]} -eq 0 ]]; then
        warn "No hacks found in ${REPO_ROOT}/hacks/"
        exit 0
    fi

    maybe drop_update_record "${SPECIFIC_HACK:-all}"

    # Build then deploy each hack
    for hack_id in "${hacks_to_deploy[@]}"; do
        echo ""
        echo -e "${BOLD}── Hack: ${hack_id} ─────────────────────────────────${NC}"
        if [[ "${NO_BUILD}" == false ]]; then
            build_hack "${hack_id}"
        fi
        deploy_hack "${hack_id}"
    done

    if [[ -z "${SPECIFIC_HACK}" || "${SPECIFIC_HACK}" == "push-manager" ]]; then
        install_remote_script
    fi

    if [[ "${APPLY_DISPLAY}" == true ]]; then
        show_plugins_category
        apply_display
        say_screen_off
    fi

    echo ""
    success "Installation complete!"
    echo ""
    info "Access Push Manager at: http://${PUSH_HOST}:$(hack_json_field "${REPO_ROOT}/hacks/push-manager/hack.json" "port")"
    echo ""
}

main "$@"
