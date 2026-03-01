#!/usr/bin/env bash
#
# Build mdbook docs and deploy to the pages branch.
#
# Uses git worktree so the pages branch lives at docs/book/.
# mdbook build goes to a temp dir first because mdbook cleans its
# output directory, which would destroy the worktree's .git link.
#
set -euo pipefail
cd "$(dirname "$0")"

DOCS_DIR=docs
WORKTREE=$DOCS_DIR/book
REMOTE=codeberg
BRANCH=pages

# First run: create orphan pages branch if it doesn't exist
if ! git show-ref --quiet refs/heads/$BRANCH; then
    echo "Creating orphan $BRANCH branch..."
    git worktree add --detach "$WORKTREE"
    pushd "$WORKTREE" > /dev/null
    git checkout --orphan $BRANCH
    git reset --hard
    git commit --allow-empty -m "initial pages commit"
    popd > /dev/null
    git worktree remove "$WORKTREE"
fi

# Ensure worktree is set up
if [ ! -f "$WORKTREE/.git" ]; then
    echo "Setting up worktree at $WORKTREE..."
    git worktree add "$WORKTREE" $BRANCH
fi

# Build to a temp directory (mdbook cleans its output dir, which
# would wipe the .git worktree link if we built directly into it)
TMPDIR=$(mktemp -d)
trap 'rm -rf "$TMPDIR"' EXIT
echo "Building mdbook..."
mdbook build "$DOCS_DIR" --dest-dir "$TMPDIR"

# Sync built files into the worktree, preserving .git
rsync -a --delete --exclude .git "$TMPDIR/" "$WORKTREE/"

# Commit and push from the worktree
pushd "$WORKTREE" > /dev/null
git add -A
if git diff --cached --quiet; then
    echo "No changes to deploy."
else
    git commit -m "deploy: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    git push $REMOTE $BRANCH
    echo "Deployed to $BRANCH branch."
fi
popd > /dev/null
