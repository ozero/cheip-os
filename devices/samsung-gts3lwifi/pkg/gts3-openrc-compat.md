# OpenRC map for `device-samsung-gts3lwifi`

The `device-samsung-gts3lwifi` package from
[wh1ter0z3/gts3lwifi-mainline](https://github.com/wh1ter0z3/gts3lwifi-mainline)
ships most of its helpers as **systemd** units. Cheip OS uses **OpenRC**
(`rc-update`, `/etc/init.d/*`). This package covers the helpers that have no
OpenRC counterpart upstream.

| systemd unit upstream | Purpose | OpenRC in Cheip OS | State |
|---|---|---|---|
| `gts3-firmware.service` | Copy firmware and calibration from `apnhlos`, `modem`, `system` and `efs` | `gts3-firmware` (runlevel `boot`) | Upstream, in `device-samsung-gts3lwifi-openrc` |
| `gts3-bdaddr.service` | Read the Bluetooth MAC address from `efs` and set `hci0` | `gts3-bdaddr` (runlevel `default`) | Upstream, in `device-samsung-gts3lwifi-openrc` |
| `gts3-battery-scale.service` | Restore and save the battery scale | `gts3-battery-scale` (runlevel `default`) | In this package (`gts3-battery-scale.initd`) |
| `gts3-battery-scale-save.timer` | Save the battery scale every 30 minutes | Optional cron entry for `/usr/libexec/gts3-battery-scale save` | Documented |
| `gts3-clock.service` | Load and save the shared RTC offset (dual boot) | `gts3-clock` (runlevel `boot`, only when `/boot/extlinux/extlinux.conf` exists) | In this package (`gts3-clock.initd`) |
| `gts3-clock-sync.path` / `.service` | Save the offset after an NTP sync | Hook for chrony or ntpd | Documented |
| `gts3-recovery-done.service` | Clear the boot-to-recovery flag in `misc` | `gts3-recovery-done` (runlevel `boot`) | In this package (`gts3-recovery-done.initd`) |
| `gts3-touch-resume.service` | Rebind `rmi4_i2c` after resume | `/usr/sbin/gts3-touch-resume` | In this package |
| `gts3-charger.service` | Offline charging screen (`lk2nd.mode=charger`) | `gts3-charger` (off by default until tested on the panel) | In this package (`gts3-charger.initd`) |
| `gts3-greeter-sleep.service` | Sleep on the Plasma login screen | Not needed: the Cheip OS shell handles its own sleep | Not applicable |
| `rmtfs`, `tqftpserv`, `gnss-share` drop-ins (`-gnss`) | GPS/GNSS over MSS | Pending test on SM-T825 | Deferred |

The Cheip OS shell starts from OpenRC (`postmarketos-ui-cheip` sets up its
own session), so `/etc/inittab` needs no change for the graphical session.
For debugging during bring-up, keep `agetty` on `ttyMSM0` or use SSH at
`172.16.42.1`.
