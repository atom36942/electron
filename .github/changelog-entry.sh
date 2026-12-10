#!/bin/sh
# Prints the body of CHANGELOG.md's entry `## <version> (<date>)`: the lines after its heading up to
# the next `## `, the blank lines at its end left out. The release notes of `v<version>` are this text.
# Run from the repo root: `.github/changelog-entry.sh 1.0.0`. Stops when the entry is missing.
set -eu
version="$1"
awk -v heading="## $version (" '
    index($0, heading) == 1 { found = 1; next }
    found && /^## / { exit }
    found { lines[++count] = $0 }
    END {
        if (!found) { print "CHANGELOG.md has no entry \"" heading "\"" > "/dev/stderr"; exit 1 }
        while (count > 0 && lines[count] == "") count--
        for (line = 1; line <= count; line++) print lines[line]
    }
' CHANGELOG.md
