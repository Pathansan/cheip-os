#!/bin/sh
# Download the newest NAME artifact of this branch, or of port/nokia-n9 when
# this branch has none. Asks for the artifact itself: "the last good run" may
# be one that skipped the job, or another workflow, and has no such file.
#
#   GH_TOKEN=... GITHUB_REPOSITORY=owner/repo sh ci-artifact.sh NAME DIR
set -eu
name=$1 dir=$2
for branch in "${GITHUB_REF_NAME:-port/nokia-n9}" port/nokia-n9; do
	run=$(gh api "repos/$GITHUB_REPOSITORY/actions/artifacts?name=$name&per_page=100" |
		jq -r --arg b "$branch" '[.artifacts[] | select((.expired | not) and .workflow_run.head_branch == $b)]
			| sort_by(.created_at) | last | .workflow_run.id // empty')
	[ -n "$run" ] && break
done
[ -n "$run" ] || { echo "no $name artifact on ${GITHUB_REF_NAME:-} or port/nokia-n9" >&2; exit 1; }
echo "$name: run $run ($branch)"
mkdir -p "$dir"
exec gh run download "$run" -R "$GITHUB_REPOSITORY" -n "$name" -D "$dir"
