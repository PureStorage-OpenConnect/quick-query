#!/usr/bin/env bash

# Copyright 2026 Everpure
# SPDX-License-Identifier: Apache-2.0

# adds the copyright and license header to all the (commentable) source files of the repo.
# it is idempotent: files that already contain an SPDX-License-Identifier are skipped.
#
# usage: ./tasks/add_license_headers.sh (from the repo root)

set -euo pipefail

COPYRIGHT_LINE="Copyright 2026 Everpure"
SPDX_LINE="SPDX-License-Identifier: Apache-2.0"

# the grok derived patterns get their header from tasks/grok_to_qq_patterns.py
SKIP_RE='^tests/test_patterns/grok/'

# prints the comment prefix for a file, or nothing if the file is not commentable
comment_prefix() {
	case "$1" in
	*.rs | *.ron | *.proto) echo "//" ;;
	*.py | *.sh | *.toml | *.yaml | *.conf | .gitignore | */.gitignore | Makefile | */Makefile) echo "#" ;;
	esac
}

add_header() {
	local file="$1" prefix="$2"
	local header="${prefix} ${COPYRIGHT_LINE}
${prefix} ${SPDX_LINE}"
	local tmp
	tmp="$(mktemp)"
	# rust-script only reads the cargo manifest from the `//!` docs at the top of the script,
	# so the header goes after those docs
	if head -n1 "$file" | grep -q '^#!/usr/bin/env rust-script'; then
		awk -v header="$header" '
			!done && NR > 1 && !/^\/\/!/ && seen { print ""; print header; done = 1 }
			/^\/\/!/ { seen = 1 }
			{ print }
		' "$file" >"$tmp"
	# the header goes after the shebang (`#!`), if there is one
	elif head -n1 "$file" | grep -q '^#!'; then
		{
			head -n1 "$file"
			echo
			echo "$header"
			echo
			# we drop the blank line after the shebang, if any (we add our own)
			tail -n +2 "$file" | sed '1{/^$/d}'
		} >"$tmp"
	else
		{
			echo "$header"
			# rust inner doc comments (`//!`) and RON doc comments (`///`) must not be merged
			# into the header, so we keep a blank line in between
			echo
			cat "$file"
		} >"$tmp"
	fi
	cat "$tmp" >"$file"
	rm -f "$tmp"
	echo "added header to $file"
}

{
	git ls-files
	git ls-files --others --exclude-standard
} | sort -u | while read -r file; do
	[[ -f "$file" ]] || continue
	[[ "$file" =~ $SKIP_RE ]] && continue
	prefix="$(comment_prefix "$file")"
	[[ -n "$prefix" ]] || continue
	grep -q "SPDX-License-Identifier" "$file" && continue
	add_header "$file" "$prefix"
done
