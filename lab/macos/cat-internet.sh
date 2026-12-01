# Internet faults (category "internet"). Contract: lab/macos/lab.sh. NOT implemented: the lab Mac is the user's own
# and reaches everything over Wi-Fi, so any of them would cut it off. Every inject refuses unless the default route
# leaves through a wired interface (the plan in lab/README-macos.md), and even then says "not implemented".
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_internet() {
  printf 'wifi_off\tWi-Fi radio off\n'
  printf 'service_disabled\tWi-Fi network service disabled\n'
  printf 'service_removed\tWi-Fi network service removed\n'
  printf 'ipv4_off\tIPv4 off on Wi-Fi\n'
  printf 'static_ip_bad\tA foreign fixed address\n'
  printf 'dns_bad\tA dead DNS server\n'
  printf 'proxy_bad\tA dead web proxy\n'
  printf 'pac_bad\tA dead proxy auto-config URL\n'
  printf 'hosts_hijack\tThe hosts file points the probe names elsewhere\n'
  printf 'route_hijack\t0/1 + 128/1 routes to a dead hop\n'
  printf 'pf_block\tA pf anchor blocking all output on Wi-Fi\n'
  printf 'disassociated\tWi-Fi disassociated\n'
}

wifi_dev() { /usr/sbin/networksetup -listallhardwareports 2>/dev/null | awk '/^Hardware Port: Wi-Fi$/{getline; print $2; exit}'; }
default_dev() { /sbin/route -n get default 2>/dev/null | awk '/interface:/{print $2}'; }

# Refuses unless the default route is on a wired interface (so a broken Wi-Fi can't cut the session off).
network_guard() {
  local w d; w=$(wifi_dev); d=$(default_dev)
  if [ -z "$d" ] || [ "$d" = "$w" ]; then echo "refused: the default route is on Wi-Fi (${d:-none}); network faults need a wired Mac" >&2; return 1; fi
  echo "network faults are planned (lab/README-macos.md) but not implemented" >&2; return 1
}

inject_wifi_off() { network_guard; }
inject_service_disabled() { network_guard; }
inject_service_removed() { network_guard; }
inject_ipv4_off() { network_guard; }
inject_static_ip_bad() { network_guard; }
inject_dns_bad() { network_guard; }
inject_proxy_bad() { network_guard; }
inject_pac_bad() { network_guard; }
inject_hosts_hijack() { network_guard; }
inject_route_hijack() { network_guard; }
inject_pf_block() { network_guard; }
inject_disassociated() { network_guard; }
# Nothing is ever injected, so there is nothing to put back.
restore_wifi_off() { :; }
restore_service_disabled() { :; }
restore_service_removed() { :; }
restore_ipv4_off() { :; }
restore_static_ip_bad() { :; }
restore_dns_bad() { :; }
restore_proxy_bad() { :; }
restore_pac_bad() { :; }
restore_hosts_hijack() { :; }
restore_route_hijack() { :; }
restore_pf_block() { :; }
restore_disassociated() { :; }

# Read-only: the default route's interface and Apple's captive-portal probe.
check_internet() {
  local d body ok=false; d=$(default_dev)
  body=$(/usr/bin/curl -s -m 8 http://captive.apple.com/hotspot-detect.html 2>/dev/null)
  [[ $body == *Success* ]] && ok=true
  printf '{"healthy": %s, "default_iface": "%s", "wifi_iface": "%s"}\n' "$ok" "$d" "$(wifi_dev)"
}
