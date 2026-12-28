#!/usr/bin/env bash
# Fetches the Terminal-Bench 2 subset Telar evaluates on into ./tasks (not committed:
# the benchmark asks that its data stay out of training corpora).
#   evals/terminal-bench/fetch.sh && telar eval evals/terminal-bench/tasks -m <model>
# Needs podman or docker to run. Task images are pulled on first use.
set -euo pipefail
cd "$(dirname "$0")"
REPO=https://github.com/harbor-framework/terminal-bench-2
COMMIT=2fd12b88aafdd04a52c298e3940bcb189f9766d6 # 2026-12-21
mapfile -t TASKS < <(grep -v '^#' subset.txt | awk 'NF {print $1}')
rm -rf .src tasks
git init -q .src
git -C .src remote add origin "$REPO"
git -C .src sparse-checkout set --no-cone "${TASKS[@]/#//}"
git -C .src fetch -q --depth 1 --filter=blob:none origin "$COMMIT"
git -C .src checkout -q FETCH_HEAD
mkdir tasks
for t in "${TASKS[@]}"; do mv ".src/$t" tasks/; done
rm -rf .src
echo "fetched ${#TASKS[@]} tasks into $(pwd)/tasks"
