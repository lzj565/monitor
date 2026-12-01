#!/bin/sh
# Installs monitor-agent as a systemd or OpenRC service.
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --server URL --token TOKEN [options]
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --server URL --register KEY [options]
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --upgrade
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --uninstall
set -eu
# rc-update and other administrative tools reside in sbin, which a root shell
# entered through `su` without `-` may omit from PATH.
PATH="$PATH:/usr/sbin:/sbin"

# Keep binaries, component configuration, and hub data under one root.
ROOT="/opt/monitor"
BIN="$ROOT/monitor-agent"
CONFIG_DIR="$ROOT/config"
ENV_FILE="$CONFIG_DIR/agent.env"
REGISTRATION_FILE="$CONFIG_DIR/registration.env"
UNIT_FILE="/etc/systemd/system/monitor-agent.service"
RC_FILE="/etc/init.d/monitor-agent"
LOG_FILE="/var/log/monitor-agent.log"
SING_BOX_VERSION="1.14.7"
SING_BOX="$ROOT/sing-box"
SING_BOX_CONFIG="$CONFIG_DIR/sb.json"
SING_BOX_UNIT="/etc/systemd/system/sb.service"
SING_BOX_RC="/etc/init.d/sb"
LEGACY_SING_BOX_UNIT="/etc/systemd/system/sing-box.service"
LEGACY_SING_BOX_RC="/etc/init.d/sing-box"
SING_BOX_UNIT_BACKUP="$ROOT/sing-box.service.before-monitor"
SING_BOX_RC_BACKUP="$ROOT/sing-box.openrc.before-monitor"
CURRENT_STEP=""
FAIL_REASON="command failed"
TMP_DIR=""
AGENT_CANDIDATE=""
SING_BOX_STAGED=""
SERVER=""
TOKEN=""
REGISTER=""
NAME=""
IFACE=""
IFACE_SET=""
INTERVAL=""
INSECURE=""
UNINSTALL=""
UPGRADE=""
SINGBOX_API_PORT=""
API_PORT_HELPER=""
SINGBOX_OPTION=""

if [ -t 1 ] && [ -z "${NO_COLOR+x}" ]; then
	C_BLUE=$(printf '\033[1;34m')
	C_GREEN=$(printf '\033[32m')
	C_YELLOW=$(printf '\033[33m')
	C_RED=$(printf '\033[31m')
	C_CYAN=$(printf '\033[36m')
	C_RESET=$(printf '\033[0m')
else
	C_BLUE=""; C_GREEN=""; C_YELLOW=""; C_RED=""; C_CYAN=""; C_RESET=""
fi

step() { CURRENT_STEP="$2"; printf '\n%s[%s]%s %s\n' "$C_BLUE" "$1" "$C_RESET" "$2"; }
info() { printf '• %s\n' "$*"; }
detail() {
	case "$1" in
	路径 | 安装位置 | Binary | Agent\ Path | Version | 版本 | Config | 配置检查)
		printf '    %-14s %s%s%s\n' "$1" "$C_CYAN" "$2" "$C_RESET"
		;;
	*) printf '    %-14s %s\n' "$1" "$2" ;;
	esac
}
success() { printf '%s✓%s %s\n' "$C_GREEN" "$C_RESET" "$*"; }
warn() { printf '%s!%s %s\n' "$C_YELLOW" "$C_RESET" "$*" >&2; }
error() { printf '%s✗%s %s\n' "$C_RED" "$C_RESET" "$*" >&2; }
cleanup() {
	[ -z "$TMP_DIR" ] || rm -rf "$TMP_DIR"
	[ -z "$AGENT_CANDIDATE" ] || rm -f "$AGENT_CANDIDATE"
	[ -z "$SING_BOX_STAGED" ] || rm -f "$SING_BOX_STAGED"
}
on_exit() {
	status=$?
	cleanup
	if [ "$status" -ne 0 ] && [ -n "$CURRENT_STEP" ]; then
		error "安装失败"
		detail "阶段" "$CURRENT_STEP"
		detail "原因" "$FAIL_REASON"
	fi
}
trap 'on_exit' EXIT
trap 'exit 1' HUP INT TERM

fail() { FAIL_REASON="$*"; exit 1; }

# BEGIN sing-box API port helpers
# `ss` reports the local endpoint in column 4. Compare its port without
# assuming a particular bind address: a wildcard, loopback, or another local
# address all reserve the same port for this TCP API.
api_port_is_listening() {
	port=$1
	if command -v ss >/dev/null 2>&1; then
		listeners=$(ss -H -lnt 2>/dev/null) || listeners=""
		if [ -n "$listeners" ]; then
			printf '%s\n' "$listeners" | awk -v port="$port" '
				$1 == "LISTEN" && $4 ~ /:[0-9]+$/ {
					local = $4
					sub(/^.*:/, "", local)
					if (local == port) found = 1
				}
				END { exit !found }
			'
			return $?
		fi
		# An empty, successful `ss` result means there are no TCP listeners.
		ss -H -lnt >/dev/null 2>&1 && return 1
	fi
	"${API_PORT_HELPER:-$BIN}" internal tcp-port-listening "$port" >/dev/null 2>&1
}

# Keep 9001 as the preferred default. When it is occupied, inspect the rest
# of the allocation range in a randomized order so installations do not all
# converge on the same next port.
random_api_port_order() {
	seed=$(od -An -N4 -tu4 /dev/urandom 2>/dev/null | tr -d '[:space:]')
	[ -n "$seed" ] || seed=$(date +%s)
	awk -v seed="$seed" 'BEGIN { srand(seed); for (port = 9002; port <= 9099; port++) printf "%.12f %d\n", rand(), port }' |
		sort -n | awk '{print $2}'
}

find_available_api_port() {
	API_PORT_CANDIDATE=""
	if api_port_is_listening 9001; then
		info "port 9001 is already in use"
	else
		status=$?
		[ "$status" -eq 1 ] || return "$status"
		API_PORT_CANDIDATE=9001
		return 0
	fi

	for port in $(random_api_port_order); do
		if api_port_is_listening "$port"; then
			info "port $port is already in use"
		else
			status=$?
			[ "$status" -eq 1 ] || return "$status"
			API_PORT_CANDIDATE=$port
			return 0
		fi
	done
	return 1
}

valid_api_port() {
	case "$1" in "" | *[!0-9]*) return 1 ;; esac
	# Strip leading zeroes before shell arithmetic (some /bin/sh implementations
	# interpret a leading zero as octal).
	port=$(printf '%s' "$1" | sed 's/^0*//')
	[ -n "$port" ] || port=0
	[ "$port" -ge 1 ] && [ "$port" -le 65535 ] || return 1
	SINGBOX_API_PORT=$port
}

select_singbox_api_port() {
	SAVED_API_PORT=$(sed -n 's/^SINGBOX_API_PORT=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	if [ -n "$SAVED_API_PORT" ]; then
		valid_api_port "$SAVED_API_PORT" || {
			FAIL_REASON="invalid SINGBOX_API_PORT in $ENV_FILE"
			return 1
		}
		info "reusing sing-box V2Ray API port: $SINGBOX_API_PORT"
		return 0
	fi

	LEGACY_API_PORT=$("${API_PORT_HELPER:-$BIN}" internal api-port-from-config "$SING_BOX_CONFIG" 2>/dev/null || true)
	if [ -n "$LEGACY_API_PORT" ] && valid_api_port "$LEGACY_API_PORT"; then
		info "reusing sing-box V2Ray API port: $SINGBOX_API_PORT"
		return 0
	fi

	if ! find_available_api_port; then
		FAIL_REASON="unable to find available sing-box V2Ray API port in range 9001-9099"
		return 1
	fi
	SINGBOX_API_PORT=$API_PORT_CANDIDATE
	info "selected sing-box V2Ray API port: $SINGBOX_API_PORT"
}
# END sing-box API port helpers

# Print cgroup memory limits for this process and each visible parent cgroup.
# cgroup limits are hierarchical, so a parent limit still applies when the
# process's own cgroup says "max".
emit_ancestor_memory_limits() {
	ANCESTOR_DIR=$1
	ANCESTOR_ROOT=$2
	shift 2
	case "$ANCESTOR_DIR" in
	"$ANCESTOR_ROOT"/) ANCESTOR_DIR=$ANCESTOR_ROOT ;;
	esac
	case "$ANCESTOR_DIR" in
	"$ANCESTOR_ROOT" | "$ANCESTOR_ROOT"/*) ;;
	*) return 0 ;;
	esac

	while :; do
		for ANCESTOR_FILE in "$@"; do
			[ -r "$ANCESTOR_DIR/$ANCESTOR_FILE" ] || continue
			ANCESTOR_VALUE=$(cat "$ANCESTOR_DIR/$ANCESTOR_FILE" 2>/dev/null || true)
			case "$ANCESTOR_VALUE" in
			"" | max | *[!0-9]*) continue ;;
			esac
			printf '%s\n' "$ANCESTOR_VALUE"
		done
		[ "$ANCESTOR_DIR" = "$ANCESTOR_ROOT" ] && break
		ANCESTOR_PARENT=${ANCESTOR_DIR%/*}
		[ "$ANCESTOR_PARENT" != "$ANCESTOR_DIR" ] || break
		ANCESTOR_DIR=$ANCESTOR_PARENT
		case "$ANCESTOR_DIR" in
		"$ANCESTOR_ROOT" | "$ANCESTOR_ROOT"/*) ;;
		*) break ;;
		esac
	done
}

emit_cgroup_memory_limits() {
	CGROUP_V2_PATH=$(awk -F: '$1 == "0" && $2 == "" { print $3; exit }' /proc/self/cgroup 2>/dev/null || true)
	if [ -n "$CGROUP_V2_PATH" ]; then
		CGROUP_ROOT=/sys/fs/cgroup
		CGROUP_DIR="${CGROUP_ROOT%/}${CGROUP_V2_PATH}"
		[ "$CGROUP_DIR" != "$CGROUP_ROOT/" ] || CGROUP_DIR=$CGROUP_ROOT
		[ -d "$CGROUP_DIR" ] || CGROUP_DIR=$CGROUP_ROOT
		emit_ancestor_memory_limits "$CGROUP_DIR" "$CGROUP_ROOT" memory.max memory.high
		return 0
	fi

	CGROUP_V1_PATH=$(awk -F: '$2 ~ /(^|,)memory(,|$)/ { print $3; exit }' /proc/self/cgroup 2>/dev/null || true)
	[ -n "$CGROUP_V1_PATH" ] || return 0
	CGROUP_V1_ROOT=$(awk '$3 == "cgroup" { n = split($4, opts, ","); for (i = 1; i <= n; i++) if (opts[i] == "memory") { print $2; exit } }' /proc/mounts 2>/dev/null || true)
	[ -n "$CGROUP_V1_ROOT" ] || return 0
	CGROUP_V1_DIR="${CGROUP_V1_ROOT%/}${CGROUP_V1_PATH}"
	[ "$CGROUP_V1_DIR" != "$CGROUP_V1_ROOT/" ] || CGROUP_V1_DIR=$CGROUP_V1_ROOT
	[ -d "$CGROUP_V1_DIR" ] || CGROUP_V1_DIR=$CGROUP_V1_ROOT
	emit_ancestor_memory_limits "$CGROUP_V1_DIR" "$CGROUP_V1_ROOT" memory.limit_in_bytes memory.soft_limit_in_bytes
}

detect_effective_memory() {
	MEMTOTAL_BYTES=$(awk '$1 == "MemTotal:" { printf "%.0f\n", $2 * 1024; exit }' /proc/meminfo 2>/dev/null || true)
	{
		[ -z "$MEMTOTAL_BYTES" ] || printf '%s\n' "$MEMTOTAL_BYTES"
		emit_cgroup_memory_limits
	} | awk '
		$1 ~ /^[0-9]+$/ && ($1 + 0) > 0 && ($1 + 0) < 9e18 {
			value = $1 + 0
			if (!found || value < minimum) minimum = value
			found = 1
		}
		END { if (found) printf "%.0f\n", minimum }
	'
}

calculate_gomemlimit() {
	awk -v bytes="$1" 'BEGIN {
		if (bytes <= 128 * 1024 * 1024) fraction = 0.3125
		else if (bytes <= 256 * 1024 * 1024) fraction = 0.50
		else if (bytes <= 512 * 1024 * 1024) fraction = 0.65
		else fraction = 0.80
		printf "%.0fB\n", int(bytes * fraction)
	}'
}

set_singbox_memory_limit() {
	SINGBOX_GOMEMLIMIT=""
	SINGBOX_SYSTEMD_MEMORY_ENV=""
	SINGBOX_OPENRC_MEMORY_ENV=""
	SINGBOX_EFFECTIVE_MEMORY=$(detect_effective_memory)
	if [ -n "$SINGBOX_EFFECTIVE_MEMORY" ]; then
		SINGBOX_GOMEMLIMIT=$(calculate_gomemlimit "$SINGBOX_EFFECTIVE_MEMORY")
		SINGBOX_SYSTEMD_MEMORY_ENV="Environment=\"GOMEMLIMIT=$SINGBOX_GOMEMLIMIT\""
		SINGBOX_OPENRC_MEMORY_ENV="export GOMEMLIMIT='$SINGBOX_GOMEMLIMIT'"
		detail "sing-box 内存软限" "$SINGBOX_GOMEMLIMIT"
	else
		warn "无法探测有效内存，sing-box 将不设置 GOMEMLIMIT"
	fi
}

print_summary() {
	step 5 "安装完成摘要"
	printf '\n%s========================================%s\n' "$C_GREEN" "$C_RESET"
	printf ' %s安装完成%s\n' "$C_GREEN" "$C_RESET"
	printf '%s========================================%s\n' "$C_GREEN" "$C_RESET"
	printf '\n系统\n'
	detail "OS" "$OS_NAME"
	detail "Architecture" "$MACHINE"
	detail "Init" "$INIT"
	printf '\nMonitor Agent\n'
	detail "Binary" "$BIN"
	if [ "$INIT" = systemd ]; then SERVICE_NAME=monitor-agent.service; else SERVICE_NAME=monitor-agent; fi
	detail "Service" "$SERVICE_NAME"
	detail "Status" "$AGENT_STATUS"
	printf '\nsing-box\n'
	detail "Source" "$SING_BOX_SOURCE"
	if [ "$SING_BOX_SOURCE" = system ]; then
		detail "Binary" "$SING_BOX_SYSTEM_PATH"
		if [ "$SING_BOX_SYSTEM_PATH" = "$SING_BOX" ]; then
			detail "Agent Path" "$SING_BOX"
		else
			detail "Agent Path" "$SING_BOX -> $SING_BOX_SYSTEM_PATH"
		fi
	else
		detail "Binary" "$SING_BOX"
	fi
	detail "Version" "${SING_BOX_VER:-未知}"
	detail "Config" "$SING_BOX_CONFIG"
	if [ "$SING_BOX_SOURCE" = installer ]; then
		if [ "$INIT" = systemd ]; then SERVICE_NAME=sb.service; else SERVICE_NAME=sb; fi
		detail "Service" "$SERVICE_NAME"
	fi
	detail "Status" "$SING_BOX_STATUS"
	printf '\n常用命令\n'
	if [ "$INIT" = systemd ]; then
		detail "Agent 状态" "systemctl status monitor-agent"
		detail "Agent 日志" "journalctl -u monitor-agent -f"
		detail "Agent 重启" "systemctl restart monitor-agent"
		detail "sing-box 状态" "systemctl status sb"
		detail "sing-box 日志" "journalctl -u sb -f"
		detail "sing-box 重启" "systemctl restart sb"
	else
		detail "Agent 状态" "rc-service monitor-agent status"
		detail "Agent 重启" "rc-service monitor-agent restart"
		detail "sing-box 状态" "rc-service sb status"
		detail "sing-box 重启" "rc-service sb restart"
	fi
	detail "配置检查" "$SING_BOX check -c $SING_BOX_CONFIG"
}

# Retire only installations carrying Monitor ownership markers.
retire_component() (
    component=$1
    service=monitor-$component
    unit=/etc/systemd/system/$service.service
    rc=/etc/init.d/$service
    marker=$ROOT/.$component-managed
    preserved=$ROOT/.$component-preserved
    [ -f "$marker" ] || [ -f "$preserved" ] || exit 0
    [ ! -L "$marker" ] && [ ! -L "$preserved" ] && [ ! -L "$CONFIG_DIR" ] ||
        fail "unsafe path while removing $service"
    for definition in "$unit" "$rc"; do
        [ ! -L "$definition" ] || fail "service definition is a symlink: $definition"
        [ ! -e "$definition" ] || grep -Fq '# Managed by monitor installer' "$definition" ||
            fail "unmanaged service definition: $definition"
    done
    if [ -d /run/systemd/system ] && [ -f "$unit" ]; then
        systemctl disable --now "$service" || fail "cannot stop $service"
    elif [ -e /run/openrc/softlevel ] && [ -f "$rc" ]; then
        if rc-service "$service" status >/dev/null 2>&1; then
            rc-service "$service" stop || fail "cannot stop $service"
        fi
        if rc-update show default | grep -Eq "^[[:space:]]*${service}[[:space:]]"; then
            rc-update del "$service" default || fail "cannot disable $service"
        fi
    elif [ -e "$unit" ] || [ -e "$rc" ]; then
        fail "cannot determine active init system for $service"
    fi
    case "$component" in
        realm)
            rm -f "$ROOT/realm" "$CONFIG_DIR/realm.json" "$CONFIG_DIR/realm-state.json" \
                "$CONFIG_DIR/realm-traffic.db" "$CONFIG_DIR/realm-traffic.db-wal" "$CONFIG_DIR/realm-traffic.db-shm"
            ;;
        mieru)
            rm -f "$ROOT/mita" "$CONFIG_DIR/mieru.json" "$CONFIG_DIR/mieru-state.json"
            rm -rf /run/monitor-mieru
            ;;
    esac
    rm -f "$unit" "$rc"
    [ ! -d /run/systemd/system ] || systemctl daemon-reload || fail "cannot reload systemd"
    rm -f "$marker" "$preserved"
)

retire_legacy_components() {
    retire_component realm
    retire_component mieru
}


# BEGIN component profile helpers
# Keep a newly issued token across a later profile/download failure, without replacing the running Agent env.
pending_registration_token() {
    [ -f "$REGISTRATION_FILE" ] && [ ! -L "$REGISTRATION_FILE" ] || return 0
    PENDING_SERVER=$(sed -n 's/^MONITOR_SERVER=//p' "$REGISTRATION_FILE")
    [ "${PENDING_SERVER%/}" = "${SERVER%/}" ] || return 0
    sed -n 's/^MONITOR_TOKEN=//p' "$REGISTRATION_FILE"
}
cache_registration() {
    [ ! -L "$CONFIG_DIR" ] && [ ! -L "$REGISTRATION_FILE" ] || fail "registration cache path is a symlink"
    install -d -m 0755 "$CONFIG_DIR"
    REGISTRATION_STAGED=$(mktemp "$CONFIG_DIR/.registration.XXXXXX") || fail "cannot stage registration cache"
    (umask 077; printf 'MONITOR_SERVER=%s\nMONITOR_TOKEN=%s\n' "$SERVER" "$TOKEN" > "$REGISTRATION_STAGED") || fail "cannot save registration cache"
    chmod 0600 "$REGISTRATION_STAGED"
    mv -f "$REGISTRATION_STAGED" "$REGISTRATION_FILE"
}

load_component_profile() {
    info "读取节点已保存的安装选项"
    curl -fsSL --max-time 30 -H "Authorization: Bearer $TOKEN" "${SERVER%/}/api/agent/components" -o "$TMP_DIR/components.profile" || fail "cannot read saved component choices; no programs or services changed"
    PROFILE_SINGBOX_COUNT=0
    while IFS= read -r PROFILE_LINE || [ -n "$PROFILE_LINE" ]; do
        case "$PROFILE_LINE" in
            singbox=0) PROFILE_SINGBOX_COUNT=$((PROFILE_SINGBOX_COUNT + 1)); PROFILE_SINGBOX=--no-sing-box ;;
            singbox=1) PROFILE_SINGBOX=--sing-box; PROFILE_SINGBOX_COUNT=$((PROFILE_SINGBOX_COUNT + 1)) ;;
            realm=0 | realm=1 | mieru=0 | mieru=1) ;;
            *) fail "invalid saved component choices" ;;
        esac
    done < "$TMP_DIR/components.profile"
    [ "$PROFILE_SINGBOX_COUNT" = 1 ] || fail "incomplete saved component choices"
    SINGBOX_OPTION=$PROFILE_SINGBOX
}
# END component profile helpers
BINARY=""

while [ $# -gt 0 ]; do
	# A flag with no argument: under set -u, `$2` aborts with the shell's own
	# message rather than the usage below, and `shift 2` cannot proceed.
	case "$1" in
	--server | --token | --register | --name | --iface | --interval | --binary)
		[ $# -ge 2 ] || { echo "$1 needs a value" >&2; exit 2; } ;;
	esac
	case "$1" in
	--server) SERVER="$2"; shift 2 ;;
	--token) TOKEN="$2"; shift 2 ;;
	--register) REGISTER="$2"; shift 2 ;;
	--name) NAME="$2"; shift 2 ;;
	--iface) IFACE="$2"; IFACE_SET=1; shift 2 ;;
	--interval) INTERVAL="$2"; shift 2 ;;
	--binary) BINARY="$2"; shift 2 ;;
	--insecure) INSECURE=1; shift ;;
	--uninstall) UNINSTALL=1; shift ;;
	--upgrade) UPGRADE=1; shift ;;
    --skip-sing-box) SINGBOX_OPTION=--no-sing-box; shift ;;
    --sing-box | --no-sing-box)
        [ -z "$SINGBOX_OPTION" ] || [ "$SINGBOX_OPTION" = "$1" ] || { echo "conflicting sing-box flags" >&2; exit 2; }
        SINGBOX_OPTION=$1; shift ;;
	*) echo "unknown option: $1" >&2; exit 2 ;;
	esac
done


step 0 "检查系统环境"
[ "$(id -u)" = 0 ] || { CURRENT_STEP="检查系统环境"; FAIL_REASON="请使用 root 用户运行安装程序"; fail "$FAIL_REASON"; }
if [ -r /etc/os-release ]; then
	OS_NAME=$(sed -n 's/^PRETTY_NAME=//p' /etc/os-release | head -n 1 | tr -d '"')
else
	OS_NAME=$(uname -s)
fi
[ -n "$OS_NAME" ] || OS_NAME="未知 Linux"
MACHINE=$(uname -m)
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
	INIT=systemd
elif [ -e /run/openrc/softlevel ] && command -v rc-service >/dev/null 2>&1 && command -v rc-update >/dev/null 2>&1; then
	INIT=openrc
else
	CURRENT_STEP="检查系统环境"
	FAIL_REASON="不支持当前 init system；目前支持 systemd 和 OpenRC"
	exit 1
fi
detail "系统" "$OS_NAME"
detail "架构" "$MACHINE"
detail "Init" "$INIT"
detail "用户" "$(id -un)"
success "系统检查完成"

# Removes exactly what an install writes and nothing else, for both init
# systems: the one present now need not be the one the install found, and
# systemctl fails outright where systemd is not PID 1 (WSL, containers) although
# the install left its files there. Each step therefore tolerates failure. The
# hub may be installed in $ROOT as well, so the directory is removed only once
# empty.
if [ -n "$UNINSTALL" ]; then
	retire_legacy_components
	rc-service monitor-agent stop 2>/dev/null || true
	rc-update del monitor-agent default >/dev/null 2>&1 || true
	systemctl disable --now monitor-agent 2>/dev/null || true
	rm -f "$UNIT_FILE" "$RC_FILE" "$LOG_FILE" "$BIN" "$BIN.old" "$ENV_FILE" "$REGISTRATION_FILE" "$ROOT/agent.env"
	systemctl daemon-reload 2>/dev/null || true
	userdel monitor-agent 2>/dev/null || deluser monitor-agent 2>/dev/null || true
	rmdir "$CONFIG_DIR" "$ROOT" 2>/dev/null || true
	success "monitor-agent 已卸载"
	exit 0
fi

# BEGIN config migration
# Copy legacy files without overwriting the new configuration or removing the
# originals: an interrupted upgrade can still run the previous service.
migrate_config() {
	install -d -m 0755 "$CONFIG_DIR"
	if [ ! -e "$ENV_FILE" ] && [ ! -L "$ENV_FILE" ] && [ -f "$ROOT/agent.env" ]; then
		install -m 0600 "$ROOT/agent.env" "$ENV_FILE"
	fi
	if [ ! -e "$SING_BOX_CONFIG" ] && [ ! -L "$SING_BOX_CONFIG" ]; then
		for legacy in "$ROOT/sb.json" /etc/sing-box/config.json; do
			[ -f "$legacy" ] || continue
			install -m 0600 "$legacy" "$SING_BOX_CONFIG"
			info "已复制 $legacy 到 ${SING_BOX_CONFIG}，原文件保留"
			break
		done
	fi
}
# END config migration
migrate_config

# Reinstalls the binary with what this machine already holds. It is the one
# command a whole fleet can be upgraded with, because it carries no credential
# and names no node: the token and the hub address come from the env file, which
# only an install writes. Registering is not reached, so it can neither add a
# node nor spend a key, and a machine with nothing installed is told to use the
# panel's command rather than quietly becoming a new node.
if [ -n "$UPGRADE" ]; then
	[ -z "$TOKEN$REGISTER" ] ||
		{ echo "--upgrade takes no --token or --register; it reuses what this machine holds" >&2; exit 2; }
	TOKEN=$(sed -n 's/^[[:space:]]*MONITOR_TOKEN=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	[ -n "$SERVER" ] || SERVER=$(sed -n 's/^MONITOR_SERVER=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	[ -n "$TOKEN" ] && [ -n "$SERVER" ] || {
		echo "no agent is installed here: $ENV_FILE holds no token and hub address." >&2
		echo "install it with the command from the panel instead" >&2
		exit 2
	}
fi

[ -n "$SERVER" ] && { [ -n "$TOKEN" ] || [ -n "$REGISTER" ]; } || {
	echo "usage: install.sh --server URL (--token TOKEN | --register KEY) [--interval SECONDS] [--iface LIST] [--binary FILE] [--insecure] [--sing-box | --no-sing-box]" >&2
	echo "       install.sh --upgrade [--binary FILE] [--iface LIST] [--interval SECONDS] [--sing-box | --no-sing-box]" >&2
	echo "       install.sh --uninstall" >&2
	echo "--name NAME names the node --register creates, which is otherwise named after its id. < > \" ' are dropped from it; the panel renames a node freely" >&2
	echo "--binary FILE installs an agent already placed on this machine instead of downloading it from the hub" >&2
	exit 2
}
[ -z "$BINARY" ] || [ -f "$BINARY" ] || { echo "--binary: no file at $BINARY" >&2; exit 2; }
# Names the node a registration creates. A token belongs to a node that already
# has a name, which the panel changes; silently dropping the flag there would
# read as a rename that never happened.
[ -z "$NAME" ] || [ -z "$TOKEN" ] ||
	{ echo "--name applies only with --register; rename an existing node in the panel" >&2; exit 2; }
# A setting of this machine, kept by a rerun without the flag for the reason
# given for --iface below: the batch command carries none at the default. It is
# read back from the service definition the last install wrote; a first install
# takes 1.
if [ -z "$INTERVAL" ]; then
	INTERVAL=$(cat "$UNIT_FILE" "$RC_FILE" 2>/dev/null | sed -n \
		-e 's/^ExecStart=.* --interval \([0-9][0-9]*\).*/\1/p' \
		-e 's/^command_args="--interval \([0-9][0-9]*\).*/\1/p' | tail -n 1)
	if [ -n "$INTERVAL" ]; then info "保留上次安装的 --interval $INTERVAL"; else INTERVAL=1; fi
fi
case "$INTERVAL" in "" | *[!0-9]*) echo "interval must be an integer from 1 to 3600" >&2; exit 2 ;; esac
[ "$INTERVAL" -ge 1 ] && [ "$INTERVAL" -le 3600 ] || { echo "interval must be from 1 to 3600" >&2; exit 2; }
# Which interfaces carry this machine's traffic is known only on the machine,
# and the batch command a fleet shares cannot carry one value per machine. A
# rerun without --iface, the documented upgrade, therefore keeps the value in
# the env file; --iface '' clears it.
#
# A kept value is written back as found, the last assignment being the one
# systemd and OpenRC apply: root wrote it, both already read it, and a hand edit
# with quotes must not block every later upgrade. A value given here is held to
# what the agent accepts -- full names separated by commas, each optionally led
# by one `-` -- since the agent refuses anything else at startup and would
# restart forever while this script reported success. The character set also
# keeps it inert where OpenRC sources the file as shell.
if [ -z "$IFACE_SET" ]; then
	IFACE=$(sed -n 's/^MONITOR_IFACE=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	[ -z "$IFACE" ] || info "保留上次安装的 --iface $IFACE"
else
	case ",$IFACE," in
	*[!A-Za-z0-9._,-]* | *,-,* | *,--*)
		echo "--iface takes full interface names separated by commas, each optionally led by -, not: $IFACE" >&2
		exit 2
		;;
	esac
fi
# A bare host implies TLS, matching the upgrade the agent's ws_url() performs,
# and the same reversal under --insecure where the hub has no TLS to upgrade to.
# Without this the two diverge: the agent would dial wss:// while curl below
# defaults a scheme-less URL to http://, fetching over plaintext the binary about
# to run as root.
if [ -n "$INSECURE" ]; then SCHEME=http; else SCHEME=https; fi
# The scheme in lowercase, as every check below matches it: a hand-typed
# HTTP:// would otherwise pass the plaintext refusal.
lower_scheme() { printf '%s://%s' "$(printf '%s' "${1%%://*}" | tr 'A-Z' 'a-z')" "${1#*://}"; }
case "$SERVER" in
*://*) SERVER=$(lower_scheme "$SERVER") ;;
*) SERVER="$SCHEME://$SERVER" ;;
esac
# The agent already refuses plaintext ws:// to a remote hub, since the token
# would travel in the clear. The same address fetches the binary about to run as
# root here, so the same rule applies: over plain HTTP anyone on the path can
# substitute a binary of their own.
#
# --insecure overrides both halves for a hub reached at ip:port with no TLS in
# front, and says so explicitly: this is the one step of the install that cannot
# be corrected afterwards, because a substituted binary is already running as
# root by then.
#
# The test applies to the host alone, with scheme, port and path removed, and
# matches an address rather than a prefix: `127.evil.com` is a registered name
# resolving wherever its owner points it, and reading it as loopback would hand
# this plaintext channel to that owner.
HOST="${SERVER#*://}"
HOST="${HOST%%/*}"
# RFC 3986 places userinfo before the host, so `127.0.0.1:28080@evil.example.com`
# leaves a loopback address where the test below looks while curl, which parses
# the URL correctly, fetches from the owner of that name -- over plain HTTP, with
# the bytes installed 0755 and started as root a few lines below. A hub address
# never requires userinfo; the agent's own ws_url rejects it as well.
case "$HOST" in
*@*) echo "server URL must not contain '@': the host is whatever follows it" >&2; exit 2 ;;
esac
case "$HOST" in
"["*) HOST="${HOST#\[}"; HOST="${HOST%%]*}" ;;
*) HOST="${HOST%%:*}" ;;
esac
# A full dotted quad in 127/8 and nothing shorter, matching what the agent's
# is_loopback() accepts, since Rust's IpAddr parser accepts nothing shorter
# either -- `127.1` is a name to it, not an address. The two must agree, or this
# installs over plaintext against a hub the agent then refuses to dial: the unit
# is written, the service started, and it crash-loops on RestartSec while this
# script has reported success.
#
# The first arm excludes anything containing a letter, which is a registered name
# however it begins, and anything with more than four components, which is not an
# address.
case "$HOST" in
localhost | ::1) LOCAL=1 ;;
*[!0-9.]* | *.*.*.*.*) LOCAL="" ;;
127.[0-9]*.[0-9]*.[0-9]*) LOCAL=1 ;;
*) LOCAL="" ;;
esac
case "$SERVER" in
https://*) ;;
http://*)
	if [ -z "$LOCAL" ]; then
		[ -n "$INSECURE" ] || {
			echo "refusing plaintext http:// to a remote hub; use https://, or --insecure if it has no TLS" >&2
			exit 2
		}
		warn "--insecure 将通过未加密的 HTTP 连接远程 Hub"
		echo "         the token and every report travel in the clear" >&2
		[ -n "$BINARY" ] || echo "         and the binary installed below is fetched over the same unverified channel" >&2
	fi
	;;
# Anything else is refused rather than left to curl: ftp:// or the agent's own
# ws:// would fetch the binary in the clear while escaping the test above.
*)
	echo "server URL must start with https:// or http://, not: $SERVER" >&2
	exit 2
	;;
esac
case "$(uname -m)" in
x86_64 | amd64) ARCH=x86_64; SING_BOX_ARCH=amd64 ;;
aarch64 | arm64) ARCH=aarch64; SING_BOX_ARCH=arm64 ;;
*) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

# The hub relays the binary, so a node need only reach the hub it already talks
# to: an IPv6-only or blocked machine cannot resolve github.com. A hub unable to
# fetch releases itself is configured with a GitHub proxy in its own settings,
# which is why none is requested here.
step 1 "安装 monitor-agent"
detail "架构" "$ARCH"
detail "安装位置" "$BIN"
URL="${SERVER%/}/agent/$ARCH"
# Stage beside the destination so the candidate can run even with /tmp
# mounted noexec, and can replace the installed Agent with an atomic rename.
install -d -m 0755 "$ROOT" || fail "cannot create $ROOT"
AGENT_CANDIDATE=$(mktemp "$ROOT/.monitor-agent.XXXXXX") || fail "cannot stage monitor-agent"

# A machine whose link to the hub cannot carry the binary in time installs one
# uploaded beforehand: registration and the service then need only a few small
# requests. It is copied, so the file given is left as it was and may be $BIN
# itself.
if [ -n "$BINARY" ]; then
	echo "installing $BINARY instead of downloading"
	cp "$BINARY" "$AGENT_CANDIDATE"
else
	echo "downloading monitor-agent ($ARCH)"
	# The hub relays four downloads at once and queues the rest for 30 seconds. A
	# batch run on more machines than drain in that time is turned away with 503,
	# which is retried here rather than failing the machine. Any other refusal is
	# final and shown with the hub's own reason, which --fail would discard.
	#
	# A connection cut before any byte arrived is retried too: some networks
	# reset a share of TLS handshakes to a CDN, which a second attempt usually
	# gets through, and such a cut costs about a second. Exit codes 16, 18, 35,
	# 52, 55, 56 and 92 are those cuts, 16 and 92 being their HTTP/2 form. One
	# that breaks off mid-transfer means a link too slow for the binary, where
	# each retry would wait minutes for the same end, so it stops at once; it and
	# cuts that outlast the retries both end with a pointer to --binary. A
	# refused connection, an unresolved name, a bad certificate or the 300 s
	# limit before any reply stop at once as well. The download precedes the
	# registration, so a retry spends nothing.
	TRIES=0
	while :; do
		RC=0 WHY=""
		OUT=$(curl -sSL --max-time 300 -w '%{http_code} %{size_download}' "$URL" -o "$AGENT_CANDIDATE") || RC=$?
		CODE=${OUT% *} GOT=${OUT#* }
		case "$RC:$CODE:$GOT" in
		0:503:*) WHY="the hub is busy relaying to other machines" ;;
		16:*:0 | 18:*:0 | 35:*:0 | 52:*:0 | 55:*:0 | 56:*:0 | 92:*:0) WHY="the connection to the hub was cut" ;;
		*) break ;;
		esac
		[ "$TRIES" -lt 5 ] || break
		TRIES=$((TRIES + 1))
		echo "$WHY; retrying in 5 seconds"
		sleep 5
	done
	if [ "$RC" != 0 ]; then
		# Cut on every try, or broken off after the body began.
		case "$RC:$CODE:${WHY:+cut}" in
		*:cut | 16:200: | 18:200: | 28:200: | 56:200: | 92:200:)
			echo "the link to the hub did not carry the download; upload monitor-agent-$ARCH-unknown-linux-musl from the agent's latest release to this machine and rerun with --binary FILE" >&2 ;;
		esac
		exit 1
	fi
	[ "$CODE" = 200 ] ||
		{ printf 'download failed (HTTP %s): %s\n' "$CODE" "$(head -n 1 "$AGENT_CANDIDATE" | cut -c1-500)" >&2; exit 1; }
fi
# A relay can answer 200 with something other than the program, such as a
# mirror's error page. Checked before the running agent is stopped, so a batch
# run through such a relay leaves each machine on the agent it had, rather than
# on bytes that cannot start while this script reports success.
[ "$(head -c 4 "$AGENT_CANDIDATE")" = "$(printf '\177ELF')" ] ||
	{ echo "${BINARY:-the download} is not a Linux executable: $(head -n 1 "$AGENT_CANDIDATE" | tr -cd '[:print:]' | cut -c1-200)" >&2; exit 1; }
# e_machine, as the hub checks what it relays: a file uploaded for the other
# architecture is refused here, before a key is spent or the old agent stops.
case "$ARCH:$(od -An -tu2 -j18 -N2 "$AGENT_CANDIDATE" | tr -d ' ')" in
x86_64:62 | aarch64:183) ;;
*) echo "${BINARY:-the download} is not built for $ARCH; use monitor-agent-$ARCH-unknown-linux-musl" >&2; exit 1 ;;
esac
chmod 0755 "$AGENT_CANDIDATE" || fail "cannot prepare executable monitor-agent"
success "安装文件已就绪"

# Downloaded before the registration below, because that step spends a node: the
# key returns a token and the panel gains a row, while the env file recording it
# is only written once the binary is in place. A download that fails after
# registering therefore leaves an unusable node behind, and the rerun -- the
# documented way to recover -- registers a second one.
#
# --register exchanges a key for this node's own token, which is what allows one
# command to provision a batch of machines. The key is valid only within the
# window the panel opened and never becomes the credential the agent runs with.
if [ -z "$TOKEN" ]; then
	# Re-running the same command must not add a second node, so the token this
	# machine already holds travels with the key. The hub returns it unchanged
	# while it still opens a node, also after the window has closed; otherwise
	# the request is a new registration, which needs an open window. The env file
	# alone cannot tell a node deleted from the panel, and trusting it would keep
	# a revoked token while this installer reported success.
	#
	# Only for the same hub: a token issued by hub A means nothing to hub B.
	HELD=""
	# An env file written before the scheme was lowercased may hold HTTP://.
	CACHED=$(sed -n 's/^MONITOR_SERVER=//p' "$ENV_FILE" 2>/dev/null || true)
	if [ "$(lower_scheme "${CACHED%/}")" = "${SERVER%/}" ]; then
		HELD=$(sed -n 's/^[[:space:]]*MONITOR_TOKEN=//p' "$ENV_FILE" 2>/dev/null || true)
	fi
    PENDING_TOKEN=$(pending_registration_token)
    [ -z "$PENDING_TOKEN" ] || HELD=$PENDING_TOKEN
	# --name as given, which the hub trims and bounds. The hostname is not sent
	# in its place: it often carries the machine's address or the provider's
	# label, and the name reaches the public page. Without one the hub names
	# the node after its id.
	echo "registering ${NAME:-this machine} with the hub"
	# curl sends no header at all for an empty $HELD. The status follows the body
	# on a line of its own, so a refusal shows the hub's own reason: a closed
	# window, a lockout and a database error share one exit status under --fail.
	# A request that got no response stops here, with curl's own message. The
	# name travels on stdin: as an
	# argument, one beginning with @ would be read as a file to send.
    REGISTER_SINGBOX=0
    [ "$SINGBOX_OPTION" != --sing-box ] || REGISTER_SINGBOX=1
	REPLY=$(printf '%s' "$NAME" | curl -sS --max-time 30 -w '\n%{http_code}' -H "Authorization: Bearer $REGISTER" \
		-H "X-Node-Token: $HELD" -H "X-Install-Singbox: $REGISTER_SINGBOX" --data-binary @- "${SERVER%/}/api/agent/register" 2>/dev/null) || { FAIL_REASON="向 Hub 注册 monitor-agent 失败"; exit 1; }
	CODE=$(printf '%s\n' "$REPLY" | tail -n 1)
	TOKEN=$(printf '%s\n' "$REPLY" | sed '$d')
	if [ "$CODE" != 200 ]; then
		# The hub answers in one line of text. A proxy or CDN in front may answer
		# with a page of HTML instead, of which the first line is enough.
		printf 'registration failed (HTTP %s)\n' "$CODE" >&2
		[ -z "$HELD" ] || warn "如果节点已删除或 token 已重新签发，本机持有的 token 将不再有效"
		exit 1
	fi
	[ -n "$TOKEN" ] || { FAIL_REASON="Hub 响应中没有 token"; fail "$FAIL_REASON"; }
    cache_registration
	if [ "$TOKEN" = "$HELD" ]; then
        # Batch defaults are only for new registrations. Existing nodes retain their saved profile.
		info "此主机已注册，保留当前 token、名称和安装选择"
	elif [ -n "$HELD" ]; then
		warn "旧 token 已不再对应有效节点，本次已注册为新节点；如旧节点仍存在，请在面板删除"
	fi
fi

load_component_profile

API_PORT_HELPER=$AGENT_CANDIDATE
if [ "$INIT" = systemd ]; then
	service_file=$SING_BOX_UNIT
	legacy_service_file=$LEGACY_SING_BOX_UNIT
	legacy_backup=$SING_BOX_UNIT_BACKUP
	owner_marker="ExecStart=$SING_BOX run "
else
	service_file=$SING_BOX_RC
	legacy_service_file=$LEGACY_SING_BOX_RC
	legacy_backup=$SING_BOX_RC_BACKUP
	owner_marker="command=\"$SING_BOX\""
fi
owns_singbox_service() {
	[ ! -L "$1" ] && [ -f "$1" ] && grep -Fq "$owner_marker" "$1"
}
if [ "$SINGBOX_OPTION" = --sing-box ]; then
	probe_status=0
	"$AGENT_CANDIDATE" internal supports-sb-service || probe_status=$?
	case "$probe_status" in
	0) ;;
	2) fail "升级托管 sing-box 需要支持 sb.service 的新版 Agent" ;;
	126 | 127) fail "无法执行 $AGENT_CANDIDATE（退出码 $probe_status），请检查安装目录的执行权限及挂载选项" ;;
	*) fail "无法执行新版 Agent 的兼容性检查（退出码 $probe_status）" ;;
	esac
	if [ "$INIT" = systemd ]; then
		unit_files=$(systemctl list-unit-files --type=service --no-legend --no-pager) ||
			fail "cannot inspect systemd service files"
		if printf '%s\n' "$unit_files" | grep -q '^sb\.service[[:space:]]'; then
			owns_singbox_service "$SING_BOX_UNIT" || fail "sb.service already exists"
		fi
	fi
	if [ -e "$service_file" ] || [ -L "$service_file" ]; then
		owns_singbox_service "$service_file" || fail "service already exists: $service_file"
	fi
	info "checking sing-box V2Ray API port..."
	select_singbox_api_port || fail "$FAIL_REASON"
fi

# Replace the installed executable atomically after validating the candidate.
[ ! -f "$BIN" ] || [ -f "$BIN.old" ] || cp "$BIN" "$BIN.old"
mv -f "$AGENT_CANDIDATE" "$BIN"
AGENT_CANDIDATE=""
API_PORT_HELPER=$BIN
success "monitor-agent binary 安装完成"

# The system package binary is left in place, while the Agent and service use
# this release's self-built binary with V2Ray API support.
SING_BOX_SOURCE=installer
SING_BOX_STATUS=unknown
SING_BOX_VER=""
if [ "$SINGBOX_OPTION" = --sing-box ]; then
step 2 "检查 sing-box"
set_singbox_memory_limit
SING_BOX_SOURCE="installer"
SING_BOX_SYSTEM_PATH=$(command -v sing-box 2>/dev/null || true)
SING_BOX_VER=""
if [ -n "$SING_BOX_SYSTEM_PATH" ]; then
	SING_BOX_VER=$("$SING_BOX_SYSTEM_PATH" version 2>/dev/null | sed -n '1s/.*version[[:space:]]*//p')
	detail "系统 sing-box" "$SING_BOX_SYSTEM_PATH (${SING_BOX_VER:-版本未知})，保留系统包文件"
else
	detail "系统 sing-box" "未安装"
fi

TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/monitor-install.XXXXXX")
SING_BOX_CANDIDATE="$TMP_DIR/sing-box"
SING_BOX_SHA="$TMP_DIR/sing-box.sha256"
SING_BOX_URL="${SERVER%/}/sing-box/$SING_BOX_ARCH"
info "正在检查自构建 sing-box $SING_BOX_VERSION（含 with_v2ray_api）"
curl -fsSL --max-time 60 "$SING_BOX_URL.sha256" -o "$SING_BOX_SHA" || { FAIL_REASON="下载 sing-box 校验和失败"; exit 1; }
EXPECTED_SHA=$(sed -n '1{s/[[:space:]].*//;p;}' "$SING_BOX_SHA" | tr 'A-F' 'a-f')
case "$EXPECTED_SHA" in
	????????????????????????????????????????????????????????????????) ;;
	*) FAIL_REASON="sing-box 校验和格式不正确"; fail "$FAIL_REASON" ;;
esac
case "$EXPECTED_SHA" in *[!0-9a-fA-F]*) FAIL_REASON="sing-box 校验和格式不正确"; fail "$FAIL_REASON" ;; esac
if [ -f "$SING_BOX" ] && [ -x "$SING_BOX" ]; then
	INSTALLED_SING_BOX_SHA=$(sha256sum "$SING_BOX" | awk '{print $1}')
	if [ "$INSTALLED_SING_BOX_SHA" = "$EXPECTED_SHA" ]; then
		SING_BOX_CANDIDATE=$SING_BOX
		info "已安装的 sing-box 校验和匹配，跳过二进制下载"
	fi
fi
if [ "$SING_BOX_CANDIDATE" != "$SING_BOX" ]; then
	info "正在下载自构建 sing-box"
	curl -fsSL --max-time 300 "$SING_BOX_URL" -o "$SING_BOX_CANDIDATE" || { FAIL_REASON="下载自构建 sing-box 失败"; exit 1; }
	ACTUAL_SHA=$(sha256sum "$SING_BOX_CANDIDATE" | awk '{print $1}')
	[ "$ACTUAL_SHA" = "$EXPECTED_SHA" ] || { FAIL_REASON="自构建 sing-box 校验和不匹配"; fail "$FAIL_REASON"; }
fi
chmod 0755 "$SING_BOX_CANDIDATE"
VERSION_OUTPUT=$("$SING_BOX_CANDIDATE" version 2>&1) || { FAIL_REASON="自构建 sing-box binary 无法运行"; fail "$FAIL_REASON"; }
printf '%s\n' "$VERSION_OUTPUT" | grep -F "version $SING_BOX_VERSION" >/dev/null || {
	FAIL_REASON="自构建 sing-box 版本不匹配"
	fail "$FAIL_REASON"
}
printf '%s\n' "$VERSION_OUTPUT" | grep -F "with_v2ray_api" >/dev/null || {
	FAIL_REASON="sing-box binary 不包含 with_v2ray_api"
	fail "$FAIL_REASON"
}
SING_BOX_VER=$(printf '%s\n' "$VERSION_OUTPUT" | sed -n '1s/.*version[[:space:]]*//p')

install -d -m 0755 "$ROOT" "$CONFIG_DIR"

if [ ! -e "$SING_BOX_CONFIG" ] && [ ! -L "$SING_BOX_CONFIG" ]; then
	(
		umask 077
		cat >"$SING_BOX_CONFIG" <<CONFIG
{
  "outbounds": [
    {
      "type": "direct",
      "tag": "direct"
    }
  ]
}
CONFIG
	)
fi
"$BIN" internal set-api-port-in-config "$SING_BOX_CONFIG" "$SINGBOX_API_PORT" || {
	FAIL_REASON="could not set sing-box V2Ray API listen address to 127.0.0.1:$SINGBOX_API_PORT"
	fail "$FAIL_REASON"
}
"$SING_BOX_CANDIDATE" check -c "$SING_BOX_CONFIG" || {
	FAIL_REASON="当前配置不能被自构建 sing-box $SING_BOX_VERSION 校验: $SING_BOX_CONFIG"
	fail "$FAIL_REASON"
}
if [ -e "$SING_BOX" ] && [ -d "$SING_BOX" ]; then
	FAIL_REASON="$SING_BOX 是目录，无法安装 sing-box binary"
	fail "$FAIL_REASON"
fi
if [ "$SING_BOX_CANDIDATE" != "$SING_BOX" ]; then
	SING_BOX_STAGED="$ROOT/.sing-box.$$"
	install -m 0755 "$SING_BOX_CANDIDATE" "$SING_BOX_STAGED"
	mv -f "$SING_BOX_STAGED" "$SING_BOX"
	SING_BOX_STAGED=""
fi
detail "Agent 路径" "$SING_BOX"
detail "版本" "$SING_BOX_VER"
success "自构建 sing-box 安装及配置校验完成"

else
    SING_BOX_SOURCE=skipped
fi
retire_legacy_components

step 3 "初始化系统服务"
if [ "$SINGBOX_OPTION" != --sing-box ] && owns_singbox_service "$service_file"; then
	if [ "$INIT" = systemd ]; then
		systemctl disable --now sb.service || fail "cannot stop sb.service"
	else
		rc-service sb stop || fail "cannot stop sb"
		rc-update del sb default || true
	fi
	rm -f "$service_file" "$SING_BOX"
fi


if [ "$SINGBOX_OPTION" = --sing-box ]; then
if [ "$INIT" = systemd ]; then
	cat >"$SING_BOX_UNIT" <<UNIT
[Unit]
Description=sing-box service
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
${SINGBOX_SYSTEMD_MEMORY_ENV}
ExecStart=$SING_BOX run -c $SING_BOX_CONFIG
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
UNIT
	chmod 0644 "$SING_BOX_UNIT"
else
	cat >"$SING_BOX_RC" <<RC
#!/sbin/openrc-run
description="sing-box service"
${SINGBOX_OPENRC_MEMORY_ENV}
command="$SING_BOX"
command_args="run -c $SING_BOX_CONFIG"
supervisor="supervise-daemon"
respawn_delay=3

depend() {
	need net
}
RC
	chmod 0755 "$SING_BOX_RC"
fi

rm -f "$ROOT/.skip-sing-box"
fi

if owns_singbox_service "$legacy_service_file"; then
	info "迁移 Monitor 托管的旧 sing-box 服务"
	if [ "$INIT" = systemd ]; then
		systemctl disable --now sing-box.service || fail "cannot stop legacy sing-box.service"
	else
		rc-service sing-box stop || fail "cannot stop legacy sing-box"
		rc-update del sing-box default || true
	fi
	if [ -f "$legacy_backup" ]; then
		mv -f "$legacy_backup" "$legacy_service_file"
	else
		rm -f "$legacy_service_file"
	fi
	if [ "$SINGBOX_OPTION" != --sing-box ]; then
		rm -f "$SING_BOX"
	fi
fi


# The token lives in a root-only environment file rather than the unit, keeping
# it out of `systemctl cat` and the world-readable journal. 0600 root is what
# keeps it private, since $ROOT itself is readable and holds the binaries. Set in
# a subshell, because the unit file written below is read by anyone debugging
# with `systemctl cat` and need not be 0600.
# BEGIN agent environment
(
	umask 077
	cat >"$ENV_FILE" <<ENV
MONITOR_SERVER=$SERVER
MONITOR_TOKEN=$TOKEN
ENV
	# An absent port uses the Agent default; an empty value is a startup error.
	if [ "$SINGBOX_OPTION" = --sing-box ]; then
		valid_api_port "$SINGBOX_API_PORT" || fail "invalid SINGBOX_API_PORT"
		printf 'SINGBOX_API_PORT=%s\n' "$SINGBOX_API_PORT" >>"$ENV_FILE"
	fi
	[ -z "$IFACE" ] || printf 'MONITOR_IFACE=%s\n' "$IFACE" >>"$ENV_FILE"
)
# END agent environment
chmod 0600 "$ENV_FILE"
[ "$(pending_registration_token)" != "$TOKEN" ] || rm -f "$REGISTRATION_FILE"

# The new agent is not running. The binary it replaced is put back and started
# again, so a failed upgrade leaves the machine reporting as before; the unit
# and env file just written suit that binary as well, since an upgrade keeps the
# token and the settings. A first install has nothing to put back.
not_started() {
	FAIL_REASON="monitor-agent 未能启动；查看 $1"
	error "$FAIL_REASON"
	[ -f "$BIN.old" ] || exit 1
	mv -f "$BIN.old" "$BIN"
	if [ "$INIT" = openrc ]; then
		rc-service monitor-agent restart >/dev/null 2>&1 || true
	else
		systemctl restart monitor-agent || true
	fi
	warn "已恢复之前的 monitor-agent binary 并尝试重新启动"
	exit 1
}

if [ "$INIT" = openrc ]; then
	cat >"$RC_FILE" <<RC
#!/sbin/openrc-run
description="monitor agent"
command="$BIN"
command_args="--interval $INTERVAL${INSECURE:+ --insecure}"
supervisor="supervise-daemon"
respawn_delay=5
output_log="$LOG_FILE"
error_log="$LOG_FILE"

depend() {
	need net
}

# The token stays in the root-only env file rather than the service script.
start_pre() {
	set -a
	. "$ENV_FILE"
	set +a
}
RC
	chmod 0755 "$RC_FILE"
	success "系统服务定义已初始化"
	step 4 "启动服务"
	if [ "$SING_BOX_SOURCE" = installer ]; then
		rc-update add sb default >/dev/null
		rc-service sb restart || { FAIL_REASON="sing-box 启动失败"; fail "$FAIL_REASON"; }
		rc-service sb status >/dev/null 2>&1 || { FAIL_REASON="sing-box 未能进入运行状态"; fail "$FAIL_REASON"; }
	elif [ "$SING_BOX_SOURCE" != skipped ]; then
		rc-service sb status >/dev/null 2>&1 || warn "sing-box 已安装，但当前未检测到运行状态"
	fi
	rc-update add monitor-agent default >/dev/null
	rc-service monitor-agent restart || not_started "$LOG_FILE"
	# supervise-daemon reports the service started while it respawns an agent
	# that exits at once, so the process itself is what is looked for, inside
	# the respawn delay. pidof rather than pgrep -x, which BusyBox matches
	# against the full path.
	sleep 3
	pidof monitor-agent >/dev/null || not_started "$LOG_FILE"
	rm -f "$BIN.old"
	AGENT_STATUS=running
	SING_BOX_STATUS=unknown
	if [ "$SING_BOX_SOURCE" != skipped ]; then
		if rc-service sb status >/dev/null 2>&1; then SING_BOX_STATUS=running; else SING_BOX_STATUS=not-running; fi
	fi
	success "monitor-agent 安装并启动完成"
	CURRENT_STEP=""
	print_summary
	exit 0
fi

cat >"$UNIT_FILE" <<UNIT
[Unit]
Description=monitor agent
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
EnvironmentFile=$ENV_FILE
ExecStart=$BIN --interval $INTERVAL${INSECURE:+ --insecure}
Restart=always
RestartSec=5
ProtectSystem=full
ReadWritePaths=$CONFIG_DIR
ProtectHome=yes
NoNewPrivileges=yes
RestrictSUIDSGID=yes
PrivateTmp=yes
PrivateDevices=yes
# AF_NETLINK is how getifaddrs(3) obtains this host's own addresses from the
# kernel; without it the agent reports none. AF_UNIX is what if_nametoindex(3)
# opens to read a nameserver such as fe80::1%wlan0 in resolv.conf; without it
# musl skips that nameserver, and when it is the only one every lookup fails
# with "Try again".
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
MemoryMax=64M

[Install]
WantedBy=multi-user.target
UNIT

success "系统服务定义已初始化"
step 4 "启动服务"
if [ "$SING_BOX_SOURCE" = installer ]; then
	systemctl daemon-reload
	systemctl enable sb.service >/dev/null
	systemctl restart sb.service || { FAIL_REASON="sing-box 启动失败"; fail "$FAIL_REASON"; }
	if systemctl is-active --quiet sb.service; then SING_BOX_STATUS=running; else FAIL_REASON="sing-box 未能进入 active 状态"; fail "$FAIL_REASON"; fi
elif [ "$SING_BOX_SOURCE" != skipped ]; then
	if systemctl is-active --quiet sb.service; then SING_BOX_STATUS=running; else SING_BOX_STATUS=not-running; warn "sing-box 已安装，但当前未检测到运行状态"; fi
fi
systemctl daemon-reload
systemctl enable monitor-agent.service >/dev/null
systemctl restart monitor-agent.service || not_started "journalctl -u monitor-agent -n 20"
# Type=simple counts the service started once it is forked, so `restart` above
# succeeds also for one that fails at once -- a user it cannot resolve
# (217/USER), a binary that exits -- and is then restarted every RestartSec.
# Checked inside that window, so a batch run shows the failure on the machine
# where it happened rather than a line reading "installed".
sleep 3
systemctl is-active --quiet monitor-agent.service || not_started "journalctl -u monitor-agent -n 20"
rm -f "$BIN.old"
AGENT_STATUS=running
success "monitor-agent 安装并启动完成"
CURRENT_STEP=""
print_summary
