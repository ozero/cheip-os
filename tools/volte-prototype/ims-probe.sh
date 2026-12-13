# opens the "ims" connection beside the data one, shows what came back (addresses masked), removes it
red(){ sed -E 's/([0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F:]*/<ipv6>/g; s/[0-9]{1,3}(\.[0-9]{1,3}){3,}/<ipv4>/g; s/[0-9]{11,}/<num>/g'; }
M=$(mmcli -L | sed -n 's,.*/Modem/\([0-9]*\).*,\1,p' | head -1)
echo "modem $M"; mmcli -m $M -K | grep -E "state |operator-code|registration|packet-service" 
B0=$(mmcli -m $M -K | grep bearers.value)
echo "before: $B0"
for T in ipv6 ipv4v6; do
  OUT=$(mmcli -m $M --create-bearer="apn=ims,ip-type=$T" 2>&1); echo "$OUT" | red
  B=$(echo "$OUT" | grep -oE 'Bearer/[0-9]+' | grep -oE '[0-9]+'); [ -z "$B" ] && continue
  echo "== connect $T"; timeout 60 mmcli -b $B --connect 2>&1 | red
  mmcli -b $B -K | grep -E "connected|interface|ip-type|ipv[46]-config|connection-error" | red
  if mmcli -b $B -K | grep -q "status.connected *: yes"; then
    echo "== contrdp"; python3 /tmp/at.py 'AT+CGCONTRDP' 2>&1 | red
    qmicli -p -d /dev/wwan0qmi0 --nas-get-system-info 2>&1 | grep -iE "ims voice"
    mmcli -b $B --disconnect 2>&1 | red; mmcli -m $M --delete-bearer=$B 2>&1 | red; break
  fi
  mmcli -m $M --delete-bearer=$B 2>&1 | red
done
echo "== after"; mmcli -m $M -K | grep -E "bearers.value|generic.state "; ping -c2 -W3 -I wwan0 1.1.1.1 | tail -2
