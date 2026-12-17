# Lumia 636 deep sleep, stages 0 and 2a: Implementation Plan

> **For agentic workers:** execute in this session with superpowers:executing-plans (the owner does not want subagents). Steps use checkboxes.

**Goal:** Every sleep of the 636 leaves a record of how deep it went (RPM, cores, waking interrupts, rails left on), and a runtime module shows whether the cores can power down (SPC) on this phone without hanging it.

**Architecture:** `cheip-sleep` reads the RPM counters, the cpuidle counters and `/proc/interrupts` around each `echo freeze` and writes one line per sleep, plus a snapshot of the rails and clocks at the start of each series; `cheip-sleep report` sums a night. A new out-of-tree module `cheip_idle` registers its own cpuidle driver with a WFI and an SPC state (SPC off by default), reaching the kernel symbols it is not given through `kallsyms_lookup_name`, whose address it is handed and checks. `cheip-idle-test` turns SPC on for chosen cores under the hardware watchdog and lets the phone reset itself if a core stops answering.

**Tech Stack:** POSIX sh (busybox ash on the phone, dash for the tests) and awk, Python unittest, C (kernel 6.16.12-r6039, clang, out-of-tree module).

**Spec:** `docs/superpowers/specs/2026-12-17-lumia-deep-sleep-design.md` (stages 0 and 2a; stages 1, 4, 2 and 3 get their own plans once 2a has a result).

## Global Constraints

- Branch `rm1027-deepsleep` from `rm1027-unplug` (`be7d0c6`), worktree `../rm1027-deepsleep`. Nothing is pushed.
- No device tree change, no kernel rebuild. Kernel 6.16.12-r6039 only.
- Module built like `kernel/wake`: `make -C rm1027-build/ksrc/linux M=<dir> ARCH=arm LLVM=1 modules` in the `alpine:edge` container, `ccflags-y += -fno-stack-protector`, then `llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base`, copied to `kernel/prebuilt/6.16.12/`.
- SPC values: exit latency 200 µs, target residency 2000 µs, flags `CPUIDLE_FLAG_TIMER_STOP | CPUIDLE_FLAG_OFF | CPUIDLE_FLAG_RCU_IDLE`. SAW: compatible `qcom,msm8226-saw2-v2.1-cpu`, `SPM_CTL` at `0x30`, index field `0x7f << 4`, enable bit 0, SPC index 5, standby index 0.
- `qcom_stats` durations are arch timer ticks, 19.2 MHz (`dmesg`: "arch_timer ... running at 19.20MHz").
- Files: `/var/log/cheip-sleep.txt` (existing 200000-byte cap), `/var/log/cheip-sleep-state.txt` (overwritten per series), `/var/log/cheip-idle-test.txt`.
- The phone: sound tests and tests that can hang the phone start only after the owner's OK; every reboot is announced first; IMSI, numbers and addresses never in a commit or in the chat.

## Review Focus

- debugfs or `qcom_stats` missing: the sleep happens as before, the record says `-` (Task 1 test).
- `/proc/kallsyms` with `kptr_restrict` set reads all zeros: `cheip-idle-test` refuses, loads nothing (Task 3 test).
- The test script is killed (Ctrl-C, ssh dropped): SPC off again, module unloaded, watchdog closed with `V` (Task 3 test).
- `/proc/interrupts` with four CPU columns and names with spaces: counts summed across CPUs, timer and IPI lines left out (Task 1 test).
- The magic close is honoured (`CONFIG_WATCHDOG_NOWAYOUT` is not set): after a passing run the phone stays up (Task 4 check).

---

### Task 0: Worktree and documents

- [ ] `git worktree add -b rm1027-deepsleep ../rm1027-deepsleep rm1027-unplug`.
- [ ] Copy the spec and this plan from `snaggletooth/docs/superpowers/` into the same paths in the worktree; commit `docs: Lumia deep sleep design and plan (stages 0 and 2a)`.

### Task 1: The sleep record in `cheip-sleep`

**Files:** Modify `devices/microsoft-moneypenny-lte/pkg/cheip-sleep`; test `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`.

**Interfaces:**
- Produces: each `awake after` line becomes
  `awake after <s> s (status <n>); vmin <count> <secs> s; xosd <count> <secs> s; spc <count> <secs> s on <cpus> cpus; irqs <name> <n>, <name> <n>, <name> <n>; battery <mV> mV`
  (`vmin -`, `xosd -`, `spc -` when the source is missing; up to three interrupts, the most frequent first).
- Produces: `cheip-sleep report` prints the totals since the last `report start` line; `cheip-sleep report start` appends that line. Output lines: `<n> sleeps, <s> s asleep`, `vmin: <s> s (<p>%), xosd: <s> s (<p>%)`, `cores in SPC: <s> s of <cpu-s> (<p>%)`, `interrupts while asleep: <name> <n>, ...`, `battery: <first> mV -> <last> mV`.
- Produces: `/var/log/cheip-sleep-state.txt` at the first sleep of a series: a header line with date and battery, `== regulators` (the whole `regulator_summary`), `== clocks on` (`clk_summary` lines whose enable count is above 0).
- Consumes (Task 3 and later): the state named `SPC` in `/sys/devices/system/cpu/cpu*/cpuidle/state*/name`.

- [ ] **Failing tests** (the `Phone` fake gains `sys/kernel/debug/qcom_stats/{vmin,xosd}`, `proc/interrupts`, `sys/devices/system/cpu/cpuN/cpuidle/stateM/{name,usage,time}`, `sys/kernel/debug/regulator/regulator_summary`, `sys/kernel/debug/clk/clk_summary`, `sys/class/power_supply/battery/voltage_now`; a nap line's shell command changes them while "asleep"):
  - `test_record_shows_rpm_deep_sleep`: vmin `Count: 2` / `Accumulated Duration: 192000000` becomes `5` / `7680000000` during a 600 s nap: the line has `vmin 3 390 s`.
  - `test_record_without_rpm_stats_still_sleeps`: no `qcom_stats`: `sleeps() == [600]`, the line has `vmin -; xosd -`.
  - `test_record_counts_spc`: four cores with state1 `SPC`, usage +10 and time +500000000 µs each: `spc 40 2000 s on 4 cpus`; no SPC state anywhere: `spc -`.
  - `test_record_names_the_interrupts`: realistic `/proc/interrupts` (CPU0..CPU3 columns, `arch_timer` and `IPI0:` lines, one name with a space): `pm8xxx_rtc_alarm` +1 and `qcom-smd` +3 give `irqs qcom-smd 3, pm8xxx_rtc_alarm 1`; `arch_timer` and IPIs never appear.
  - `test_battery_in_the_record`: `voltage_now` 3912000: `battery 3912 mV`.
  - `test_state_snapshot_once_per_series`: two naps in one run: the state file has `== regulators` and the enabled clock, not the disabled one, and the second nap does not rewrite it (its content changed in between stays out).
  - `test_report_sums_since_the_marker`: a log with an old line, `report start`, then two `awake after` lines: the totals count only the two.
  - `test_report_start_appends_the_marker`.
  - All existing tests still pass.
- [ ] Run `python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`: the new tests fail.
- [ ] Implement in `cheip-sleep`: helpers `stats` (prints `vminC vminT xosdC xosdT spcC spcT spcCPUs`, numbers with `%.0f`), `irqs_snapshot <file>` and `irqs_top <before> <after>` (awk: numeric first field, sum of the CPU columns, name = last field, drop names `arch_timer` and `arch_mem_timer`), `battery_mv`, `state_snapshot`; read before-values after the `wakeup_count` write and just before `echo freeze`; `report` and `report start` handled before the argument check. Durations: ticks / 19200000, µs / 1000000.
- [ ] Run the tests: all pass. Run `sh -n` and `busybox sh -n` (alpine container) on the script.
- [ ] Commit `cheip-sleep: a record of how deep each sleep went`.

### Task 2: Module `cheip_idle`

**Files:** Create `kernel/idle/cheip_idle.c`, `kernel/idle/Makefile` (as `kernel/wake/Makefile`), `kernel/prebuilt/6.16.12/cheip_idle.ko`.

**Interfaces:**
- Produces: module `cheip_idle`, parameters `lookup` (ulong, address of `kallsyms_lookup_name` from `/proc/kallsyms`) and `cpus` (uint, core mask, default `0xf`).
- Produces: per managed core a cpuidle driver `cheip_idle` with `state0` = `WFI` and `state1` = `SPC`, SPC disabled until `0` is written to `state1/disable`. Unloading removes the drivers.
- Load refuses (nothing registered, nothing written) with `-EINVAL` when `sprint_symbol(lookup)` does not start with `kallsyms_lookup_name+0x0/`, `-ENOENT` when one of `cpu_suspend`, `cpu_resume_arm`, `ct_cpuidle_enter`, `ct_cpuidle_exit` resolves to 0, `-ENODEV` when SCM is not available or a managed core's `qcom,saw` is not `qcom,msm8226-saw2-v2.1-cpu`. Each refusal prints one `cheip_idle:` line saying why.

- [ ] Write the module. On load, after the checks: `qcom_scm_set_warm_boot_addr(cpu_resume_arm)` (the boot already did it; repeated so the module does not rely on that), `of_iomap` of each managed core's SAW, one `cpuidle_register` per core. The SPC entry (states with `CPUIDLE_FLAG_RCU_IDLE` handle RCU themselves; `ct_cpuidle_*` are not exported, hence the looked-up pointers):

  ```c
  if (cpu_pm_enter()) return -1;
  ct_enter();
  spm_mode(base, 5);                 /* read-modify-write SPM_CTL, read back until it matches */
  ret = suspend_fn(0, collapse);     /* collapse(): qcom_scm_cpu_power_down(QCOM_SCM_CPU_PWR_DOWN_L2_ON); return -1; */
  spm_mode(base, 0);
  ct_exit();
  cpu_pm_exit();
  return ret ? -1 : idx;
  ```

  `state0` calls `cpu_do_idle()`. `enter_s2idle` of `state1` is the same function. Mark the enter path `__cpuidle`.
- [ ] Build in the container: no warnings. `modinfo` shows `parm: lookup`, `parm: cpus`, and the same `vermagic` as `kernel/prebuilt/6.16.12/cheip_wake.ko`. Strip and copy to `kernel/prebuilt/6.16.12/`.
- [ ] Commit `kernel: cheip_idle, the cores' power-down (SPC) as a module`.

### Task 3: `cheip-idle-test`

**Files:** Create `devices/microsoft-moneypenny-lte/pkg/cheip-idle-test`, `devices/microsoft-moneypenny-lte/pkg/test_cheip_idle_test.py` (same fake-root approach as `test_cheip_sleep.py`: `/sys/`, `/proc/`, `/dev/`, `/var/` moved into a temporary folder, fake `modprobe`, `rmmod`, `taskset`, `dmesg`).

**Interfaces:**
- Consumes: module `cheip_idle` (Task 2), `state1` named `SPC`.
- Produces: `cheip-idle-test MINUTES CPU...` (root): loads `cheip_idle lookup=0x<addr> cpus=<mask>`, writes `0` to each chosen core's `state1/disable`, opens `/dev/watchdog` (30 s), every 5 s runs `timeout 5 taskset -c N true` per core and looks for new `rcu.*stall` lines in `dmesg`; all fine: writes `1` to the watchdog. At the end: `1` to `disable`, `rmmod cheip_idle`, `V` and close; a `PASS` line with each core's SPC usage and time when every chosen core's SPC usage grew, otherwise a `NOSPC cpu N` line. A core that does not answer or a stall: a `FAIL` line, `sync`, no more writes to the watchdog (the phone resets itself and ramoops keeps the kernel's last words). `cheip-idle-test` alone prints the last lines of its log and lists `/sys/fs/pstore`.
- Exit codes: 0 pass, 1 fail (only reached in tests), 2 refused before loading anything, 3 ran cleanly but SPC was never used on a chosen core.

- [ ] **Failing tests:**
  - `test_pass_unloads_and_closes_the_watchdog`: `modprobe cheip_idle lookup=0xc0ffee00 cpus=0x8` for `cheip-idle-test 1 3`; `disable` is `0` during the run and `1` after; `rmmod cheip_idle`; the watchdog file holds pings and ends with `V`; the log has `PASS`.
  - `test_stuck_core_stops_the_pings`: fake `taskset` fails for core 3 from the third round: `FAIL cpu 3`, no ping after the failure, no `V`.
  - `test_rcu_stall_fails`: a new `rcu: INFO: rcu_sched detected stalls` line in fake `dmesg`: `FAIL`, no `V`.
  - `test_zero_address_refused`: `/proc/kallsyms` with `00000000 T kallsyms_lookup_name`: exit 2, no `modprobe`, no watchdog file.
  - `test_module_refused_leaves_the_watchdog_alone`: fake `modprobe` fails: exit 2, no watchdog file.
  - `test_killed_cleans_up`: SIGTERM during the run: `disable` back to `1`, `rmmod`, `V`.
  - `test_core_never_in_spc_is_reported`: core 3's usage never grows: exit 3, `NOSPC cpu 3`, cleaned up as in a pass (`rmmod`, `V`).
- [ ] Run: they fail.
- [ ] Implement. The wait after a failure is the single line `while :; do sleep 60; done # wait for the watchdog` (the tests replace it with `exit 1`); the 5 s tick is `TICK=5` (the tests set 0).
- [ ] Run: all pass; `busybox sh -n`.
- [ ] Commit `devices/microsoft-moneypenny-lte: cheip-idle-test, SPC under the watchdog`.

### Task 4: On the 636 (stage 2a)

Every step that can hang the phone or makes a sound starts only after the owner's OK; a possible reboot is announced first.

- [ ] Install over USB: `cheip-sleep` (old one kept as `cheip-sleep.bak`), `cheip-idle-test` to `/usr/libexec/cheip/`, `cheip_idle.ko` next to `cheip_wake.ko` (`modinfo -n cheip_wake`), `depmod`.
- [ ] Refusals: `modprobe cheip_idle lookup=0x1` fails with the `cheip_idle:` line; with the right address it loads, `current_driver` is `cheip_idle`, `state1/disable` is `1`, `rmmod` works. Nothing can hang here: SPC is off.
- [ ] `cheip-idle-test 10 3`, then `cheip-idle-test 10 1 2 3`, then `cheip-idle-test 30 0 1 2 3`, each only after the previous passed. During the last one the owner uses the phone: no lag. After it: the phone still up 2 minutes later (the watchdog stopped).
- [ ] A failure: read `/sys/fs/pstore` and `/var/log/cheip-idle-test.txt` after the reset; stop and report.
- [ ] Sleep with SPC (cable out, after the OK): load the module, `0` to `disable` on all four, `cheip-sleep report start`; the owner unplugs and leaves the phone with the screen off about an hour, presses the power key, plugs it back; `cheip-sleep report` shows SPC time; then `1` to `disable`, `rmmod`.
- [ ] With SPC on in sleep (after the OK: they ring): an alarm set 10 minutes ahead rings on time, and a call to the phone while it sleeps is answered (`cheip-phone`). Then `1` to `disable`, `rmmod`.
- [ ] Write the results (date, device, package versions, commit) into the spec's section 13 and both copies of the spec; commit `docs: Lumia deep sleep, stage 2a results`.
