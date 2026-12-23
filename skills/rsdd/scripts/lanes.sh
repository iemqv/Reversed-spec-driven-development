#!/usr/bin/env bash
# Git plumbing for running several RSDD tasks in parallel worktrees.
# The user's branch, index and stash are never touched; only `apply` writes to
# their working tree.
set -euo pipefail

die() { echo "lanes: $*" >&2; exit 1; }

usage() {
  cat >&2 <<'USAGE'
usage: lanes.sh snapshot <repo>                  print a commit of HEAD plus uncommitted work
       lanes.sh add <repo> <dir> <commit>        create a detached worktree
       lanes.sh commit <dir> <message>           commit everything in it, print the commit
       lanes.sh merge <dir> <from> <to>          bring the change from..to into it, print the commit
       lanes.sh apply <repo> <base> <commit>     write base..commit to the user's working tree
       lanes.sh remove <repo> <dir>              delete a worktree
USAGE
  exit 2
}

ident=(-c user.name=rsdd -c user.email=rsdd@localhost -c commit.gpgsign=false)

snapshot() {
  local repo index tree
  repo=$(git -C "$1" rev-parse --show-toplevel)
  git -C "$repo" rev-parse -q --verify HEAD >/dev/null || die "the repository has no commits yet"
  # A copy of the index, so that staging everything stays invisible to the user.
  index=$(mktemp)
  cp "$(cd "$repo" && git rev-parse --path-format=absolute --git-path index)" "$index" 2>/dev/null || rm -f "$index"
  GIT_INDEX_FILE=$index git -C "$repo" add -A
  tree=$(GIT_INDEX_FILE=$index git -C "$repo" write-tree)
  rm -f "$index"
  git -C "$repo" "${ident[@]}" commit-tree "$tree" -p HEAD -m "rsdd snapshot"
}

commit() {
  [ -z "$(git -C "$1" ls-files -u)" ] || ! git -C "$1" grep -qE '^(<<<<<<<|>>>>>>>) ' ||
    die "conflict markers are left in $1"
  git -C "$1" add -A
  git -C "$1" "${ident[@]}" commit -q --no-verify --allow-empty -m "$2"
  git -C "$1" rev-parse HEAD
}

merge() {
  local patch
  patch=$(mktemp)
  git -C "$1" diff --binary --full-index "$2" "$3" >"$patch"
  if [ -s "$patch" ] && ! git -C "$1" apply --3way --index "$patch" >&2; then
    rm -f "$patch"
    echo "conflicts in:" >&2
    git -C "$1" diff --name-only --diff-filter=U >&2
    exit 1
  fi
  rm -f "$patch"
  commit "$1" "merge"
}

apply() {
  local repo now touched blocked patch
  repo=$(git -C "$1" rev-parse --show-toplevel)
  now=$(snapshot "$repo")
  touched=$(mktemp) blocked=$(mktemp) patch=$(mktemp)
  git -C "$repo" diff --name-only --no-renames "$2" "$3" | sort >"$touched"
  { git -C "$repo" diff --name-only --no-renames "$2^" "$2"
    git -C "$repo" diff --name-only --no-renames "$2" "$now"; } | sort -u |
    comm -12 - "$touched" >"$blocked"
  if [ -s "$blocked" ]; then
    echo "lanes: nothing was applied; these files hold other uncommitted work:" >&2
    cat "$blocked" >&2
    rm -f "$touched" "$blocked" "$patch"
    exit 1
  fi
  git -C "$repo" diff --binary --full-index "$2" "$3" >"$patch"
  [ ! -s "$patch" ] || git -C "$repo" apply --whitespace=nowarn "$patch"
  cat "$touched"
  rm -f "$touched" "$blocked" "$patch"
}

case "${1-}:$#" in
  snapshot:2) snapshot "$2" ;;
  add:4) git -C "$2" worktree add -q --detach "$3" "$4" ;;
  commit:3) commit "$2" "$3" ;;
  merge:4) merge "$2" "$3" "$4" ;;
  apply:4) apply "$2" "$3" "$4" ;;
  remove:3) git -C "$2" worktree remove --force "$3" ;;
  *) usage ;;
esac
