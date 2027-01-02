// SPDX-License-Identifier: GPL-2.0
/*
 * No firmware cache for sleep on the Lumia 636 (MSM8x26), as a module.
 *
 * Before every sleep the firmware loader's PM notifier (fw_pm_notify) reads
 * again every firmware the phone loaded since it started, so a driver could
 * have it while files cannot be read. On the 636 that is modem.mbn (43 MB)
 * and wcnss.mbn (4.9 MB), and with this kernel's FW_LOADER_DEBUG a SHA-256
 * of each: 2.3 s before each sleep, about 120 times in two hours (18/12).
 * The phone sleeps in s2idle and nothing loads firmware on the way back.
 *
 * This module takes that notifier out of the PM chain while it is loaded
 * and puts it back when it is unloaded. The kernel gives modules neither
 * the chain (pm_chain_head, static in kernel/power/main.c) nor the notifier
 * (static in drivers/base/firmware_loader/main.c): both are looked up with
 * kallsyms_lookup_name, whose address is given as lookup=0x... (from
 * /proc/kallsyms) and checked with sprint_symbol, as cheip_idle does.
 * The system sleep lock is held meanwhile, so a sleep never gets the cache's
 * "prepare" without its "after".
 */
#include <linux/kallsyms.h>
#include <linux/module.h>
#include <linux/notifier.h>
#include <linux/rcupdate.h>
#include <linux/rwsem.h>
#include <linux/string.h>
#include <linux/suspend.h>

static unsigned long lookup;
module_param(lookup, ulong, 0400);
MODULE_PARM_DESC(lookup, "address of kallsyms_lookup_name, from /proc/kallsyms");

/* the firmware cache's notifier, while it is out of the chain */
static struct notifier_block *taken;

static int __init cheip_fwcache_init(void)
{
	unsigned long (*kln)(const char *name);
	struct blocking_notifier_head *chain;
	struct notifier_block *nb;
	char name[KSYM_SYMBOL_LEN];
	unsigned int flags;
	void *notify;
	int ret;

	if (lookup)
		sprint_symbol(name, lookup);
	if (!lookup || !str_has_prefix(name, "kallsyms_lookup_name+0x0/")) {
		pr_err("cheip_fwcache: lookup= points at %#lx, not kallsyms_lookup_name\n", lookup);
		return -EINVAL;
	}
	kln = (void *)lookup;
	chain = (void *)kln("pm_chain_head");
	notify = (void *)kln("fw_pm_notify");
	if (!chain || !notify) {
		pr_err("cheip_fwcache: pm_chain_head or fw_pm_notify not found\n");
		return -ENOENT;
	}

	flags = lock_system_sleep();
	down_read(&chain->rwsem);
	for (nb = rcu_dereference_raw(chain->head); nb; nb = rcu_dereference_raw(nb->next))
		if ((void *)nb->notifier_call == notify)
			break;
	up_read(&chain->rwsem);
	if (!nb) {
		pr_err("cheip_fwcache: fw_pm_notify is not in the PM chain\n");
		ret = -ENOENT;
	} else {
		ret = unregister_pm_notifier(nb);
		if (ret)
			pr_err("cheip_fwcache: unregister_pm_notifier: %d\n", ret);
		else
			taken = nb;
	}
	unlock_system_sleep(flags);
	if (ret)
		return ret;
	pr_info("cheip_fwcache: firmware cache off for sleep\n");
	return 0;
}

static void __exit cheip_fwcache_exit(void)
{
	unsigned int flags;

	flags = lock_system_sleep();
	register_pm_notifier(taken);
	unlock_system_sleep(flags);
	pr_info("cheip_fwcache: firmware cache back on\n");
}

module_init(cheip_fwcache_init);
module_exit(cheip_fwcache_exit);
MODULE_DESCRIPTION("No firmware cache for sleep (Lumia MSM8x26)");
MODULE_LICENSE("GPL");
