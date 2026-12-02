#!/system/bin/sh
MODDIR=${0%/*}
DATA_DIR="/data/adb/minharness"
BIN="$MODDIR/bin/minharness"
CONFIG="$DATA_DIR/minharness.toml"
LOG="$DATA_DIR/daemon.log"
PIDFILE="$DATA_DIR/daemon.pid"

mkdir -p "$DATA_DIR/trajectories"

# Rotate daemon log if > 5MB
if [ -f "$LOG" ]; then
  LOG_SIZE=$(wc -c < "$LOG" 2>/dev/null || echo 0)
  if [ "$LOG_SIZE" -gt 5242880 ]; then
    mv -f "$LOG" "$LOG.old" 2>/dev/null || : > "$LOG"
  fi
fi

# Wait until Android finishes booting
until [ "$(getprop sys.boot_completed)" = "1" ]; do
  sleep 2
done
sleep 3

if [ ! -x "$BIN" ]; then
  echo "[MinHarness] binary missing at $BIN" >> "$LOG"
  exit 1
fi

# Stop any stale instance tracked by PID file
if [ -f "$PIDFILE" ]; then
  kill "$(cat "$PIDFILE")" 2>/dev/null || true
fi

export MH_TRANSPORT=local
export MH_DATA_DIR="$DATA_DIR/trajectories"

# Launch daemon directly under KernelSU root; respects [server].bind in minharness.toml (default 127.0.0.1:18080) or MH_BIND/MH_PORT
BIND_ARG=""
if [ -n "${MH_BIND:-}" ]; then
  BIND_ARG="--bind $MH_BIND"
elif [ ! -f "$CONFIG" ]; then
  BIND_ARG="--bind 127.0.0.1:18080"
fi
nohup "$BIN" --config "$CONFIG" serve $BIND_ARG >> "$LOG" 2>&1 </dev/null &
PID=$!
echo "$PID" > "$PIDFILE"

# Protect daemon from Android LMKD background kills
echo -900 > "/proc/$PID/oom_score_adj" 2>/dev/null
echo "[MinHarness] started pid=$PID at $(date)" >> "$LOG"
