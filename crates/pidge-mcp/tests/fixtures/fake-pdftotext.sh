#!/bin/sh
# Stands in for poppler's pdftotext in pidge-mcp's tests. Called as
# `pdftotext -layout -enc UTF-8 -q <file> -`: prints the file's lines after
# the first, widely spaced the way -layout does. A file whose second line is
# `scan` has no text, like a scanned page.
file="$5"
if [ "$(sed -n 2p "$file")" = "scan" ]; then
  exit 0
fi
sed 1d "$file" | sed 's/ = /                    /'
printf '\f'
