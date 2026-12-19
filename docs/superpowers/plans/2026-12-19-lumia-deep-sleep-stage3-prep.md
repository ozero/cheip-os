# Lumia 636 deep sleep, the three steps before stage 3: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> Owner's rule for this project: inline (superpowers:executing-plans), no subagents unless asked.

**Goal:** The sleep record shows which processor never slept (RPM master stats); the ADSP no longer stays awake after a call; the cores power down (SPC) during every sleep, with a guard that turns SPC off after a boot that ended asleep with it.

**Architecture:** Two additions to the POSIX `sh` script `cheip-sleep` (record + SPC), tested by `test_cheip_sleep.py` with its fake `/sys`, `/proc`, `/run`, `/var`. The ADSP is an investigation on the 636 whose fix is decided once the cause is known.

**Tech Stack:** busybox `sh` and `awk`, Python `unittest`, the kernel's `rpm_master_stats` module, our `cheip_idle.ko` (prebuilt, `09bf2f5`, sha256 `d874820a…`, already on the 636 in `/lib/modules/6.16.12/extra/cheip/`).

**Spec:** `docs/superpowers/specs/2026-12-17-lumia-deep-sleep-design.md` §8 "段階 3 の前にやる 3 つ", §7, §13 "2026-12-19 夜".

## Global Constraints

- Branch `rm1027-callsms` (worktree `../rm1027-callsms`); spec and plan copies kept identical in snaggletooth, rm1027-callsms, rm1027-deepsleep, rm1027-plugwake, rm1027-shell-all (cherry-pick the docs commits, copy to snaggletooth).
- Whatever cannot be read or loaded: the phone sleeps as before, the reason written once a boot (`/run/cheip-*-noted`), as `fwcache_off` and `plug_wake` do.
- Record fields are `; name …` pieces of the one `awake after` line; `-` when unknown.
- SPC only from `echo freeze` to its return; awake windows and screen-on time stay WFI.
- Sound, vibration, call and SMS checks only after explaining and the owner's OK; say so before any reboot of the 636 or restart of ModemManager, cheip-phone or the shell.
- No IMSI, ICCID, IMEI, numbers, SMS text, Wi-Fi names, MAC or IP in chat or commits. cheip-phone's log read masked (UTC).
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No push.

## Review Focus

1. A boot that ended while asleep with SPC (stuck, long press): the next series must not use SPC and must say why once.
2. A battery that ran out in a series looks the same: the note must name both causes and how to undo (`rm /var/lib/cheip/spc-off`).
3. cheip-sleep ended by a signal mid-series: SPC disabled again and the guard file gone (EXIT trap), ModemManager still told (login1_off).
4. A master missing from debugfs (another kernel): its piece is `-`, the others still shown, report not broken.
5. Two runs in one boot: the guard holds this boot's id, so the second run is not refused.

---

### Task 1: RPM master stats in the record and the report

**Files:**
- Modify: `devices/microsoft-moneypenny-lte/pkg/cheip-sleep` (constants near `QS=`, new functions after `depth()`, first-run block, `nap()`, `report()`)
- Test: `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`

**Interfaces:**
- Produces: `MS=/sys/kernel/debug/qcom_rpm_master_stats`, `MASTERS_DT=/proc/device-tree/remoteproc/master-stats`; `masters()` prints `"<count> <asleep 0|1> "` for APSS MPSS LPSS PRONTO in that order (`"- - "` for one it cannot read); `rpm_since BEFORE AFTER` prints `; rpm apss N, mpss N, lpss N, pronto N; awake through: <names or ->` or `; rpm -` when none readable; `rpm_stats_on()` (first-run block) modprobes `rpm_master_stats` when `MASTERS_DT` exists and neither `/sys/module/rpm_master_stats` nor `$MS` does; failure noted once a boot as `RPM master stats not shown: <err>`.
- Asleep = `Last shutdown @` greater than `Last bringup req @`. Awake through = asleep 0 before and count unchanged.

- [ ] **Step 1: failing tests** — helper `Phone.master(name, count, shutdown, bringup)` writes `sys/kernel/debug/qcom_rpm_master_stats/<NAME>` in the module's format (`\tLast shutdown @ N`, `\tLast bringup req @ N`, `\tShutdown count: N`, …). Tests:
  - `test_record_rpm_masters`: APSS 0 awake, MPSS 100 → 150 during the nap, LPSS 33 awake, PRONTO 5 asleep (shutdown > bringup) unchanged → line contains `; rpm apss 0, mpss 50, lpss 0, pronto 0; awake through: apss, lpss`.
  - `test_record_rpm_master_missing`: only APSS and MPSS files → `; rpm apss 0, mpss 0, lpss -, pronto -; awake through: apss, mpss`.
  - `test_record_without_master_stats`: no files → `; rpm -`.
  - `test_loads_master_stats_where_the_tree_has_them`: `proc/device-tree/remoteproc/master-stats` exists → `modprobe rpm_master_stats` once per run; absent → not called (existing modprobe expectations unchanged).
  - `test_master_stats_not_loaded_said_once`: `modprobe-fails-rpm_master_stats`, two runs → one `RPM master stats not shown:` note, both runs sleep.
  - `test_report_rpm_masters`: two lines after `report start` with `; rpm apss 0, mpss 50, lpss 0, pronto 2; awake through: apss, lpss` and `; rpm apss 0, mpss 30, lpss 1, pronto 0; awake through: apss` → report has `rpm sleeps: apss 0, mpss 80, lpss 1, pronto 2 (2 sleeps)` and `awake through a whole sleep: apss 2, lpss 1 of 2`; no rpm pieces → `rpm sleeps: -`.
- [ ] **Step 2:** `python3 -m unittest test_cheip_sleep` in the pkg folder → the new tests FAIL.
- [ ] **Step 3:** implement as in Interfaces; `m0=$(masters)` next to `s0=$(stats)`, `$(rpm_since "$m0" "$(masters)")` after `$(depth …)` in the `note "awake after …"` line; header comment updated.
- [ ] **Step 4:** whole suite PASS (also under alpine busybox: `docker run --rm -v $PWD:/p -w /p alpine:edge sh -c 'apk add -q python3 && python3 -m unittest test_cheip_sleep'`).
- [ ] **Step 5:** commit `cheip-sleep: record which processors told the RPM they slept`.

### Task 2: SPC during each sleep, with the boot guard (stage 2)

**Files:**
- Modify: `devices/microsoft-moneypenny-lte/pkg/cheip-sleep` (header, constants, new `spc_on`/`spc_set`/`finish`, first-run block, `nap()`, traps moved out of `login1_on`)
- Test: `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`

**Interfaces:**
- Produces: `SAW_DT=/proc/device-tree/soc/power-manager@f9089000`, `SPC_GUARD=/var/lib/cheip/spc-sleeping`, `SPC_OFF=/var/lib/cheip/spc-off`; `spc_on()` (first-run block, after `fwcache_off`) sets `spc` to the SPC states' `disable` files or leaves it empty; `spc_set 0|1` writes them; `finish()` = `spc_set 1`, remove the guard when this run wrote it, `login1_off`; `trap finish EXIT` and `trap 'exit 3' INT TERM HUP` set once in the first-run block (before `login1_on`, which no longer sets traps).
- `spc_on` order: no `SAW_DT` → return. Guard present with another boot id and no `SPC_OFF` → write `SPC_OFF` (date + reason), remove guard, note `SPC off: the boot before ended asleep with it (stuck, or the battery ran out); remove /var/lib/cheip/spc-off to use it again`. `SPC_OFF` present → note `SPC off (/var/lib/cheip/spc-off)` once a boot, return. Load `cheip_idle lookup=0x<kallsyms_lookup_name>` unless loaded; failure or no state named `SPC` → note `cores without SPC: <err>` once a boot, return. Empty boot id → no SPC. Else write the boot id to the guard.
- `nap()`: `spc_set 0` right before `echo freeze`, `spc_set 1` right after it.

- [ ] **Step 1: failing tests** — helper `Phone.spc_states()` makes cpu0-3 `state0` WFI and `state1` SPC with `disable` `1`, plus `proc/device-tree/soc/power-manager@f9089000`, `proc/sys/kernel/random/boot_id`, `proc/kallsyms` (`KALLSYMS`). Nap lines record `cat …/cpuN/cpuidle/state1/disable` into `calls`. Tests:
  - `test_spc_on_only_while_frozen`: `modprobe cheip_idle lookup=0xc0210cf8` called; all four `disable` read `0` during the nap and `1` after the run.
  - `test_spc_guard_written_before_the_sync_and_removed`: guard holds the boot id at the first nap (read from the nap line), gone after the run.
  - `test_spc_off_after_a_boot_that_ended_asleep`: guard with another boot id → no `cheip_idle` modprobe, `disable` stays `1`, `spc-off` exists, one `SPC off: the boot before ended asleep` note; a second run notes nothing new and still sleeps.
  - `test_spc_off_file_keeps_it_off`: `spc-off` present → no modprobe, one `SPC off (` note over two runs.
  - `test_same_boot_guard_is_not_a_crash`: guard with this boot id → SPC used.
  - `test_no_spc_when_the_module_will_not_load`: `modprobe-fails-cheip_idle` → sleeps, one `cores without SPC:` note over two runs, no guard file.
  - `test_spc_back_off_when_ended_by_a_signal`: nap line `kill -TERM $PPID`-style end of the script mid-series (send TERM to the cheip-sleep pid from the nap) → `disable` `1`, guard gone, `login1 term` in calls.
  - `test_no_spc_without_the_saw_node`: no `SAW_DT` → no `cheip_idle` modprobe (existing tests unchanged).
- [ ] **Step 2:** suite → new tests FAIL.
- [ ] **Step 3:** implement as in Interfaces; header comment: cores reach SPC while asleep (`cheip_idle`), the guard and how to undo it.
- [ ] **Step 4:** whole suite PASS on the host and under alpine busybox.
- [ ] **Step 5:** commit `cheip-sleep: the cores power down (SPC) while asleep, off after a boot that ended asleep with it`.

### Task 3: install on the 636 and check stage 2

- [ ] **Step 1:** `ssh dev@172.16.42.1 'cat > /tmp/cheip-sleep.new' < cheip-sleep`; back up `/usr/libexec/cheip/cheip-sleep` as `cheip-sleep.bak5` (a49ee7ba); `install -m755`; compare sha256.
- [ ] **Step 2:** plugged short sleep: `touch /var/lib/cheip/sleep-plugged`, screen-off flag as the shell sets it, `nohup cheip-sleep 90` in the background (USB drops while asleep); afterwards remove `sleep-plugged`. Pass: the line shows `frozen N s, spc 4 entries on 4 cpus` (or entries on every core), `; rpm …` with `mpss` > 0, the guard gone, `disable` back to `1`, data and IMS alive (`mmcli`, cheip-phone log masked).
- [ ] **Step 3:** with the owner (cable out): power key wake, the hourly alarm, cable plug wake (charge vibration: the owner's OK first), a call from sleep (owner's OK first). Then a night or an outing with `report start` / `report`. Pass per spec §7: most of each core's asleep time in SPC; the wakes work.
- [ ] **Step 4:** spec §13 entry (date, device, kernel, cheip-sleep sha and commit), docs commit cherry-picked, copies identical.

### Task 4: why the ADSP stays awake after a call

No code until the cause is known; each step reads `qcom_rpm_master_stats/LPSS` before and after.

- [ ] **Step 1:** say so, then reboot the 636 (resets the ADSP). Pass: LPSS `Shutdown count` rises or LPSS is asleep within a few minutes of idle.
- [ ] **Step 2 (silent):** 2 s capture to `/dev/null` with `arecord` on the device cheip-phone uses (`grep -n "hw:\|plughw\|cheip" phone/src/audio*.rs` for the name), ended by its own `-d 2` (drain) and once by `timeout -s INT` (drop). After each, 60 s idle: does LPSS sleep again? Any `not expecting rsp` in `dmesg`?
- [ ] **Step 3 (needs OK, may click):** the same for playback of silence (`/dev/zero`), drained and dropped.
- [ ] **Step 4 (needs OK):** a call from the owner, hung up locally; then a call hung up by the far end. LPSS after each.
- [ ] **Step 5:** from the step that leaves LPSS awake, read the matching kernel path (`sound/soc/qcom/qdsp6/q6asm-dai.c`, `q6afe*.c`, `q6routing.c`) or cheip-phone's audio teardown, write the cause and the proposed fix to the owner, and fix after their answer (kernel side: a rebuilt `q6asm_dai.ko`/`q6afe_dai.ko` in `kernel/prebuilt/6.16.12/` built as in HANDOFF §7; userspace side: cheip-phone, tested with `cargo test` and `build-phone.sh`).
- [ ] **Step 6:** spec §13 entry; docs commit cherry-picked, copies identical.
