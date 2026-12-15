#!/bin/sh
# Stands in for `python3 -I render.py` in the folder of a page.
if grep -q SLOW page.html; then sleep 30; fi
if grep -q NOT-A-PDF page.html; then echo nothing > out.pdf; exit 0; fi
{ printf '%%PDF-1.7\nargs: %s\n' "$*"; env; cat page.html pictures.json; } > out.pdf
