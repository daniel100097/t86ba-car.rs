#!/bin/sh
# One managed station. Never take over a supplicant or access point we did not start.
set -eu
umask 077
dir=/tmp/car-net
ctrl=$dir/ctrl
saved=/etc/car-wifi.conf
if ! mkdir "$dir" 2>/dev/null; then
    [ ! -L "$dir" ] && [ -d "$dir" ] && [ -O "$dir" ] || exit 1
    chmod 700 "$dir"
fi
cli() { wpa_cli -p "$ctrl" -i wlan0 "$@"; }
state() { cli status | sed -n 's/^wpa_state=//p'; }
lan() {
    pidfile=/tmp/car-net/lan.pid
    if [ -s "$pidfile" ]; then
        pid=$(cat "$pidfile")
        case "$pid" in ""|*[!0-9]*) exit 1 ;; esac
        if grep -q 'car-net/lan.pid' "/proc/$pid/cmdline" 2>/dev/null; then
            if [ "$1" = start ]; then echo "Already running"; return 0; fi
            kill "$pid"
        fi
        rm -f "$pidfile"
    fi
    [ "$1" = start ] || return 0
    ip=$(wpa_cli -p /tmp/car-net/ctrl -i wlan0 status | sed -n 's/^ip_address=//p')
    case "$ip" in ""|*[!0-9.]*) echo "No Wi-Fi address" >&2; exit 1 ;; esac
    dropbear -l wlan0 -p "$ip:2222" -D /etc/car-ssh \
        -r /etc/car-ssh/host_ed25519 -P "$pidfile"
    echo "Use CAR_RS_IP=$ip with deploy/ssh/connect or deploy/ssh/update-ui"
}
stop_dhcp() {
    lan stop
    if [ -s "$dir/dhcp.pid" ]; then
        pid=$(cat "$dir/dhcp.pid")
        case "$pid" in
            ""|*[!0-9]*) ;;
            *) if grep -q 'car-net/lease' "/proc/$pid/cmdline" 2>/dev/null; then kill "$pid" || :; fi ;;
        esac
        rm -f "$dir/dhcp.pid"
    fi
}
case "$1" in
    lan-start|lan-stop) lan "${1#lan-}"; exit 0 ;;
    stop)
        if [ -S "$ctrl/wlan0" ]; then
            stop_dhcp
            cli terminate >/dev/null || :
            ifconfig wlan0 0.0.0.0 || :
            rm -f "$dir/request" "$dir/wpa.conf"
            if [ "$(readlink /etc/resolv.conf)" = "$dir/resolv.conf" ]; then rm -f /etc/resolv.conf; fi
        fi
        exit 0 ;;
    boot) [ -f "$saved" ] || exit 0; cp "$saved" "$dir/request" ;;
    scan|join|save) ;;
    *) exit 2 ;;
esac
# Our access point would tie the radio to its own channel.
/usr/lib/car/ap stop 2>/dev/null || :
if [ ! -e /sys/class/net/wlan0 ]; then
    insmod /lib/modules/8733bs.ko
fi
if [ ! -S "$ctrl/wlan0" ]; then
    if pidof wpa_supplicant >/dev/null || pidof hostapd >/dev/null; then exit 1; fi
    echo "ctrl_interface=$ctrl" > "$dir/wpa.conf"
    wpa_supplicant -B -Dnl80211 -iwlan0 -c"$dir/wpa.conf" >/dev/null 2>&1
fi
if [ "$1" = scan ]; then
    cli scan >/dev/null
    sleep 4
    cli scan_results | awk -F '\t' 'NR>1 && $4 ~ /WPA2-PSK/ && length($5)>0 && length($5)<=32 && !seen[$5]++ {print $5}' > "$dir/networks.next"
    mv "$dir/networks.next" "$dir/networks"
    exit 0
fi
stop_dhcp
ifconfig wlan0 0.0.0.0
cli disconnect >/dev/null
{
    echo "ctrl_interface=$ctrl"
    cat "$dir/request"
} > "$dir/wpa.next"
mv "$dir/wpa.next" "$dir/wpa.conf"
[ "$(cli reconfigure)" = OK ]
[ "$(cli reconnect)" = OK ]
i=0
while [ "$(state)" != COMPLETED ]; do
    i=$((i+1))
    [ "$i" -lt 25 ] || { echo "Association failed" >&2; exit 1; }
    sleep 1
done
cat > "$dir/lease" <<'LEASE'
#!/bin/sh
set -eu
[ "$interface" = wlan0 ] || exit 1
case "$1" in
    deconfig) ifconfig wlan0 0.0.0.0 ;;
    bound|renew)
        ifconfig wlan0 "$ip" netmask "${subnet:-255.255.255.0}" up
        route del default dev wlan0 2>/dev/null || :
        if [ -n "${router:-}" ]; then route add default gw "${router%% *}" dev wlan0; fi
        if [ ! -e /etc/resolv.conf ] && [ ! -L /etc/resolv.conf ]; then
            ln -s /tmp/car-net/resolv.conf /etc/resolv.conf
        fi
        for ns in ${dns:-}; do
            case "$ns" in *[!0-9.]*) continue ;; esac
            echo "nameserver $ns"
        done > /tmp/car-net/resolv.conf
        ;;
esac
LEASE
chmod 700 "$dir/lease"
udhcpc -i wlan0 -p "$dir/dhcp.pid" -s "$dir/lease" -n -t 4 -T 2 >/dev/null 2>&1
cli status | grep -q '^ip_address='
if [ "$1" = save ]; then
    cp "$dir/request" "$saved.next"
    chmod 600 "$saved.next"
    mv "$saved.next" "$saved"
    sync
fi
rm -f "$dir/request"
cli status | grep -E '^(wpa_state|ip_address)='
# The clock may have stopped without power. Correct it whenever there is internet.
(ntpd -n -q -p pool.ntp.org && hwclock -u -w -f /dev/rtc0) > /dev/null 2>&1 &
