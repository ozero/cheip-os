AID=$(qmicli -p -d /dev/wwan0qmi0 --uim-get-card-status 2>/dev/null | grep -A12 "'usim" | grep -oE '([0-9A-F]{2}:){6,}[0-9A-F]{2}' | head -1)
[ -n "$AID" ] && echo "USIM app found" || echo "no AID"
O=$(qmicli -p -d /dev/wwan0qmi0 --uim-open-logical-channel=1,$AID --client-no-release-cid 2>&1); echo "$O" | grep -viE "response|A0:" | head -8
CH=$(echo "$O" | grep -iE "channel" | grep -oE "[0-9]+" | head -1); CID=$(echo "$O" | grep -i "CID:" | grep -oE "[0-9]+")
[ -n "$CH" ] && qmicli -p -d /dev/wwan0qmi0 --uim-close-logical-channel=1,$CH ${CID:+--client-cid=$CID} 2>&1 | tail -2
qmicli -p -d /dev/wwan0qmi0 --uim-get-card-status 2>/dev/null | grep -E "Application type|Application state" 
