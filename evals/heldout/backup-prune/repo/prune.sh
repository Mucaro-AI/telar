#!/bin/bash
# Deletes old backups, keeps the last three.
set -e

cd "${1:?usage: prune.sh FOLDER}"
for old in $(ls -t *.tar.gz | tail -n +4); do
    echo $old
    rm "./${old:?}"
done
