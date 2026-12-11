#!/usr/bin/env bash
# Audit local feature branches against an integration branch.
#
# Usage:
#   scripts/branch-audit.sh            # compare against master
#   scripts/branch-audit.sh origin/master
#
# Exit status is 0 even when unmerged branches exist: this is an audit, not a
# gate. A branch with ahead=0 is an ancestor of the base and safe to delete
# after confirming its work is in the integration branch (or archived by tag).
set -Eeuo pipefail

ROOT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT_DIR"

BASE=${1:-master}
git fetch --prune origin >/dev/null 2>&1 || true

printf '%-42s %-10s %-6s %-6s\n' "BRANCH" "STATUS" "AHEAD" "BEHIND"
printf '%-42s %-10s %-6s %-6s\n' "------------------------------------------" "----------" "-----" "------"

found=0
for ref in $(git for-each-ref --format='%(refname:short)' refs/heads); do
  case "$ref" in
    master|v1) continue ;;
  esac
  found=1
  ahead=$(git rev-list --count "$BASE..$ref")
  behind=$(git rev-list --count "$ref..$BASE")
  if git merge-base --is-ancestor "$ref" "$BASE"; then
    status=merged
  else
    status=unmerged
  fi
  printf '%-42s %-10s %-6s %-6s\n' "$ref" "$status" "$ahead" "$behind"
done

if [ "$found" -eq 0 ]; then
  echo "(no local feature branches)"
fi

echo
echo "Protected/history branches: master, v1"
echo "Archive tags: $(git tag --list 'archive/*' | tr '\n' ' ')"
