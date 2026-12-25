#!/usr/bin/env bash
# usage: ci/fetch-syntax.sh <output file>
#
# Fetches the site's `data/sfz/syntax.yml` (sfz/sfz.github.io, CC0) at the revision in
# `ci/sfz-revision`.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
revision=$(cat "$here/sfz-revision")
curl --fail --silent --show-error --location --retry 5 --retry-delay 5 --output "$1" \
  "https://raw.githubusercontent.com/sfz/sfz.github.io/$revision/data/sfz/syntax.yml"
