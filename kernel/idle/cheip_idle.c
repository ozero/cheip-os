// SPDX-License-Identifier: GPL-2.0
/*
 * The cores' power-down (SPC, standalone power collapse) on the Lumia 636
 * (MSM8x26), as a module.
 *
 * The phone's device tree has no idle states: the cores only wait for
 * interrupts (WFI). Written into the device tree, SPC stopped the Lumia 735
 * at start (03/12), before anything could switch it off again (that state
 * had no local-timer-stop). This module registers the states at run time
 * instead, one cpuidle driver a core:
 *   state0 "WFI"   wait for an interrupt
 *   state1 "SPC"   the core's power off, L2 kept; its timer stops with it
 *                  (the broadcast timer takes over). Off until 0 is written
 *                  to /sys/devices/system/cpu/cpuN/cpuidle/state1/disable
 * Unloading takes them away.
 *
 * What it needs and the kernel does not give modules:
 *   cpu_suspend, cpu_resume_arm:
 *     looked up with kallsyms_lookup_name, whose address is given as
 *     lookup=0x... (from /proc/kallsyms) and checked with sprint_symbol
 *     (ct_cpuidle_enter/exit are inline in cpuidle.h, over the exported
 *     ct_idle_enter/exit: no lookup)
 *   spm_set_low_power_mode:
 *     the SAW's SPM_CTL written here, with mainline spm.c's values for
 *     "qcom,msm8226-saw2-v2.1-cpu" (spm.c loaded the sequences at start)
 *
 *   cpus=0x..  the cores to manage, a bit each (default all four)
 */
#include <linux/cpu.h>
#include <linux/cpu_pm.h>
#include <linux/cpuidle.h>
#include <linux/firmware/qcom/qcom_scm.h>
#include <linux/io.h>
#include <linux/kallsyms.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/of_address.h>
#include <linux/slab.h>
#include <linux/string.h>
#include <asm/proc-fns.h>

/* mainline spm.c: SAW2 v2.1, msm8226 cpu */
#define SPM_CTL			0x30
#define SPM_CTL_INDEX		(0x7f << 4)
#define SPM_CTL_EN		BIT(0)
#define SPM_INDEX_STBY		0
#define SPM_INDEX_SPC		5
#define SAW_COMPATIBLE		"qcom,msm8226-saw2-v2.1-cpu"

static unsigned long lookup;
module_param(lookup, ulong, 0400);
MODULE_PARM_DESC(lookup, "address of kallsyms_lookup_name, from /proc/kallsyms");

static unsigned int cpus = 0xf;
module_param(cpus, uint, 0400);
MODULE_PARM_DESC(cpus, "the cores to manage, a bit each (default 0xf)");

static int (*suspend_fn)(unsigned long arg, int (*fn)(unsigned long));

struct cheip_core {
	struct cpuidle_driver drv;
	void __iomem *saw;
	bool registered;
};
static struct cheip_core *core[NR_CPUS];

/* As spm.c's spm_set_low_power_mode(): the write has landed before going on */
static void spm_mode(void __iomem *saw, u32 index)
{
	u32 val = readl_relaxed(saw + SPM_CTL);

	val &= ~SPM_CTL_INDEX;
	val |= index << 4 | SPM_CTL_EN;
	do {
		writel_relaxed(val, saw + SPM_CTL);
	} while (readl_relaxed(saw + SPM_CTL) != val);
}

static int collapse(unsigned long unused)
{
	qcom_scm_cpu_power_down(QCOM_SCM_CPU_PWR_DOWN_L2_ON);
	/* back here only when an interrupt came first: no power-down */
	return -1;
}

/* As mainline's qcom_cpu_spc(): back to standby, so a plain WFI stays one */
static int spc(void __iomem *saw)
{
	int ret;

	spm_mode(saw, SPM_INDEX_SPC);
	ret = suspend_fn(0, collapse);
	spm_mode(saw, SPM_INDEX_STBY);
	return ret;
}

/*
 * As mainline's spm_enter_idle_state(). SPC carries CPUIDLE_FLAG_RCU_IDLE
 * (as dt_idle_states gives every state): the macro runs cpu_pm_enter()
 * while RCU still watches, then tells RCU the core is idle
 */
static __cpuidle int cheip_enter(struct cpuidle_device *dev,
				 struct cpuidle_driver *drv, int idx)
{
	return CPU_PM_CPU_IDLE_ENTER_PARAM(spc, idx, core[dev->cpu]->saw);
}

static int map_saw(int cpu)
{
	struct device_node *cpu_node = of_get_cpu_node(cpu, NULL);
	struct device_node *saw = cpu_node ? of_parse_phandle(cpu_node, "qcom,saw", 0) : NULL;

	of_node_put(cpu_node);
	if (!saw || !of_device_is_compatible(saw, SAW_COMPATIBLE)) {
		pr_err("cheip_idle: core %d has no %s SAW\n", cpu, SAW_COMPATIBLE);
		of_node_put(saw);
		return -ENODEV;
	}
	core[cpu] = kzalloc(sizeof(*core[cpu]), GFP_KERNEL);
	if (core[cpu])
		core[cpu]->saw = of_iomap(saw, 0);
	of_node_put(saw);
	if (!core[cpu] || !core[cpu]->saw) {
		pr_err("cheip_idle: core %d: cannot map its SAW\n", cpu);
		return -ENOMEM;
	}
	return 0;
}

static int register_core(int cpu)
{
	struct cpuidle_driver *drv = &core[cpu]->drv;
	int ret;

	/*
	 * No drv->owner: each core's device would hold a reference on this
	 * module until unregistered, and rmmod would always say "in use"
	 * (seen on the 636, 17/12). The idle path is out of the module once
	 * cpuidle_unregister() has woken the cores and waited (as haltpoll)
	 */
	drv->name = "cheip_idle";
	drv->cpumask = (struct cpumask *)cpumask_of(cpu);
	drv->states[0] = (struct cpuidle_state) {
		.name = "WFI",
		.desc = "ARM WFI",
		.exit_latency = 1,
		.target_residency = 1,
		.enter = cheip_enter,
	};
	drv->states[1] = (struct cpuidle_state) {
		.name = "SPC",
		.desc = "core power-down, L2 kept",
		.exit_latency = 200,
		.target_residency = 2000,
		.flags = CPUIDLE_FLAG_TIMER_STOP | CPUIDLE_FLAG_OFF | CPUIDLE_FLAG_RCU_IDLE,
		.enter = cheip_enter,
		.enter_s2idle = cheip_enter,
	};
	drv->state_count = 2;
	ret = cpuidle_register(drv, NULL);
	if (ret)
		pr_err("cheip_idle: core %d: cpuidle_register: %d\n", cpu, ret);
	else
		core[cpu]->registered = true;
	return ret;
}

static void cleanup(void)
{
	int cpu;

	for_each_possible_cpu(cpu) {
		if (!core[cpu])
			continue;
		if (core[cpu]->registered)
			cpuidle_unregister(&core[cpu]->drv);
		if (core[cpu]->saw)
			iounmap(core[cpu]->saw);
		kfree(core[cpu]);
		core[cpu] = NULL;
	}
}

static int __init cheip_idle_init(void)
{
	unsigned long (*kln)(const char *name);
	char name[KSYM_SYMBOL_LEN];
	unsigned long resume;
	int cpu, ret;

	if (!lookup) {
		pr_err("cheip_idle: no lookup= address\n");
		return -EINVAL;
	}
	sprint_symbol(name, lookup);
	if (!str_has_prefix(name, "kallsyms_lookup_name+0x0/")) {
		pr_err("cheip_idle: lookup= points at %s, not kallsyms_lookup_name\n", name);
		return -EINVAL;
	}
	if (!cpus || (cpus & ~cpumask_bits(cpu_possible_mask)[0])) {
		pr_err("cheip_idle: cpus=0x%x is not a set of this phone's cores\n", cpus);
		return -EINVAL;
	}
	kln = (void *)lookup;
	suspend_fn = (void *)kln("cpu_suspend");
	resume = kln("cpu_resume_arm");
	if (!suspend_fn || !resume) {
		pr_err("cheip_idle: cpu_suspend or cpu_resume_arm not found\n");
		return -ENOENT;
	}
	if (!qcom_scm_is_available()) {
		pr_err("cheip_idle: SCM not available\n");
		return -ENODEV;
	}

	for_each_possible_cpu(cpu) {
		if (!(cpus & BIT(cpu)))
			continue;
		ret = map_saw(cpu);
		if (ret)
			goto undo;
	}
	ret = qcom_scm_set_warm_boot_addr((void *)resume);
	if (ret) {
		pr_err("cheip_idle: set warm boot address: %d\n", ret);
		goto undo;
	}
	for_each_possible_cpu(cpu) {
		if (!(cpus & BIT(cpu)))
			continue;
		ret = register_core(cpu);
		if (ret)
			goto undo;
	}
	pr_info("cheip_idle: WFI and SPC (off) on cores 0x%x\n", cpus);
	return 0;
undo:
	cleanup();
	return ret;
}

static void __exit cheip_idle_exit(void)
{
	cleanup();
}

module_init(cheip_idle_init);
module_exit(cheip_idle_exit);
MODULE_DESCRIPTION("The cores' power-down (SPC) at run time (Lumia MSM8x26)");
MODULE_LICENSE("GPL");
