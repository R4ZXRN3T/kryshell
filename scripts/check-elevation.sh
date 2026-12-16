#!/bin/sh
# Warns before building as root: everything cargo writes to target/ would then be
# owned by root, and later builds as the normal user fail. Set ALLOW_ROOT=1 to skip.

[ "$(id -u)" -eq 0 ] || exit 0
[ -z "${ALLOW_ROOT:-}" ] || exit 0

cat >&2 <<EOF
WARNING: You are building as root.
         Files in target/ will be owned by root and later builds as your normal
         user will fail. Run 'make install' without sudo instead, it only asks
         for root when copying the binary.
EOF

if [ -t 0 ]; then
	printf 'Continue anyway? [y/N] ' >&2
	read -r answer || answer=
	case $answer in
	[yY] | [yY][eE][sS]) exit 0 ;;
	*)
		echo 'Aborted.' >&2
		exit 1
		;;
	esac
fi

echo 'Not running interactively, continuing.' >&2
