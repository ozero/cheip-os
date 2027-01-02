# Lumia 636 sleep (parts 1-3) Implementation Plan

> **For agentic workers:** execute in this session with superpowers:executing-plans (the owner does not want subagents). Steps use checkboxes.

**Goal:** With the screen off the 636 sleeps while registered on the mobile network, is woken by the modem, loses no data connection, and stays awake during a call.

**Architecture:** An out-of-tree module marks the modem's interrupts as wake sources. The shell's existing `ctl_sleep.rs` quiets the modem just before it asks for sleep. The device helper `cheip-sleep` loads the module, respects the phone program's lock and goes back to sleep by itself after a wake-up nobody needs. Our own `cheip-sleepd` goes away.

**Tech Stack:** C (kernel 6.16.12-r6039, clang), Rust, POSIX sh (busybox), Python unittest.

**Spec:** `docs/superpowers/specs/2026-12-15-lumia-sleep-and-calls-design.md`

## Global Constraints

- Branch `rm1027-sleep`, worktree `../rm1027-sleep`. Nothing is pushed. The other session's files in `snaggletooth` are not touched.
- Wake lines: smsm GIC 58, modem smd-edge GIC 57, smp2p-modem GIC 59, q6v5 wdog GIC 56. Kept on in suspend: bam-dmux `pc`, `pc-ack`.
- If one line is missing the module refuses to load and leaves nothing changed.
- Module missing or refused, and the modem in use: no sleep.
- Lock file: `/run/cheip-phone.lock` (flock). Awake time after a wake-up: 5 s. Signal reports: 30 dB asleep, 0 awake.
- Sound tests only after the owner's OK; every reboot announced first; IMSI, numbers, addresses never in a commit or in the chat.

## Review Focus

- Kernel updated, module no longer fits: awake while the modem is in use, the reason in the log (Task 3 test).
- The phone program dies while holding the lock: the phone can sleep again (Task 3 test).
- GPS switched off by the user while the screen was on, after a sleep with it on: it stays off (Task 2 test).
- The helper refuses (cable in) every half minute for hours: the modem gets the quiet commands once, not each time (Task 2 test).
- Screen turned on during the 5 s between two sleeps: no second sleep (Task 3 test).

### Task 1: module `cheip_wake`

**Files:** Create `kernel/wake/cheip_wake.c`, `kernel/wake/Makefile`; create `kernel/prebuilt/6.16.12/cheip_wake.ko` (packaged by the existing loop in `packaging/cheip-shell/APKBUILD`).

**Interfaces:** Produces the module name `cheip_wake`; loaded = every line is set.

- [ ] Before: on the phone `/sys/kernel/irq/<n>/wakeup` says `disabled` for the four lines.
- [ ] Write the module. Lines looked up in the device tree: `qcom,smsm` child with `reg = <1>`; `qcom,smp2p` node with `qcom,remote-pid = <1>`; parent of `qcom,bam-dmux` is the modem: its irq `wdog`, its child `smd-edge`; `qcom,bam-dmux` irqs `pc`, `pc-ack`. Undo everything on any failure and on exit.
- [ ] Build against `rm1027-build/ksrc/linux` in the `alpine:edge` container; no warnings.
- [ ] Phone: insmod, the four say `enabled`; the two bam-dmux ones do not change there, so check the kernel line for them; rmmod, the four say `disabled`; insmod again works.
- [ ] Commit.

### Task 2: quiet modem before sleep

**Files:** Modify `shell/src/modem.rs`, `shell/src/ctl_sleep.rs`; tests in both files.

**Interfaces:** `modem::set_quiet(quiet: bool, gps: bool)`; `modem::quiet_args(quiet: bool, gps: bool) -> Vec<Vec<&'static str>>`; `ctl_sleep::quiet_change(quiet: bool, screen_off: bool, sleeping: bool) -> Option<bool>` (the new state, `None` for nothing to do).

- [ ] Failing tests: `quiet_args(true, true)` = GPS off, then `--signal-setup-thresholds=rssi-threshold=30`; `quiet_args(true, false)` and `(false, false)` carry no location command; `quiet_args(false, true)` = GPS on, then threshold 0. `quiet_change`: `(false, true, true)` → `Some(true)`; `(true, true, true)` → `None`; `(true, true, false)` → `None`; `(true, false, false)` → `Some(false)`; `(false, false, false)` → `None`.
- [ ] Implement; the GPS switch is read when the change happens. Quiet runs on the thread that then calls the helper, so it is done before the sleep.
- [ ] `cargo test --no-default-features --features screens --lib` green, and the native build compiles (`ctl_sleep` is native only: its tests must run too).
- [ ] Commit.

### Task 3: `cheip-sleep`

**Files:** Create `devices/microsoft-moneypenny-lte/pkg/cheip-sleep` (from branch `device-microsoft-moneypenny-lte`), `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`.

**Interfaces:** Consumes module `cheip_wake`, flock on `/run/cheip-phone.lock`. `cheip-sleep SECONDS` returns when the time is up, the screen is on or something needs the phone; exit 3 = refused.

- [ ] Failing tests, running the script with its `/sys`, `/run`, `/var`, `/proc` paths moved to a temporary folder and `echo freeze > …` replaced by a fake that moves the fake clock: registered + module loads → sleeps; registered + `modprobe` fails → exit 3, reason logged, no sleep; not registered → sleeps without `modprobe`; lock held → exit 3; lock file left without a holder → sleeps; woken early with the screen off → sleeps again for the time that is left; screen on after the first sleep → one sleep only; lock taken after the first sleep → one sleep only; the alarm is cleared at the end.
- [ ] Implement, tests green, commit.

### Task 4: `cheip-sleepd` goes away

**Files:** Delete `system/cheip-sleepd`, `system/cheip-sleepd.initd`; modify `packaging/cheip-shell/{APKBUILD,cheip-shell.post-install,cheip-shell.post-upgrade}`, `shell/src/ctl_clock.rs` (`publish_next_wake`, `write_next_wake`). `controller::wake_screen` and its call stay.

- [ ] post-upgrade stops the service and takes it out of the runlevel on phones that have it.
- [ ] `grep -rn "cheip-sleepd\|next-wake"` finds only that; tests green; commit.

### Task 5: on the 636

- [ ] Install module, helper and shell (old files kept as backups; `setcap` after replacing the shell), `cheip-sleepd` off.
- [ ] The five checks of the spec's table, results with date and versions in the spec.
