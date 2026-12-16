#!/bin/sh
# The watcher atomically publishes a listening frame before each open.
# Use the default palette if Eww starts independently of the watcher.
RUNTIME="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
FRESH="$RUNTIME/voiceless-overlay.fresh"
FIFO="$RUNTIME/voiceless-overlay.fifo"

fresh="{\"text\":\"聆听中…\",\"width\":116,\"pillbg\":\"rgba(19, 19, 32, 0.93)\",\"pillfg\":\"#f6f3ff\",\"pillborder\":\"#c4b5fd\"}"

while :; do
  cat "$FRESH" 2>/dev/null || printf '%s\n' "$fresh"
  cat "$FIFO" || sleep 1
done
