#!/usr/bin/env bash
# usage: ci/check-layers.sh [repository root]
#
# Dependencies go one way. Every normal, build and optional dependency of a published crate on a
# crate of this repository points to a lower level; dev-dependencies may go anywhere. The levels
# are those of the table in CONTRIBUTING.md, and each row is also checked to be one above the highest crate
# its crate depends on (0 if none). Needs `cargo` and `jq`.
set -euo pipefail

root=${1:-.}
# Rows of the table as "crate level".
table=$(sed -nE 's/^\| *([0-9]+) *\| *\[`([a-z0-9-]+)`\]\(crates\/[a-z0-9-]+\) *\|.*/\2 \1/p' "$root/CONTRIBUTING.md")
metadata=$(cargo metadata --manifest-path "$root/Cargo.toml" --no-deps --locked --format-version 1)

problems=$(jq -r --arg table "$table" '
  [$table | split("\n")[] | select(. != "") | split(" ") | {name: .[0], level: (.[1] | tonumber)}] as $rows
  | ($rows | map({(.name): .level}) | add // {}) as $level
  | [.packages[].name] as $members
  | [.packages[] | select(.publish != [])] as $published
  | ($rows | group_by(.name)[] | select(length > 1) | "\(.[0].name) has more than one row in the CONTRIBUTING.md table"),
    ($rows[] | select(.name as $n | any($published[]; .name == $n) | not)
      | "\(.name) is in the CONTRIBUTING.md table and is not a published crate here"),
    ($published[]
      | .name as $crate
      | $level[$crate] as $own
      | [.dependencies[] | select(.kind != "dev") | select(.name as $n | any($members[]; . == $n))] as $deps
      | if $own == null then "\($crate) has no row in the CONTRIBUTING.md table"
        else
          [$deps[]
            | $level[.name] as $theirs
            | ((if .optional then " [optional]" else "" end) + (if .kind == "build" then " [build]" else "" end)) as $how
            | if $theirs == null then "\($crate) depends on \(.name), which has no level\($how)"
              elif $theirs >= $own then
                "\($crate) (level \($own)) depends on \(.name) (level \($theirs))\($how): a dependency goes to a lower level"
              else empty end] as $wrong
          | ([$deps[] | $level[.name] // empty] | max // -1) as $highest
          | if $wrong != [] then $wrong[]
            elif $own != $highest + 1 then
              "\($crate) is at level \($own) in the CONTRIBUTING.md table; its dependencies put it at level \($highest + 1)"
            else empty end
        end)
' <<<"$metadata")

if [ -n "$problems" ]; then
  echo "$problems" >&2
  exit 1
fi
echo "levels: every dependency goes to a lower level"
