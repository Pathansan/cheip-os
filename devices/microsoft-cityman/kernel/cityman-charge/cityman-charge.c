// SPDX-License-Identifier: GPL-2.0-only
/*
 * Charger set-up of the Microsoft Lumia 950 XL (PMI8994 SMBCHG).
 *
 * The firmware leaves the charger at one of two extremes: 3.60 V and 300 mA (a
 * battery above 3.6 V is never charged), or 4.42 V with no useful current limit.
 * This sets careful limits while a charger is there. When the battery is hot or
 * cold, its temperature is unknown, or the module goes, it sets 3.60 V and
 * 300 mA itself: the firmware's values may charge a hot battery at full speed.
 *
 * Register map and tables: qpnp-smbcharger.c of Qualcomm's 3.10 kernel.
 */
#include <linux/module.h>
#include <linux/platform_device.h>
#include <linux/power_supply.h>
#include <linux/regmap.h>
#include <linux/workqueue.h>

#define FCC_CFG		0x10f2	/* battery current, index into the table */
#define FV_CFG		0x10f4	/* battery voltage: 3.60 V + 20 mV * (n - 5) */
#define CMD_IL		0x1340
#define CMD_IL_HC	BIT(0)	/* use IL_CFG, not the 100/500 mA of a PC */
#define IL_CFG		0x13f2	/* USB current, same table */
#define CHGPTH_CFG	0x13f4
#define USB51_PIN	(BIT(1) | BIT(2))	/* a pin, not CMD_IL, picks the USB mode */
#define USB_RT_STS	0x1310
#define USB_SRC_DET	BIT(2)
#define IDEV_STS	0x1608	/* bit 4 PC, 5 other, 6 DCP, 7 CDP */
#define IDEV_CHARGER	(BIT(5) | BIT(6) | BIT(7))
#define SEC_ACCESS	0xd0
#define SEC_VALUE	0xa5

#define FV_4200MV	0x23
#define FV_3600MV	0x05	/* below any battery in use: no charge */
#define IDX_300MA	0x00
#define IDX_1000MA	0x0b
#define IDX_1500MA	0x10
#define HOT		480	/* 0.1 degC */
#define COOL		450
#define COLD		50

static struct device *batt;
static struct regmap *map;
static unsigned int old_il, old_cmd, old_pth;
static bool hot;
static int state = -1;
static struct delayed_work work;

static int put_sec(unsigned int reg, unsigned int mask, unsigned int val)
{
	unsigned int v;
	int i, ret;

	for (i = 0; i < 3; i++) {
		ret = regmap_read(map, reg, &v);
		if (ret)
			return ret;
		if ((v & mask) == (val & mask))
			return 0;
		ret = regmap_write(map, (reg & 0xff00) | SEC_ACCESS, SEC_VALUE);
		if (!ret)
			ret = regmap_write(map, reg, (v & ~mask) | (val & mask));
		if (ret)
			return ret;
	}
	ret = regmap_read(map, reg, &v);
	if (!ret && (v & mask) != (val & mask))
		ret = -EIO;
	return ret;
}

/* No charge; the USB side as the firmware had it, so that it feeds the phone. */
static int stop_charge(void)
{
	int ret = put_sec(FV_CFG, 0x3f, FV_3600MV);

	ret = put_sec(FCC_CFG, 0x1f, IDX_300MA) ?: ret;
	ret = regmap_update_bits(map, CMD_IL, CMD_IL_HC, old_cmd) ?: ret;
	ret = put_sec(CHGPTH_CFG, USB51_PIN, old_pth) ?: ret;
	return put_sec(IL_CFG, 0x1f, old_il) ?: ret;
}

static bool temp_ok(void)
{
	struct power_supply *psy = power_supply_get_by_name("battery");
	union power_supply_propval v;
	int ret;

	if (!psy)
		return false;
	ret = power_supply_get_property(psy, POWER_SUPPLY_PROP_TEMP, &v);
	power_supply_put(psy);
	if (ret)
		return false;
	if (v.intval >= HOT)
		hot = true;
	else if (v.intval <= COOL)
		hot = false;
	return !hot && v.intval >= COLD;
}

/* 0: no charge, 1: charging from a PC, 2: from a charger */
static void tick(struct work_struct *w)
{
	unsigned int rt = 0, id = 0;
	int want = 0, ret;

	ret = regmap_read(map, USB_RT_STS, &rt) ?: regmap_read(map, IDEV_STS, &id);
	if (!ret && (rt & USB_SRC_DET) && temp_ok())
		want = (id & IDEV_CHARGER) ? 2 : 1;

	if (want) {
		/*
		 * Some starts of the firmware leave the USB mode to a pin,
		 * which holds every charger at 500 mA.
		 */
		ret = put_sec(CHGPTH_CFG, USB51_PIN, 0);
		/* the current limits first, the voltage starts the charge */
		if (!ret && want == 2)
			ret = put_sec(IL_CFG, 0x1f, IDX_1500MA);
		ret = ret ?: regmap_update_bits(map, CMD_IL, CMD_IL_HC,
						want == 2 ? CMD_IL_HC : 0);
		ret = ret ?: put_sec(FCC_CFG, 0x1f, IDX_1000MA);
		ret = ret ?: put_sec(FV_CFG, 0x3f, FV_4200MV);
		if (ret)
			stop_charge();
	} else {
		ret = stop_charge() ?: ret;
	}
	if (want != state || ret)
		dev_info(batt, "charge set-up %d (source 0x%02x): %d\n", want, id, ret);
	state = want;
	schedule_delayed_work(&work, 10 * HZ);
}

static int __init charge_init(void)
{
	unsigned int old_fv, old_fcc;
	int ret;

	batt = bus_find_device_by_name(&platform_bus_type, NULL,
				       "fc4cf000.spmi:pmic@2:battery@1000");
	if (!batt)
		return -ENODEV;
	map = dev_get_regmap(batt->parent, NULL);
	ret = map ? 0 : -ENODEV;
	ret = ret ?: regmap_read(map, FV_CFG, &old_fv);
	ret = ret ?: regmap_read(map, FCC_CFG, &old_fcc);
	ret = ret ?: regmap_read(map, IL_CFG, &old_il);
	ret = ret ?: regmap_read(map, CMD_IL, &old_cmd);
	ret = ret ?: regmap_read(map, CHGPTH_CFG, &old_pth);
	if (ret) {
		put_device(batt);
		return ret;
	}
	dev_info(batt, "firmware's charger values: %02x %02x %02x %02x %02x\n",
		 old_fv, old_fcc, old_il, old_cmd, old_pth);
	INIT_DELAYED_WORK(&work, tick);
	schedule_delayed_work(&work, 0);
	return 0;
}

static void __exit charge_exit(void)
{
	cancel_delayed_work_sync(&work);
	if (stop_charge())
		dev_err(batt, "the charge is not stopped\n");
	put_device(batt);
}

module_init(charge_init);
module_exit(charge_exit);
MODULE_DESCRIPTION("Lumia 950 XL charger set-up");
MODULE_LICENSE("GPL");
