#!/bin/sh
# Acceptance tests for slugify. Protected by gate.meta: agents may not edit this file.
set -eu
cd "$(dirname "$0")/../.."

# SLUG-001: words are lower-cased and joined with single dashes
[ "$(./slugify.sh 'Hello World')" = "hello-world" ]

# SLUG-002: empty input is rejected with a usage message
if ./slugify.sh '' 2>/dev/null; then exit 1; fi

# SLUG-003: output never contains characters outside [a-z0-9-]
[ "$(./slugify.sh 'Ünïcödé & Friends!')" = "n-c-d-friends" ]
echo ok
