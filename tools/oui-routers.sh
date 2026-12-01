#!/bin/sh
# Wireshark manuf -> "Vendor HEX HEX ..." lines, router makers only (crates/core/src/router_oui.txt). IEEE's own CSV
# refuses scripted downloads; Wireshark mirrors it:
#   curl -sLo manuf https://www.wireshark.org/download/automated/data/manuf
#   sh tools/oui-routers.sh manuf | sort > crates/core/src/router_oui.txt
grep -v '^#' "$1" | awk -F'\t' '
{ gsub(/ +$/,"",$1); gsub(/ +$/,"",$2); if (length($1)!=8) next; p=$1; gsub(":","",p); s=$2; v="";
  if (s ~ /^(AVM|AvmElectroni)/) v="AVM";
  else if (s ~ /^(zte|ZTec)$/) v="ZTE";
  else if (s ~ /^HuaweiTechno/) v="Huawei";
  else if (s ~ /^(Commscope|CommScope|Arris)$/) v="CommScope";
  else if (s ~ /^SagemcomBroa/) v="Sagemcom";
  else if (s ~ /^(FiberhomeTel|FiberHomeDig)/) v="FiberHome";
  else if (s ~ /^(TpLinkTechno|TPLink)$/) v="TP-Link";
  else if (s ~ /^eero$/) v="eero";
  else if (s ~ /^(Vantiva|Technicolor)/) v="Technicolor";
  else if (s ~ /^ASUSTekCOMPU/) v="ASUS";
  else if (s ~ /^Arcadyan/) v="Arcadyan";
  else if (s ~ /^Netgear$/) v="Netgear";
  else if (s ~ /^ZyxelCommuni/) v="Zyxel";
  else if (s ~ /^AskeyCompute/) v="Askey";
  else if (s ~ /^Ubiquiti$/) v="Ubiquiti";
  else if (s ~ /^HitronTechno/) v="Hitron";
  else if (s ~ /^Routerboardc/) v="MikroTik";
  else if (s ~ /^MitraStarTec/) v="MitraStar";
  else if (s ~ /^Sercomm/) v="Sercomm";
  else if (s ~ /^TendaTechnol/) v="Tenda";
  else if (s ~ /^DrayTek/) v="DrayTek";
  else if (s ~ /^Linksys/) v="Linksys";
  if (v != "") a[v] = a[v] " " p }
END { for (v in a) print v a[v] }'
