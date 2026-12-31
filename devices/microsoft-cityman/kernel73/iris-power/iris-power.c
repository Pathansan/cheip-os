// SPDX-License-Identifier: GPL-2.0
/*
 * Powers the iris camera of the Lumia 950 XL while it is loaded, in the order
 * of the phone's own ACPI tables (device CAMT), so that its address can be
 * looked for on the camera buses. The infrared lamp is not touched.
 */
#include <linux/clk.h>
#include <linux/clk-provider.h>
#include <linux/delay.h>
#include <linux/gpio/consumer.h>
#include <linux/gpio/driver.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/of_clk.h>
#include <linux/platform_device.h>
#include <linux/regulator/consumer.h>
#include <dt-bindings/clock/qcom,mmcc-msm8994.h>

#define FRONT "/soc@0/cci@fda0c000/i2c-bus@0/camera@10"
#define RESET_PIN 102

extern u8 __dtbo_iris_overlay_begin[], __dtbo_iris_overlay_end[];

struct iris {
	struct regulator *vana, *vio;
	struct clk *mclk;
	struct gpio_desc *reset;
};

static int iris_on(struct iris *s)
{
	int ret = regulator_enable(s->vana);

	if (ret)
		return ret;
	usleep_range(1000, 1500);
	ret = regulator_enable(s->vio);
	if (ret)
		goto vana;
	usleep_range(1000, 1500);
	ret = clk_set_rate(s->mclk, 9600000);
	if (!ret)
		ret = clk_prepare_enable(s->mclk);
	if (ret)
		goto vio;
	usleep_range(1000, 1500);
	gpiod_set_raw_value_cansleep(s->reset, 1);
	usleep_range(5000, 6000);
	return 0;
vio:
	regulator_disable(s->vio);
vana:
	regulator_disable(s->vana);
	return ret;
}

static int iris_probe(struct platform_device *pdev)
{
	struct device *dev = &pdev->dev;
	struct device_node *front, *own = dev->of_node;
	struct of_phandle_args a;
	struct gpio_device *gdev;
	struct iris *s;
	int ret;

	s = devm_kzalloc(dev, sizeof(*s), GFP_KERNEL);
	if (!s)
		return -ENOMEM;
	front = of_find_node_by_path(FRONT);
	if (!front)
		return -ENODEV;

	/* 2.8 V and 1.8 V: the front camera has the same two */
	dev->of_node = front;
	s->vana = devm_regulator_get(dev, "vana");
	s->vio = devm_regulator_get(dev, "vio");
	dev->of_node = own;

	ret = of_parse_phandle_with_args(front, "clocks", "#clock-cells", 0, &a);
	if (!ret) {
		a.args[0] = CAMSS_MCLK1_CLK;
		s->mclk = of_clk_get_from_provider(&a);
		of_node_put(a.np);
	}
	if (ret || IS_ERR(s->vana) || IS_ERR(s->vio) || IS_ERR(s->mclk)) {
		of_node_put(front);
		return dev_err_probe(dev, ret ?: -ENODEV, "a supply or the clock is missing\n");
	}
	ret = of_parse_phandle_with_args(front, "reset-gpios", "#gpio-cells", 0, &a);
	of_node_put(front);
	if (ret)
		goto put;
	gdev = gpio_device_find_by_fwnode(of_fwnode_handle(a.np));
	of_node_put(a.np);
	if (!gdev) {
		ret = -ENODEV;
		goto put;
	}
	s->reset = gpio_device_get_desc(gdev, RESET_PIN);
	gpio_device_put(gdev);
	if (IS_ERR(s->reset)) {
		ret = PTR_ERR(s->reset);
		goto put;
	}
	ret = gpiod_direction_output_raw(s->reset, 0);
	if (!ret)
		ret = iris_on(s);
	if (ret)
		goto put;
	platform_set_drvdata(pdev, s);
	dev_info(dev, "on: %s at %lu Hz, %d and %d uV\n", __clk_get_name(s->mclk), clk_get_rate(s->mclk),
		 regulator_get_voltage(s->vana), regulator_get_voltage(s->vio));
	return 0;
put:
	clk_put(s->mclk);
	return ret;
}

static void iris_remove(struct platform_device *pdev)
{
	struct iris *s = platform_get_drvdata(pdev);

	gpiod_set_raw_value_cansleep(s->reset, 0);
	usleep_range(1000, 1500);
	clk_disable_unprepare(s->mclk);
	clk_put(s->mclk);
	regulator_disable(s->vio);
	regulator_disable(s->vana);
	dev_info(&pdev->dev, "off\n");
}

static const struct of_device_id iris_match[] = {
	{ .compatible = "cityman,iris-power" },
	{ }
};

static struct platform_driver iris_driver = {
	.probe = iris_probe,
	.remove = iris_remove,
	.driver = { .name = "cityman-iris-power", .of_match_table = iris_match },
};

static int overlay;

static int __init iris_init(void)
{
	int ret = platform_driver_register(&iris_driver);

	if (ret)
		return ret;
	ret = of_overlay_fdt_apply(__dtbo_iris_overlay_begin,
				   __dtbo_iris_overlay_end - __dtbo_iris_overlay_begin, &overlay, NULL);
	if (ret) {
		if (overlay)
			of_overlay_remove(&overlay);
		platform_driver_unregister(&iris_driver);
	}
	return ret;
}

static void __exit iris_exit(void)
{
	of_overlay_remove(&overlay);
	platform_driver_unregister(&iris_driver);
}

module_init(iris_init);
module_exit(iris_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Powers the iris camera of the Lumia 950 XL for a test");
