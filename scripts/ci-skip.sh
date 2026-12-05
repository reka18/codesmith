#!/bin/sh
# Whether a pull request's newest commit can skip CI (D103): it is only a
# clean merge of the base branch into a branch whose previous commit
# already passed every required check. Prints "skip" or "run" and a reason
# on stderr; exits 0 either way. Anything it can't establish means "run".
#
#   scripts/ci-skip.sh HEAD BASE_REF
#
# HEAD is the pull request's head commit; BASE_REF the base branch as
# fetched (origin/main). It reads the checks of HEAD's first parent with
# `gh api` (GH_TOKEN and GITHUB_REPOSITORY in the environment), or, for
# tests, from the file CI_SKIP_CHECKS_FILE: lines of "name conclusion".
#
# The required checks are the three CI jobs. A merge whose result differs
# from what git makes on its own (a conflict resolved by hand, or any
# other edit) runs CI, as does every push to main.
set -u

REQUIRED="Linux x86_64
Linux arm64
macOS arm64"

head=${1:-}
base=${2:-}

run() {
  printf 'run\n'
  printf 'ci-skip: running CI: %s\n' "$*" >&2
  exit 0
}

if [ -z "$head" ] || [ -z "$base" ]; then
  run "usage: ci-skip.sh HEAD BASE_REF"
fi
git rev-parse --verify -q "$head^{commit}" >/dev/null || run "unknown head $head"
git rev-parse --verify -q "$base^{commit}" >/dev/null || run "unknown base $base"

parents=$(git rev-list --parents -n 1 "$head" | cut -d' ' -f2-)
# Split on spaces on purpose: one word per parent.
# shellcheck disable=SC2086
set -- $parents
[ $# -eq 2 ] || run "the head commit isn't a merge of two commits"
first=$1
second=$2

# The second parent is the base branch (or an earlier commit on it), and
# the first is the branch's previous commit, not on the base branch.
git merge-base --is-ancestor "$second" "$base" ||
  run "the merged commit isn't on $base"
if git merge-base --is-ancestor "$first" "$base"; then
  run "the branch's previous commit is already on $base"
fi

# The merge is exactly what git makes on its own: no conflicts, no edits.
made=$(git merge-tree --write-tree "$first" "$second" 2>/dev/null) ||
  run "merging $base has conflicts"
made=$(printf '%s\n' "$made" | head -n 1)
have=$(git rev-parse "$head^{tree}")
[ "$made" = "$have" ] || run "the merge commit differs from a clean merge"

# Every required check passed on the branch's previous commit.
if [ -n "${CI_SKIP_CHECKS_FILE:-}" ]; then
  checks=$(cat "$CI_SKIP_CHECKS_FILE") || run "can't read $CI_SKIP_CHECKS_FILE"
else
  [ -n "${GITHUB_REPOSITORY:-}" ] || run "no GITHUB_REPOSITORY"
  checks=$(gh api "repos/$GITHUB_REPOSITORY/commits/$first/check-runs?per_page=100" \
    -q '.check_runs[] | "\(.name) \(.conclusion)"' 2>/dev/null) ||
    run "can't read the checks of $first"
fi
old_ifs=$IFS
IFS='
'
for name in $REQUIRED; do
  printf '%s\n' "$checks" | grep -Fqx "$name success" ||
    { IFS=$old_ifs; run "\"$name\" didn't pass on $first"; }
done
IFS=$old_ifs

printf 'skip\n'
printf 'ci-skip: skipping: %s is a clean merge of %s into %s, which passed every required check\n' \
  "$head" "$second" "$first" >&2
