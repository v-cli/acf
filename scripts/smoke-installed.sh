#!/usr/bin/env bash
# Exercise an already installed binary, outside the source tree. jq is used by
# this test harness only. The product runs with an empty executable search path.
set -euo pipefail
bin=$(realpath "${1:?usage: smoke-installed.sh /path/to/acf [/path/to/sample-crate]}")
sample=${2:-}
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/project"
if [[ -n $sample ]]; then
  cp -- "$sample/Cargo.toml" "$sample/README.md" "$scratch/project/"
else
  printf '[package]\nname="sample"\n' > "$scratch/project/Cargo.toml"
  printf 'Build example.\n' > "$scratch/project/README.md"
fi
printf 'original user instructions\r\n' > "$scratch/project/AGENTS.md"
cp "$scratch/project/AGENTS.md" "$scratch/agents.before"
cd "$scratch/project"
export ACF_DATA_HOME="$scratch/data" ACF_CACHE_HOME="$scratch/cache"
acf() { PATH=/nonexistent "$bin" --json "$@"; }
apply() { local token; token=$(acf "$@" | jq -er '.data.preview_token'); acf "$@" --apply "$token" --yes | jq -e '.data.applied' >/dev/null; }
acf capabilities | jq -e '.data | .network == true and .networkByDefault == false and ([.commands[] | select(.requiresNetwork) | [.name, .readOnly]] == [["update --check",true],["update --from",false],["update --online",false],["update --from --migrate-data",false],["update --online --migrate-data",false],["update --from --install-root",false]])' >/dev/null
if acf update >"$scratch/refused"; then exit 1; else test "$?" -eq 2; fi
jq -e '.ok == false and .error.code == "invalid_arguments"' "$scratch/refused" >/dev/null
acf resource skill | jq -e '.data.content | contains("acf resource skill/human-efficient-development --json")' >/dev/null
for name in skill/human-efficient-development skill/human-efficient-development/references/planning.md skill/human-efficient-development/templates/progress.md pi-receipts fact decision experience procedure task run report; do acf resource "$name" | jq -e '.data.content | length > 0' >/dev/null; done
acf doc name --keywords NameRules --created-date 20261114 | jq -e '.data.filename == "79738885-NameRules-20261114.md"' >/dev/null
apply on
acf instructions status | jq -e '.data.block_version == "v10"' >/dev/null
tr -d '\r' < AGENTS.md | grep -Fx '<!-- acf:instructions v10 existing -->' >/dev/null
tr -d '\r' < AGENTS.md | grep -Fx '### Markdown structure and links' >/dev/null
grep -Fq '### New Markdown filenames' AGENTS.md
grep -Fq '99999999 - YYYYMMDD' AGENTS.md
grep -Fq '79738780-20261219-01/' AGENTS.md
grep -Fq '00-RelayRefactor.md' AGENTS.md
grep -Fq '01-ReviewRelayLogic.md' AGENTS.md
grep -Fq 'for `data.frontmatter`, not `data.filename`' AGENTS.md
tr -d '\r' < AGENTS.md | grep -Fx '  status: in-progress (3/9)' >/dev/null
grep -Fq 'next_priority:' AGENTS.md
apply off
acf inspect | jq -e '.data.source_candidates | length >= 2' >/dev/null
acf init | jq -e '.data.init_help | contains("acf init --yes")' >/dev/null
acf init --yes | jq -e '.data.applied and .data.instructions.state == "installed" and ([.data.mount.grants[].path] == [".docs/","README.md","docs/"])' >/dev/null
acf status --runtime | jq -e '.data.mount.state == "active" and .data.host_events == "unknown" and .data.local_overview.state == "missing"' >/dev/null
acf task resolve | jq -e '.data.state == "empty"' >/dev/null
apply node attach --source Cargo.toml --source README.md --source docs/ --source .docs/ --rule AGENTS.md
acf context build --goal build --budget 32768 | jq -e '.data | (.bundle.fragments | any(.source.path == "Cargo.toml")) and (.capability_selection.builtin_skill | .state == "automatic" and (.content | contains("# Human-efficient development")))' >/dev/null
acf context explain --goal build --budget 32768 | jq -e '.data.capability_selection.builtin_skill | .state == "automatic" and (has("content") | not)' >/dev/null
acf context build --goal build --no-auto | jq -e '.data.capability_selection.builtin_skill.state == "disabled"' >/dev/null
share=(memory share-new --kind decision --title 'Test timezone' --keywords SmokeZone --body 'Use UTC for all example timestamps.' --language en)
token=$(acf "${share[@]}" | jq -er '.data.preview_token')
note=$(acf "${share[@]}" --apply "$token" --yes | jq -er '.data.search.source')
context=(context build --goal build --no-auto --project-memory UTC)
acf "${context[@]}" | jq -e '.data.capability_selection.project_memory.reason == "no_exact_grants"' >/dev/null
apply node attach --source Cargo.toml --source README.md --source docs/ --source .docs/ --rule AGENTS.md --source "$note"
acf "${context[@]}" | jq -e --arg note "$note" '.data.capability_selection.project_memory | .state == "explicit" and (.items | length == 1 and .[0].path == $note and .[0].status == "candidate")' >/dev/null
apply node attach --source Cargo.toml --source README.md --source docs/ --source .docs/ --rule AGENTS.md
acf "${context[@]}" | jq -e '.data.capability_selection.project_memory.reason == "no_exact_grants"' >/dev/null
test -f "$note"
id=$(acf task checkpoint --yes --goal 'check manifest' --source Cargo.toml --next 'review installed artifact' | jq -er '.data.task_id')
acf task resolve | jq -e --arg id "$id" '.data.state == "available" and .data.record.task_id == $id' >/dev/null
acf index refresh --yes >/dev/null
rm -rf -- "$ACF_CACHE_HOME"
printf '\n# fixture change\n' >> Cargo.toml
acf task resume "$id" | jq -e '.data.needs_review and .data.source_review[0].state == "changed"' >/dev/null
acf task resolve | jq -e '.data.state == "needs_review" and (.data | has("record") | not)' >/dev/null
apply node detach
acf instructions status | jq -e '.data.state == "installed"' >/dev/null
apply off
cmp "$scratch/agents.before" AGENTS.md
test -f .acf/node.toml
printf '%s\n' 'Installed artifact OK: embedded resources, document naming, project instructions, init/attach, context, checkpoint/drift, cache independence, detach.'
