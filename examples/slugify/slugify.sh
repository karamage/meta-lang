#!/bin/sh
# slugify: turn arbitrary text into a URL slug.
#   ./slugify.sh "Hello, World!"   # => hello-world
set -eu
export LC_ALL=C
if [ "$#" -ne 1 ] || [ -z "$1" ]; then
  echo "usage: slugify.sh TEXT" >&2
  exit 2
fi
printf '%s\n' "$1" \
  | tr '[:upper:]' '[:lower:]' \
  | sed -E 's/[^a-z0-9]+/-/g; s/^-+//; s/-+$//'
