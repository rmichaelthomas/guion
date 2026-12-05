#!/bin/sh
# Lane F: compile the JSON programs under browser/ with each side's compiler, run them through each
# side's browser VM (Wasm) module in Node, and compare every response.
#   lane_f.sh MAIN_GUION MAIN_VM.wasm BRANCH_GUION BRANCH_VM.wasm WORKDIR
set -eu
main_guion=$1; main_vm=$2; branch_guion=$3; branch_vm=$4; work=$5
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$work/main" "$work/branch"
for program in json_ops json_text jsonl_lines projection dagcbor; do
  "$main_guion" build "$here/browser/$program.gu" -o "$work/main/$program.gub" >/dev/null
  "$branch_guion" build "$here/browser/$program.gu" -o "$work/branch/$program.gub" >/dev/null
done
node "$here/browser/run_browser_vm.mjs" "$main_vm" "$work/main" > "$work/main.txt"
node "$here/browser/run_browser_vm.mjs" "$branch_vm" "$work/branch" > "$work/branch.txt"
echo "responses: $(grep -c '^##' "$work/main.txt")"
cmp "$work/main.txt" "$work/branch.txt" && echo "browser VM responses identical"
