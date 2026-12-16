#!/bin/sh
# Installs or removes the binary and (optionally) its entry in /etc/shells, which chsh
# requires. Privileges are only escalated if a target isn't writable, and only for the
# copy/remove step itself, so target/ stays user-owned.
#
# Usage: install.sh install <source> <bindir> [--register-shell]
#        install.sh uninstall <file> [--register-shell]
#
# --register-shell adds/removes the installed path in /etc/shells. Leave it out when
# staging into a DESTDIR, where the path isn't the final one.
#
# The escalation tool is the first of doas, sudo, run0, pkexec that is installed.
# Set ESCALATE=<tool> to override it.

set -eu

SHELLS_FILE=${SHELLS_FILE:-/etc/shells}
# Absolute, because some escalation tools (e.g. pkexec) change the working directory.
self=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")

# Succeeds if path $1, or its nearest existing parent if it doesn't exist, is writable.
writable() {
	p=$1
	while [ ! -e "$p" ]; do p=$(dirname "$p"); done
	[ -w "$p" ]
}

# Prints the escalation tool needed to write to all given paths, or nothing if they
# are all writable already.
escalation_for() {
	for target in "$@"; do
		writable "$target" && continue

		if [ -n "${ESCALATE:-}" ]; then
			echo "$ESCALATE"
			return 0
		fi
		for tool in doas sudo run0 pkexec; do
			if command -v "$tool" >/dev/null 2>&1; then
				echo "$tool"
				return 0
			fi
		done

		echo "error: no permission to write to $target and none of doas, sudo, run0, pkexec found." >&2
		echo "       Set ESCALATE=<tool> or run as root." >&2
		return 1
	done
}

# Succeeds if $1 is listed in the shells file.
is_registered() {
	[ -f "$SHELLS_FILE" ] && grep -qxF "$1" "$SHELLS_FILE"
}

case ${1:-} in

# --------------------------------------------------
# Unprivileged: figure out what to do, then escalate if needed
# --------------------------------------------------

install)
	src=$2
	file=$3/$(basename "$src")
	shells=
	if [ "${4:-}" = --register-shell ] && [ -f "$SHELLS_FILE" ] && ! is_registered "$file"; then
		shells=$SHELLS_FILE
	fi

	esc=$(escalation_for "$(dirname "$file")" ${shells:+"$shells"})
	echo "Installing $file${esc:+ (using $esc)}..."
	# One invocation, so tools without credential caching (run0, pkexec) only prompt once.
	$esc sh "$self" privileged-install "$src" "$file" "$shells"
	;;

uninstall)
	file=$2
	shells=
	if [ "${3:-}" = --register-shell ] && is_registered "$file"; then
		shells=$SHELLS_FILE
	fi

	esc=$(escalation_for "$(dirname "$file")" ${shells:+"$shells"})
	echo "Removing $file${esc:+ (using $esc)}..."
	$esc sh "$self" privileged-uninstall "$file" "$shells"
	;;

# --------------------------------------------------
# Privileged (internal): do the actual work
# --------------------------------------------------

privileged-install)
	src=$2
	file=$3
	shells=$4
	install -d "$(dirname "$file")"
	install -m 755 "$src" "$file"
	if [ -n "$shells" ]; then
		echo "Adding $file to $shells..."
		# Make sure the new entry starts on its own line.
		[ -z "$(tail -c 1 "$shells")" ] || echo >>"$shells"
		echo "$file" >>"$shells"
	fi
	;;

privileged-uninstall)
	file=$2
	shells=$3
	rm -f "$file"
	if [ -n "$shells" ]; then
		echo "Removing $file from $shells..."
		tmp=$(mktemp)
		# grep exits with 1 if no lines are left, which is fine.
		grep -vxF "$file" "$shells" >"$tmp" || true
		# cat instead of mv keeps the file's owner and permissions.
		cat "$tmp" >"$shells"
		rm -f "$tmp"
	fi
	;;

*)
	echo "usage: $0 install <source> <bindir> [--register-shell]" >&2
	echo "       $0 uninstall <file> [--register-shell]" >&2
	exit 2
	;;
esac
