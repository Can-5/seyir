#!/usr/bin/env bash
# Puts the program into ~/.local, without administrator rights.
set -euo pipefail
cd "$(dirname "$0")"
install -Dm755 bin/seyir "$HOME/.local/bin/seyir"
install -Dm755 lib/seyir/libseyir_clock.so "$HOME/.local/lib/seyir/libseyir_clock.so"
echo "seyir is in $HOME/.local/bin. For Claude Code:"
echo "  claude plugin marketplace add Can-5/seyir && claude plugin install seyir@seyir"
