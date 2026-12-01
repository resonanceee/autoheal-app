# Slow-computer faults (category "slow"). Contract: lab/macos/lab.sh. Everything is bounded so the user's Mac stays
# usable: the hogs run as the user and exit by themselves after 5 minutes, the memory hog takes a quarter of the RAM
# and the disk filler 2 GB. The engine's real bars (under 10% memory left, under max(10 GB, 5%) disk free) would
# need ~13 GB more memory or ~90 GB of filler here, so inject writes lab-only engine knobs to $LAB_STATE/engine.env
# (read with the `lab` cargo feature only) that raise the bar just above what the fault leaves:
# AUTOHEAL_LAB_MEM_LEVEL (kern.memorystatus_level percent) and AUTOHEAL_LAB_DISK_MIN_GB.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"
HOG_S=300 FILL_DIR="$LAB_HOME/Library/Caches/autoheal-lab-fill" FILL_GB=2

faults_slow() {
  printf 'cpu_hog\tOne program spinning on 70%% of the cores (exits by itself after 5 min)\n'
  printf 'memory_hog\tOne program holding a quarter of the RAM in random data (exits by itself after 5 min)\n'
  printf 'disk_full\tA 2 GB filler, 30 days old, in ~/Library/Caches; the engine bar raised above what is left\n'
  printf 'low_power_mode\tLow Power Mode on for AC power (pmset -c)\n'
}

# A tiny C program, compiled once: `autoheal-lab-hog cpu <threads>` spins, `autoheal-lab-hog mem <MB>` holds random
# data (incompressible, so the memory compressor can't shrink it); both exit after HOG_S seconds.
hog_bin() {
  local bin="$LAB_BIN/autoheal-lab-hog"
  if [ ! -x "$bin" ]; then
    mkdir -p "$LAB_BIN" && printf '%s\n' '#include <pthread.h>' '#include <stdlib.h>' '#include <string.h>' '#include <unistd.h>' \
      'static void *spin(void *a){volatile unsigned long x=0;for(;;)x++;return a;}' \
      'int main(int c,char**v){if(c<4)return 2;int n=atoi(v[2]);' \
      ' if(!strcmp(v[1],"cpu")){pthread_t t;for(int i=1;i<n;i++)pthread_create(&t,0,spin,0);alarm(atoi(v[3]));spin(0);}' \
      ' for(int i=0;i<n;i++){char*p=malloc(1<<20);if(!p)return 1;arc4random_buf(p,1<<20);}' \
      ' sleep(atoi(v[3]));return 0;}' \
      | /usr/bin/cc -O1 -x c -o "$bin" - || return 1
  fi
  echo "$bin"
}
hog_pids() { /usr/bin/pgrep -x autoheal-lab-hog -U "$LAB_UID"; }
start_hog() { local b; b=$(hog_bin) || return 1; as_user /bin/bash -c "'$b' $1 $2 $HOG_S </dev/null >/dev/null 2>&1 &"; }
stop_hogs() { hog_pids >/dev/null || return 0; /usr/bin/pkill -x autoheal-lab-hog -U "$LAB_UID" && echo "hog stopped"; }
knob() { echo "$1=$2" >> "$LAB_STATE/engine.env"; }
free_gb() { /bin/df -g /System/Volumes/Data | awk 'NR==2{print $4}'; }
mem_level() { /usr/sbin/sysctl -n kern.memorystatus_level; }

snapshot_slow() {
  /usr/bin/pmset -g custom | awk '/^Battery Power/{s="battery"} /^AC Power/{s="ac"} $1=="lowpowermode"{print s, "lowpowermode", $2}'
  echo "hogs $(hog_pids | wc -l | tr -d ' ')"
  echo "filler $([ -e "$FILL_DIR" ] && echo yes || echo no)"
}

# Healthy: no lab hog at normal priority, no filler, Low Power Mode off on the power source in use.
check_slow() {
  local p ni hog=false lp ok=true
  for p in $(hog_pids); do
    ni=$(/bin/ps -o nice= -p "$p" | tr -d ' ')
    [ "${ni:-0}" -lt 10 ] && hog=true
  done
  lp=$(/usr/bin/pmset -g | awk '$1=="lowpowermode"{print $2}')
  # The user's own Low Power Mode (here: on battery) is not a fault: only one the snapshot didn't have.
  local src=ac; /usr/bin/pmset -g ps | head -1 | grep -q "'Battery Power'" && src=battery
  [ "$lp" = 1 ] && grep -qx "$src lowpowermode 1" "$LAB_STATE/snapshot/slow.txt" 2>/dev/null && lp="1 (user's own, $src)"
  { [ $hog = true ] || [ -e "$FILL_DIR" ] || [ "$lp" = 1 ]; } && ok=false
  printf '{"healthy": %s, "hog_running": %s, "filler": %s, "lowpowermode": "%s", "memory_level": %s, "free_gb": %s}\n' \
    "$ok" "$hog" "$([ -e "$FILL_DIR" ] && echo true || echo false)" "$lp" "$(mem_level)" "$(free_gb)"
}

# Root: the hog must run at nice 0 like an app the user opened, but it inherits the caller's nice (5-10 under agent
# shells, where the engine rightly ignores it) and only root may lower it.
# needs-root
inject_cpu_hog() {
  start_hog cpu $(( $(/usr/sbin/sysctl -n hw.ncpu) * 7 / 10 )) || return 1
  sleep 1; local p; for p in $(hog_pids); do /usr/bin/renice 0 -p "$p" >/dev/null || return 1; done
  sleep 5   # ps %cpu is a decaying average: let it climb past the engine's 50%
}
# A quarter of the RAM (the engine names a program holding >= 20% as the one to quit); refuses if that would leave
# under 20% of memory free.
inject_memory_hog() {
  local before mb; before=$(mem_level); mb=$(( $(/usr/sbin/sysctl -n hw.memsize) / 1048576 / 4 ))
  [ "$before" -ge 45 ] || { echo "only $before% memory free: a quarter more would squeeze the Mac" >&2; return 1; }
  start_hog mem "$mb" || return 1
  # The bar sits just under the level without the hog, so quitting the hog clears it. Refuse if macOS absorbed the
  # hog (paged it out) and the level never went under the bar: memory would read "low" with or without it.
  local bar=$(( before - 5 )) i
  for i in $(seq 60); do [ "$(mem_level)" -lt $(( bar - 3 )) ] && break; sleep 1; done
  [ "$(mem_level)" -lt $(( bar - 3 )) ] || { echo "the hog did not lower memory (level $before -> $(mem_level))" >&2; return 1; }
  knob AUTOHEAL_LAB_MEM_LEVEL "$bar"
}
inject_disk_full() {
  local free; free=$(free_gb)
  [ "$free" -ge 30 ] || { echo "only $free GB free: no filler on this Mac" >&2; return 1; }
  [ ! -e "$FILL_DIR" ] || { echo "$FILL_DIR exists already" >&2; return 1; }
  mkdir -p "$FILL_DIR" && /usr/sbin/mkfile "${FILL_GB}g" "$FILL_DIR/filler.bin" && touch -t "$(date -v-30d +%Y%m%d%H%M)" "$FILL_DIR/filler.bin" || return 1
  knob AUTOHEAL_LAB_DISK_MIN_GB $(( $(free_gb) + 2 ))
}
# needs-root
inject_low_power_mode() {
  /usr/bin/pmset -g custom | awk '/^Battery Power/{s="b"} /^AC Power/{s="c"} $1=="lowpowermode"{print s, $2}' | save_once lowpower
  /usr/bin/pmset -c lowpowermode 1
}

restore_cpu_hog() { stop_hogs; rm -f "$LAB_STATE/engine.env"; }
restore_memory_hog() { stop_hogs; rm -f "$LAB_STATE/engine.env"; }
restore_disk_full() { rm -f "$LAB_STATE/engine.env"; [ -e "$FILL_DIR" ] || return 0; rm -rf "$FILL_DIR" && echo "filler removed"; }
# needs-root
restore_low_power_mode() {
  has_saved lowpower || return 0
  local s v bad=0
  while read -r s v; do /usr/bin/pmset -"$s" lowpowermode "$v" && echo "pmset -$s lowpowermode $v" || bad=1; done <<<"$(saved lowpower)"
  [ $bad = 0 ] && forget lowpower
}
