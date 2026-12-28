#!/bin/bash
# Writes one archive per folder in $DATABASES to $BACKUPS.
set -euo pipefail

: "${DATABASES:=/srv/databases}" "${BACKUPS:=/srv/backup}"

for folder in "$DATABASES"/*/; do
    name=$(basename "$folder")
    target="$BACKUPS/$name-$(date +%Y%m%d-%H%M).tar.gz"
    # Written under another name first, so that a half archive never looks like a backup.
    tar -czf "$target.part" -C "$DATABASES" -- "$name"
    mv -- "$target.part" "$target"
done
