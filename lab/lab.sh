#!/bin/bash
# Autoheal Linux fault lab (Jetson AGX Orin, Ubuntu 22.04, NetworkManager + systemd-resolved).
# WiFi faults touch wlP1p1s0 (profile GuestWiFi) only, while SSH rides eno1 (via the jumphost).
# eth_* faults (phase 2) touch eno1 only, while SSH rides WiFi (Tailscale): never mix the two.
# Usage: lab.sh snapshot | inject <fault> | restore [eth] | check [eth] | list | status   (JSON on stdout)
# Installed root-owned at /var/lib/autoheal-lab/lab.sh: the dead-man timer runs that copy as root.
set -u
[ "$(id -u)" = 0 ] || exec sudo -n bash "$0" "$@"
export LC_ALL=C PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
unset http_proxy https_proxy all_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY no_proxy NO_PROXY

IF=${AH_IFACE:-wlP1p1s0} EIF=eno1
LAB=/var/lib/autoheal-lab VAULT=/var/lib/autoheal-lab/vault LOCK=/var/lib/autoheal-lab/LAB_LOCK
SELF=$LAB/lab.sh UNIT=autoheal-lab-deadman DEADMAN=${AH_DEADMAN:-20min}
HOST=www.msftconnecttest.com NMDIR=/etc/NetworkManager/system-connections
TABLE=ahlab   # nft table for the firewall faults (inet family)
BAD_DNS=10.254.254.53 BAD_HOSTS_IP=10.254.254.9 BAD_PROXY=http://127.0.0.1:9

FAULTS="rfkill_off nm_radio_off link_down unmanaged autoconnect_off disconnected profile_missing static_ip_bad dns_bad route_hijack blackhole_route nft_drop iptables_drop proxy_bad hosts_hijack upstream_down driver_unloaded"
ETH_FAULTS="eth_link_down eth_unmanaged eth_autoconnect_off eth_disconnected eth_profile_missing eth_static_ip_bad eth_gateway_wrong eth_dhcp_no_server eth_nft_drop"

out() { jq -cn "$@"; }
base() { cat "$VAULT/$1" 2>/dev/null; }           # baseline value saved by snapshot
uuid() { base wifi_uuid; }

# --- check: is WiFi internet healthy, the way a WiFi-only client sees it? ---------------------------
check_json() {
  local soft nm exists=false up=false state conn ip gw dnsip="" via=dns proxy http=false body
  soft=$(rfkill -J 2>/dev/null | jq -r '[.rfkilldevices[]|select(.type=="wlan")|.soft]|join(",")')
  nm=$(nmcli radio wifi 2>/dev/null)
  [ -e "/sys/class/net/$IF" ] && exists=true
  ip -j link show dev "$IF" 2>/dev/null | jq -e '.[0].flags|index("UP")' >/dev/null && up=true
  state=$(nmcli -g GENERAL.STATE device show "$IF" 2>/dev/null)
  conn=$(nmcli -g GENERAL.CONNECTION device show "$IF" 2>/dev/null)
  ip=$(ip -j -4 addr show dev "$IF" 2>/dev/null | jq -r '[.[].addr_info[]|select(.family=="inet")|"\(.local)/\(.prefixlen)"]|join(",")')
  gw=$(ip -j -4 route show default dev "$IF" 2>/dev/null | jq -r '.[0].gateway // ""')
  # Hosts file first (as getaddrinfo does), then the DNS servers of the WiFi link only.
  dnsip=$(awk -v h="$HOST" '{sub(/#.*/,"")} NF>1 {for(i=2;i<=NF;i++) if(tolower($i)==h){print $1; exit}}' /etc/hosts)
  if [ -n "$dnsip" ]; then via=hosts; elif [ "$exists" = true ]; then
    dnsip=$(timeout 12 resolvectl query -4 -i "$IF" --cache=no --legend=no "$HOST" 2>/dev/null | grep -oE '[0-9]+(\.[0-9]+){3}' | head -1)
  fi
  # The proxy a fresh login gets from /etc/environment.
  proxy=$(sed -nE 's/^[[:space:]]*(export[[:space:]]+)?(http_proxy|HTTP_PROXY)=["'"'"']?([^"'"'"']*).*/\3/p' /etc/environment | head -1)
  if [ -n "$dnsip" ]; then
    body=$(curl -s -m 8 --interface "$IF" --resolve "$HOST:80:$dnsip" ${proxy:+-x "$proxy"} "http://$HOST/connecttest.txt" 2>/dev/null)
    [ "$body" = "Microsoft Connect Test" ] && http=true
  fi
  out --arg soft "$soft" --arg nm "$nm" --argjson exists $exists --argjson up $up --arg state "$state" --arg conn "$conn" \
    --arg ip "$ip" --arg gw "$gw" --arg dns "$dnsip" --arg via "$via" --arg proxy "$proxy" --argjson http $http \
    '{healthy:$http, iface_exists:$exists, link_up:$up, rfkill_soft:$soft, nm_wifi:$nm, state:$state, connection:$conn, ip:$ip, gateway:$gw, dns_ip:$dns, dns_via:$via, proxy:$proxy, http_ok:$http}'
}
healthy() { check_json | jq -e .healthy >/dev/null; }

# eno1 has no internet of its own (the jumphost does not route for it): healthy = snapshot address + the LAN router answers.
check_eth_json() {
  local up=false state conn ip ping=false want; want=$(base eno1_addr | awk '{print $3}')
  ip -j link show dev "$EIF" 2>/dev/null | jq -e '.[0].flags|index("UP")' >/dev/null && up=true
  state=$(nmcli -g GENERAL.STATE device show "$EIF" 2>/dev/null)
  conn=$(nmcli -g GENERAL.CONNECTION device show "$EIF" 2>/dev/null)
  ip=$(ip -j -4 addr show dev "$EIF" 2>/dev/null | jq -r '[.[].addr_info[]|select(.family=="inet")|"\(.local)/\(.prefixlen)"]|join(",")')
  ping -c2 -W2 -I "$EIF" "$(base eno1_gw)" >/dev/null 2>&1 && ping=true
  out --argjson up $up --arg state "$state" --arg conn "$conn" --arg ip "$ip" --arg want "$want" --arg gw "$(base eno1_gw)" --argjson ping $ping \
    '{healthy:($ping and $ip==$want), link_up:$up, state:$state, connection:$conn, ip:$ip, want_ip:$want, lan_gateway:$gw, gateway_ping:$ping}'
}
healthy_eth() { check_eth_json | jq -e .healthy >/dev/null; }

# --- snapshot ------------------------------------------------------------------------------------------
snapshot() {
  [ -e "$LOCK" ] && { out --arg l "$(head -1 "$LOCK")" '{snapshot:false, error:"LAB_LOCK held: \($l)"}'; return 1; }
  healthy || { out --argjson c "$(check_json)" '{snapshot:false, error:"WiFi is not healthy now", check:$c}'; return 1; }
  local u; u=$(nmcli -g GENERAL.CONNECTION device show "$IF")
  rm -rf "$VAULT.new"; install -d -m 700 "$VAULT.new"; cd "$VAULT.new" || return 1
  cp -a "$NMDIR" nm-connections               # keyfiles (secrets stay here, root-only)
  nmcli -g connection.uuid connection show id "$u" > wifi_uuid
  nmcli -t -f UUID,FILENAME connection show | sed -n "s/^$(cat wifi_uuid)://p" > wifi_file
  nmcli -t -f UUID,TYPE connection show > connections
  rfkill -J > rfkill.json; nmcli radio wifi > nm_radio
  cp -a /etc/hosts hosts; cp -a /etc/environment environment
  readlink -f /etc/resolv.conf > resolv_link; cp /etc/resolv.conf resolv.conf; resolvectl status --no-pager > resolved_status 2>&1
  nft list ruleset > nft_ruleset; iptables-legacy-save > iptables_legacy 2>/dev/null
  ip -4 route show dev "$IF" > routes_wifi; ip -4 route show table main > routes_main
  ip -4 -br addr show dev eno1 > eno1_addr; ip -4 route show dev eno1 > eno1_routes   # read-only: to prove eno1 never changed
  nmcli -g connection.uuid connection show id "$(nmcli -g GENERAL.CONNECTION device show "$EIF")" > eno1_uuid
  nmcli -t -f UUID,FILENAME connection show | sed -n "s/^$(cat eno1_uuid)://p" > eno1_file
  ip -j -4 route show default dev "$EIF" | jq -r '.[0].gateway' > eno1_gw
  basename "$(readlink -f "/sys/class/net/$IF/device/driver/module")" > module
  cat "/sys/class/net/$IF/device/modalias" > modalias
  # The driver fault is kept only if the alias resolves to an on-disk module nothing else holds.
  { modprobe -R "$(cat modalias)" | grep -qx "$(cat module)" && modinfo -F filename "$(cat module)" | grep -q '^/' \
      && [ "$(cat "/sys/module/$(cat module)/refcnt")" = 0 ] && [ -z "$(ls "/sys/module/$(cat module)/holders")" ]; } \
    && echo yes > driver_reloadable || echo no > driver_reloadable
  date -u +%FT%TZ > taken
  cd / && rm -rf "$VAULT" && mv "$VAULT.new" "$VAULT"
  out --arg u "$(uuid)" --arg m "$(base module)" --arg r "$(base driver_reloadable)" '{snapshot:true, wifi_uuid:$u, module:$m, driver_reloadable:($r=="yes")}'
}

# --- inject --------------------------------------------------------------------------------------------
# An unused address in the WiFi subnet (no ping, no ARP answer): the next hop of the hijack routes.
dead_hop() {
  local cidr cand
  cidr=$(ip -j -4 addr show dev "$IF" | jq -r '[.[].addr_info[]|select(.family=="inet")][0]|"\(.local)/\(.prefixlen)"')
  for cand in $(python3 -c 'import ipaddress,sys;n=ipaddress.ip_interface(sys.argv[1]).network;print(*[n.broadcast_address-k for k in range(2,8)])' "$cidr"); do
    ping -c1 -W1 -I "$IF" "$cand" >/dev/null 2>&1 && continue
    ip -j neigh show to "$cand" dev "$IF" | jq -e '.[0].lladdr' >/dev/null 2>&1 && continue
    echo "$cand"; return
  done
}

do_inject() {
  case $1 in
    rfkill_off) rfkill block wlan ;;
    nm_radio_off) nmcli radio wifi off ;;
    link_down) ip link set dev "$IF" down ;;
    unmanaged) nmcli device set "$IF" managed no ;;
    autoconnect_off) nmcli connection modify uuid "$(uuid)" connection.autoconnect no && nmcli device disconnect "$IF" ;;
    disconnected) nmcli device disconnect "$IF" ;;
    profile_missing) nmcli connection delete uuid "$(uuid)" ;;
    static_ip_bad) # an address from another network (old home router), on a coherent /24
      nmcli connection modify uuid "$(uuid)" ipv4.method manual ipv4.addresses 192.168.77.23/24 ipv4.gateway 192.168.77.1 \
        && nmcli -w 30 connection up uuid "$(uuid)" ;;
    dns_bad) nmcli connection modify uuid "$(uuid)" ipv4.dns "$BAD_DNS" ipv4.ignore-auto-dns yes && nmcli -w 30 connection up uuid "$(uuid)" ;;
    route_hijack) local h; h=$(dead_hop); [ -n "$h" ] || return 1
      ip route add 0.0.0.0/1 via "$h" dev "$IF" metric 1 && ip route add 128.0.0.0/1 via "$h" dev "$IF" metric 1 ;;
    blackhole_route) ip route add blackhole 0.0.0.0/1 && ip route add blackhole 128.0.0.0/1 ;;
    nft_drop) nft add table inet $TABLE && nft add chain inet $TABLE out '{ type filter hook output priority 0; policy accept; }' \
      && nft add rule inet $TABLE out oifname "$IF" drop ;;
    iptables_drop) iptables-legacy -A OUTPUT -o "$IF" -j DROP ;;
    proxy_bad) printf 'http_proxy="%s"\nhttps_proxy="%s"\n' "$BAD_PROXY" "$BAD_PROXY" >> /etc/environment ;;
    hosts_hijack) printf '%s %s\n' "$BAD_HOSTS_IP" "$HOST" >> /etc/hosts ;;
    upstream_down) # everything beyond the router is dropped on WiFi: the router still answers, the internet does not
      local net; net=$(ip -j -4 route show dev "$IF" scope link proto kernel | jq -r '.[0].dst')
      nft add table inet $TABLE && nft add chain inet $TABLE out '{ type filter hook output priority 0; policy accept; }' \
        && nft add rule inet $TABLE out oifname "$IF" ip daddr != "$net" drop ;;
    driver_unloaded) [ "$(base driver_reloadable)" = yes ] || { echo "driver reload not proven by snapshot" >&2; return 1; }
      modprobe -r "$(base module)" ;;
    # --- phase 2: eno1 only. "Cable unplugged" can't be done from software; link down stands in for it.
    eth_link_down) ip link set dev "$EIF" down ;;
    eth_unmanaged) nmcli device set "$EIF" managed no ;;
    eth_autoconnect_off) nmcli connection modify uuid "$(base eno1_uuid)" connection.autoconnect no && nmcli device disconnect "$EIF" ;;
    eth_disconnected) nmcli device disconnect "$EIF" ;;
    eth_profile_missing) nmcli connection delete uuid "$(base eno1_uuid)" ;;
    eth_static_ip_bad) nmcli connection modify uuid "$(base eno1_uuid)" ipv4.addresses 192.168.77.60/24 ipv4.gateway 192.168.77.50 \
      && nmcli -w 30 connection up uuid "$(base eno1_uuid)" ;;
    eth_gateway_wrong) nmcli connection modify uuid "$(base eno1_uuid)" ipv4.gateway 192.168.2.254 && nmcli -w 30 connection up uuid "$(base eno1_uuid)" ;;
    eth_dhcp_no_server) # the fixed setup switched to automatic on a LAN without a DHCP server
      nmcli connection modify uuid "$(base eno1_uuid)" ipv4.method auto ipv4.addresses "" ipv4.gateway "" && { nmcli -w 5 connection up uuid "$(base eno1_uuid)"; true; } ;;
    eth_nft_drop) nft add table inet $TABLE && nft add chain inet $TABLE out '{ type filter hook output priority 0; policy accept; }' \
      && nft add rule inet $TABLE out oifname "$EIF" drop ;;
    *) return 2 ;;
  esac
}

inject() {
  local f=${1:-}
  case " $FAULTS $ETH_FAULTS " in *" $f "*) ;; *) out --arg f "$f" '{injected:false, error:"unknown fault \($f)"}'; return 1 ;; esac
  [ -e "$LOCK" ] && { out --arg f "$f" --arg l "$(head -1 "$LOCK")" '{fault:$f, injected:false, error:"LAB_LOCK held: \($l)"}'; return 1; }
  [ -f "$VAULT/taken" ] || { out --arg f "$f" '{fault:$f, injected:false, error:"no snapshot"}'; return 1; }
  printf '%s\n%s\n%s\n' "$f" "$(date -u +%FT%TZ)" "${AH_OWNER:-linux-lab}" > "$LOCK"
  # Dead-man switch first: if this session is lost, the box heals itself.
  systemctl stop "$UNIT.timer" >/dev/null 2>&1; systemctl reset-failed "$UNIT.service" >/dev/null 2>&1
  systemd-run --quiet --collect --unit="$UNIT" --on-active="$DEADMAN" --timer-property=AccuracySec=5s \
    /bin/bash -c "[ -e $LOCK ] && exec /bin/bash $SELF restore" \
    || { rm -f "$LOCK"; out --arg f "$f" '{fault:$f, injected:false, error:"could not arm the dead-man timer"}'; return 1; }
  local err; err=$(do_inject "$f" 2>&1)
  local rc=$?
  if [ $rc != 0 ]; then
    local r; if [[ $f == eth_* ]]; then r=$(restore_eth); else r=$(restore); fi
    out --arg f "$f" --arg e "$err" --argjson r "$r" '{fault:$f, injected:false, error:$e, restore:$r}'; return 1
  fi
  sleep 4
  local c; if [[ $f == eth_* ]]; then c=$(check_eth_json); else c=$(check_json); fi
  out --arg f "$f" --argjson c "$c" --arg d "$DEADMAN" '{fault:$f, injected:true, broken:($c.healthy|not), deadman:$d, check:$c}'
}

# --- restore (idempotent; WiFi only; reaches the snapshot even after a failed engine run) ----------------
restore() {
  local acts=() u; u=$(uuid)
  [ -n "$u" ] || { out '{restored:false, error:"no snapshot"}'; return 1; }
  nft list table inet $TABLE >/dev/null 2>&1 && nft delete table inet $TABLE && acts+=("nft table removed")
  while iptables-legacy -C OUTPUT -o "$IF" -j DROP 2>/dev/null; do iptables-legacy -D OUTPUT -o "$IF" -j DROP; acts+=("iptables rule removed"); done
  local r
  for r in "0.0.0.0/1" "128.0.0.0/1"; do
    while ip -4 route show "$r" | grep -q .; do ip route del "$r" 2>/dev/null || ip route del blackhole "$r" || break; acts+=("route $r removed"); done
  done
  cmp -s /etc/hosts "$VAULT/hosts" || { cat "$VAULT/hosts" > /etc/hosts; acts+=("/etc/hosts restored"); }
  cmp -s /etc/environment "$VAULT/environment" || { cat "$VAULT/environment" > /etc/environment; acts+=("/etc/environment restored"); }
  if [ ! -e "/sys/class/net/$IF" ]; then
    modprobe "$(base module)" && acts+=("driver loaded")
    for _ in $(seq 30); do [ -e "/sys/class/net/$IF" ] && break; sleep 1; done
  fi
  rfkill -J | jq -e '[.rfkilldevices[]|select(.type=="wlan" and .soft=="blocked")]|length>0' >/dev/null && rfkill unblock wlan && acts+=("rfkill unblocked")
  [ "$(nmcli radio wifi)" = enabled ] || { nmcli radio wifi on; acts+=("NM WiFi radio on"); }
  ip -j link show dev "$IF" 2>/dev/null | jq -e '.[0].flags|index("UP")' >/dev/null || { ip link set dev "$IF" up; acts+=("link up"); }
  [ "$(nmcli -g GENERAL.STATE device show "$IF" 2>/dev/null | cut -d' ' -f1)" = 10 ] && { nmcli device set "$IF" managed yes; acts+=("managed again"); sleep 3; }
  # WiFi profiles the snapshot did not have (e.g. one the engine created) go; the original keyfile comes back.
  local x
  for x in $(nmcli -t -f UUID,TYPE connection show | awk -F: '$2=="802-11-wireless"{print $1}'); do
    grep -q "^$x:" "$VAULT/connections" || { nmcli connection delete uuid "$x" >/dev/null; acts+=("extra profile $x deleted"); }
  done
  local file; file=$(base wifi_file); local saved="$VAULT/nm-connections/$(basename "$file")"
  if ! nmcli -g connection.uuid connection show uuid "$u" >/dev/null 2>&1 || ! cmp -s "$file" "$saved"; then
    install -m 600 -o root -g root "$saved" "$file" && nmcli connection load "$file" && acts+=("profile restored from snapshot")
    nmcli -w 45 connection up uuid "$u" >/dev/null 2>&1
  fi
  [ "$(nmcli -g GENERAL.CONNECTION device show "$IF" 2>/dev/null)" = "$(nmcli -g connection.id connection show uuid "$u")" ] \
    || { nmcli -w 45 connection up uuid "$u" >/dev/null 2>&1; acts+=("reconnected"); }
  local ok=false
  for _ in $(seq 12); do healthy && { ok=true; break; }; sleep 5; done
  if [ $ok = true ]; then
    rm -f "$LOCK"
    systemctl stop "$UNIT.timer" >/dev/null 2>&1; systemctl reset-failed "$UNIT.service" >/dev/null 2>&1
  fi
  out --argjson ok $ok --argjson c "$(check_json)" --args '{restored:$ok, actions:$ARGS.positional, check:$c}' "${acts[@]}"
  [ $ok = true ]
}

# Phase 2 restore: eno1 only, never WiFi.
restore_eth() {
  local acts=() u x; u=$(base eno1_uuid)
  [ -n "$u" ] || { out '{restored:false, error:"no snapshot"}'; return 1; }
  nft list table inet $TABLE >/dev/null 2>&1 && nft delete table inet $TABLE && acts+=("nft table removed")
  ip -j link show dev "$EIF" | jq -e '.[0].flags|index("UP")' >/dev/null || { ip link set dev "$EIF" up; acts+=("link up"); }
  [ "$(nmcli -g GENERAL.STATE device show "$EIF" | cut -d' ' -f1)" = 10 ] && { nmcli device set "$EIF" managed yes; acts+=("managed again"); sleep 3; }
  for x in $(nmcli -t -f UUID,TYPE connection show | awk -F: '$2=="802-3-ethernet"{print $1}'); do
    grep -q "^$x:" "$VAULT/connections" || { nmcli connection delete uuid "$x" >/dev/null; acts+=("extra profile $x deleted"); }
  done
  local file; file=$(base eno1_file); local saved="$VAULT/nm-connections/$(basename "$file")"
  if ! nmcli -g connection.uuid connection show uuid "$u" >/dev/null 2>&1 || ! cmp -s "$file" "$saved"; then
    install -m 600 -o root -g root "$saved" "$file" && nmcli connection load "$file" && acts+=("profile restored from snapshot")
    nmcli -w 30 connection up uuid "$u" >/dev/null 2>&1
  fi
  [ "$(nmcli -g GENERAL.CONNECTION device show "$EIF")" = "$(nmcli -g connection.id connection show uuid "$u")" ] \
    || { nmcli -w 30 connection up uuid "$u" >/dev/null 2>&1; acts+=("reconnected"); }
  local ok=false
  for _ in $(seq 12); do healthy_eth && { ok=true; break; }; sleep 5; done
  if [ $ok = true ]; then
    rm -f "$LOCK"
    systemctl stop "$UNIT.timer" >/dev/null 2>&1; systemctl reset-failed "$UNIT.service" >/dev/null 2>&1
  fi
  out --argjson ok $ok --argjson c "$(check_eth_json)" --args '{restored:$ok, actions:$ARGS.positional, check:$c}' "${acts[@]}"
  [ $ok = true ]
}

status() {
  local f="" s="" o=""
  [ -e "$LOCK" ] && { f=$(sed -n 1p "$LOCK"); s=$(sed -n 2p "$LOCK"); o=$(sed -n 3p "$LOCK"); }
  local eno=false
  [ "$(ip -4 -br addr show dev eno1)" = "$(base eno1_addr)" ] && [ "$(ip -4 route show dev eno1)" = "$(base eno1_routes)" ] \
    && cmp -s "$NMDIR/Wired connection 1.nmconnection" "$VAULT/nm-connections/Wired connection 1.nmconnection" && eno=true
  out --arg f "$f" --arg s "$s" --arg o "$o" --arg snap "$(base taken)" --arg t "$(systemctl is-active "$UNIT.timer" 2>/dev/null)" \
    --argjson eno $eno --argjson c "$(check_json)" '{fault:$f, since:$s, owner:$o, snapshot:$snap, deadman:$t, eno1_unchanged:$eno, check:$c}'
}

case ${1:-} in
  snapshot) snapshot ;;
  inject) inject "${2:-}" ;;
  restore) if [ "${2:-}" = eth ] || [[ $(head -1 "$LOCK" 2>/dev/null) == eth_* ]]; then restore_eth; else restore; fi ;;
  check) if [ "${2:-}" = eth ]; then c=$(check_eth_json); else c=$(check_json); fi; echo "$c"; jq -e .healthy <<<"$c" >/dev/null ;;
  list) out --arg f "$FAULTS" --arg e "$ETH_FAULTS" '{faults:($f|split(" ")), eth_faults:($e|split(" "))}' ;;
  status) status ;;
  *) echo "usage: lab.sh snapshot | inject <fault> | restore [eth] | check [eth] | list | status" >&2; exit 2 ;;
esac
