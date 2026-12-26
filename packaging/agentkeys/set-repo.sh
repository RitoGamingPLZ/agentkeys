#!/bin/sh
# Replace the OWNER/agentkeys placeholder with the real GitHub repository.
# Run once, from anywhere: sh packaging/agentkeys/set-repo.sh yourname/agentkeys
set -eu
repo=${1:?usage: set-repo.sh owner/name}
printf '%s' "$repo" | grep -Eqx '[A-Za-z0-9-]+/[A-Za-z0-9._-]+' || { echo "not owner/name: $repo" >&2; exit 1; }
cd "$(dirname "$0")/../.."
lower=$(printf '%s' "$repo" | tr '[:upper:]' '[:lower:]')
owner=${lower%%/*}
for f in README.md app/README.md install-agentkeys.sh install-agentkeys.ps1 \
	Casks/agentkeys.rb bucket/agentkeys.json; do
	# owner/agentkeys/agentkeys is Homebrew's short form, always lower case.
	sed -e "s|owner/agentkeys/agentkeys|$owner/${lower#*/}/agentkeys|g" \
		-e "s|OWNER/agentkeys|$repo|g" "$f" >"$f.new"
	cat "$f.new" >"$f"
	rm "$f.new"
done
echo "done. Check with: git diff"
