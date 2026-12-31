// SPDX-License-Identifier: GPL-2.0-only
/*
 * The iris camera of the Microsoft Lumia 950 XL: a grey 1920x1088 sensor
 * behind an infrared filter, RAW10 over one lane of CSIPHY2, whose other half
 * belongs to the front camera. The register values are those of the module's
 * calibration file. The infrared lamp is not driven here.
 */
#include <linux/clk.h>
#include <linux/delay.h>
#include <linux/gpio/consumer.h>
#include <linux/i2c.h>
#include <linux/module.h>
#include <linux/pm_runtime.h>
#include <linux/regmap.h>
#include <linux/regulator/consumer.h>
#include <media/v4l2-cci.h>
#include <media/v4l2-ctrls.h>
#include <media/v4l2-device.h>
#include <media/v4l2-fwnode.h>

#define IRIS_XCLK_HZ		9600000
#define IRIS_REG_ID		CCI_REG16(0x0000)
#define IRIS_ID			0x0861
#define IRIS_REG_MODE_SELECT	CCI_REG8(0x0100)
#define IRIS_REG_HOLD		CCI_REG8(0x0104)
#define IRIS_REG_EXPOSURE	CCI_REG16(0x0202)
#define IRIS_REG_GAIN		CCI_REG16(0x0204)
#define IRIS_REG_VTS		CCI_REG16(0x0340)
#define IRIS_REG_TEST_PATTERN	CCI_REG16(0x0600)

#define IRIS_WIDTH		1920
#define IRIS_HEIGHT		1088
#define IRIS_HTS		2100
#define IRIS_VTS		1116
#define IRIS_CODE		MEDIA_BUS_FMT_Y10_1X10
/* 9.6 MHz * 146 / 2 on the one lane, two bits a clock */
#define IRIS_LINK_FREQ		350400000ULL
#define IRIS_PIXEL_RATE		70080000ULL

static const struct reg_sequence iris_init[] = {
	{ 0x3000, 0x5b }, { 0x3001, 0x1f }, { 0x3002, 0x0f }, { 0x3039, 0x1c },
	{ 0x303a, 0x1c }, { 0x303c, 0x03 }, { 0x303d, 0x03 }, { 0x3053, 0xc0 },
	{ 0x306b, 0x08 }, { 0x3096, 0x9a }, { 0x3097, 0x79 }, { 0x30a0, 0x82 },
	{ 0x30ab, 0x30 }, { 0x30cf, 0x70 }, { 0x30d2, 0x30 }, { 0x30d6, 0x06 },
	{ 0x30db, 0x01 }, { 0x314e, 0x6c }, { 0x314f, 0x66 }, { 0x3150, 0x66 },
	{ 0x3151, 0x60 }, { 0x3152, 0x0f }, { 0x315b, 0x11 }, { 0x315c, 0x11 },
	{ 0x3169, 0x77 }, { 0x316a, 0x77 }, { 0x3170, 0x44 }, { 0x3171, 0x44 },
	{ 0x3173, 0x30 }, { 0x31dc, 0xf0 }, { 0x3200, 0x12 }, { 0x3205, 0x80 },
	{ 0x3284, 0x06 }, { 0x3285, 0x03 }, { 0x3286, 0x02 }, { 0x328a, 0x03 },
	{ 0x328b, 0x02 }, { 0x3290, 0xa0 }, { 0x32a8, 0x04 }, { 0x32b3, 0x10 },
	{ 0x32b4, 0x1f }, { 0x32b7, 0x3b }, { 0x32bb, 0x0f }, { 0x32bc, 0x0f },
	{ 0x32be, 0x04 }, { 0x32bf, 0x0f }, { 0x32c0, 0x0f }, { 0x32f7, 0x03 },
	{ 0x3307, 0x38 }, { 0x3308, 0x37 }, { 0x3309, 0x0d }, { 0x342a, 0x20 },
	{ 0x342b, 0x11 }, { 0x3439, 0x11 }, { 0x0801, 0x40 }, { 0x0805, 0x38 },
	{ 0x0210, 0x01 }, { 0x0211, 0x00 }, { 0x0212, 0x01 }, { 0x0213, 0x02 },
	{ 0x0214, 0x01 }, { 0x0215, 0x01 }, { 0x0216, 0x01 }, { 0x0217, 0x03 },
	{ 0x323a, 0x80 }, { 0x323e, 0x02 }, { 0x323f, 0x00 }, { 0x3251, 0x6e },
	{ 0x3252, 0xa5 }, { 0x3253, 0x78 }, { 0x3254, 0x95 }, { 0x3255, 0x82 },
	{ 0x3256, 0x49 }, { 0x3257, 0x72 }, { 0x3258, 0x57 }, { 0x3259, 0x1e },
	{ 0x325a, 0x1e }, { 0x325b, 0x14 }, { 0x325c, 0x14 }, { 0x325d, 0x28 },
	{ 0x325e, 0x28 }, { 0x325f, 0x3c }, { 0x3260, 0x3c }, { 0x3271, 0xc0 },
	{ 0x3272, 0x00 }, { 0x3273, 0x40 }, { 0x3237, 0x00 },
};

static const struct reg_sequence iris_1920x1088[] = {
	{ 0x0130, 0x09 }, { 0x0131, 0x9a }, { 0x0111, 0x00 }, { 0x0112, 0x0a },
	{ 0x0113, 0x0a }, { 0x0114, 0x00 }, { 0x0300, 0x00 }, { 0x0301, 0x02 },
	{ 0x0302, 0x00 }, { 0x0303, 0x0a }, { 0x0304, 0x00 }, { 0x0305, 0x01 },
	{ 0x0306, 0x00 }, { 0x0307, 0x92 }, { 0x0308, 0x00 }, { 0x0309, 0x08 },
	{ 0x030a, 0x00 }, { 0x030b, 0x01 }, { 0x034c, 0x07 }, { 0x034d, 0x80 },
	{ 0x034e, 0x04 }, { 0x034f, 0x40 }, { 0x0342, 0x08 }, { 0x0343, 0x34 },
	{ 0x0a06, 0x01 }, { 0x0a0a, 0x00 }, { 0x0820, 0x02 }, { 0x0821, 0xbc },
	{ 0x0822, 0xcc }, { 0x0823, 0xcc },
};

static const s64 iris_link_freqs[] = { IRIS_LINK_FREQ };
static const char * const iris_patterns[] = {
	"Disabled", "Solid colour", "Colour bars", "Fade to grey colour bars", "PN9",
};
static const char * const iris_supply_names[] = { "vana", "vio" };

struct iris {
	struct device *dev;
	struct regmap *regmap;
	struct clk *xclk;
	struct gpio_desc *reset;
	struct regulator_bulk_data supplies[ARRAY_SIZE(iris_supply_names)];
	struct v4l2_subdev sd;
	struct media_pad pad;
	struct v4l2_ctrl_handler ctrls;
};

static struct iris *to_iris(struct v4l2_subdev *sd)
{
	return container_of(sd, struct iris, sd);
}

/* The order of the phone's own tables: 2.8 V, 1.8 V, clock, reset */
static int iris_power_on(struct device *dev)
{
	struct iris *s = to_iris(dev_get_drvdata(dev));
	int ret;

	ret = regulator_enable(s->supplies[0].consumer);
	if (ret)
		return ret;
	usleep_range(1000, 1500);
	ret = regulator_enable(s->supplies[1].consumer);
	if (ret)
		goto vana;
	usleep_range(1000, 1500);
	ret = clk_prepare_enable(s->xclk);
	if (ret)
		goto vio;
	usleep_range(1000, 1500);
	gpiod_set_value_cansleep(s->reset, 0);
	usleep_range(5000, 6000);
	return 0;
vio:
	regulator_disable(s->supplies[1].consumer);
vana:
	regulator_disable(s->supplies[0].consumer);
	return ret;
}

static int iris_power_off(struct device *dev)
{
	struct iris *s = to_iris(dev_get_drvdata(dev));

	gpiod_set_value_cansleep(s->reset, 1);
	usleep_range(1000, 1500);
	clk_disable_unprepare(s->xclk);
	regulator_disable(s->supplies[1].consumer);
	regulator_disable(s->supplies[0].consumer);
	return 0;
}

static int iris_set_ctrl(struct v4l2_ctrl *ctrl)
{
	struct iris *s = container_of(ctrl->handler, struct iris, ctrls);
	int ret = 0;

	if (!pm_runtime_get_if_active(s->dev))
		return 0;
	switch (ctrl->id) {
	case V4L2_CID_EXPOSURE:
		cci_write(s->regmap, IRIS_REG_EXPOSURE, ctrl->val, &ret);
		break;
	case V4L2_CID_ANALOGUE_GAIN:
		cci_write(s->regmap, IRIS_REG_GAIN, ctrl->val, &ret);
		break;
	case V4L2_CID_TEST_PATTERN:
		cci_write(s->regmap, IRIS_REG_TEST_PATTERN, ctrl->val, &ret);
		break;
	default:
		break;
	}
	pm_runtime_put(s->dev);
	return ret;
}

static const struct v4l2_ctrl_ops iris_ctrl_ops = { .s_ctrl = iris_set_ctrl };

static int iris_init_controls(struct iris *s)
{
	struct v4l2_ctrl_handler *hdl = &s->ctrls;
	const struct v4l2_ctrl_ops *ops = &iris_ctrl_ops;
	struct v4l2_fwnode_device_properties props;
	struct v4l2_ctrl *ctrl;
	int ret;

	v4l2_ctrl_handler_init(hdl, 9);
	ctrl = v4l2_ctrl_new_int_menu(hdl, NULL, V4L2_CID_LINK_FREQ, 0, 0, iris_link_freqs);
	if (ctrl)
		ctrl->flags |= V4L2_CTRL_FLAG_READ_ONLY;
	v4l2_ctrl_new_std(hdl, NULL, V4L2_CID_PIXEL_RATE, IRIS_PIXEL_RATE, IRIS_PIXEL_RATE, 1, IRIS_PIXEL_RATE);
	ctrl = v4l2_ctrl_new_std(hdl, NULL, V4L2_CID_HBLANK, IRIS_HTS - IRIS_WIDTH, IRIS_HTS - IRIS_WIDTH, 1,
				 IRIS_HTS - IRIS_WIDTH);
	if (ctrl)
		ctrl->flags |= V4L2_CTRL_FLAG_READ_ONLY;
	ctrl = v4l2_ctrl_new_std(hdl, NULL, V4L2_CID_VBLANK, IRIS_VTS - IRIS_HEIGHT, IRIS_VTS - IRIS_HEIGHT, 1,
				 IRIS_VTS - IRIS_HEIGHT);
	if (ctrl)
		ctrl->flags |= V4L2_CTRL_FLAG_READ_ONLY;
	v4l2_ctrl_new_std(hdl, ops, V4L2_CID_EXPOSURE, 4, IRIS_VTS - 8, 1, IRIS_VTS - 8);
	v4l2_ctrl_new_std(hdl, ops, V4L2_CID_ANALOGUE_GAIN, 0, 0x1ff, 1, 0);
	v4l2_ctrl_new_std_menu_items(hdl, ops, V4L2_CID_TEST_PATTERN, ARRAY_SIZE(iris_patterns) - 1, 0, 0,
				     iris_patterns);
	ret = v4l2_fwnode_device_parse(s->dev, &props);
	if (!ret)
		ret = v4l2_ctrl_new_fwnode_properties(hdl, ops, &props);
	if (!ret)
		ret = hdl->error;
	if (ret)
		v4l2_ctrl_handler_free(hdl);
	else
		s->sd.ctrl_handler = hdl;
	return ret;
}

static int iris_enable_streams(struct v4l2_subdev *sd, struct v4l2_subdev_state *state, u32 pad, u64 mask)
{
	struct iris *s = to_iris(sd);
	u64 vts = 0;
	int ret;

	ret = pm_runtime_resume_and_get(s->dev);
	if (ret)
		return ret;
	ret = regmap_multi_reg_write(s->regmap, iris_init, ARRAY_SIZE(iris_init));
	if (!ret)
		ret = regmap_multi_reg_write(s->regmap, iris_1920x1088, ARRAY_SIZE(iris_1920x1088));
	cci_write(s->regmap, IRIS_REG_VTS, IRIS_VTS, &ret);
	if (!ret)
		ret = __v4l2_ctrl_handler_setup(&s->ctrls);
	cci_write(s->regmap, IRIS_REG_MODE_SELECT, 1, &ret);
	cci_read(s->regmap, IRIS_REG_VTS, &vts, &ret);
	if (ret) {
		dev_err(s->dev, "start failed: %d\n", ret);
		pm_runtime_put(s->dev);
		return ret;
	}
	dev_info(s->dev, "streaming, %llu lines\n", vts);
	return 0;
}

static int iris_disable_streams(struct v4l2_subdev *sd, struct v4l2_subdev_state *state, u32 pad, u64 mask)
{
	struct iris *s = to_iris(sd);
	int ret = 0;

	cci_write(s->regmap, IRIS_REG_MODE_SELECT, 0, &ret);
	pm_runtime_put(s->dev);
	return ret;
}

static void iris_fill(struct v4l2_mbus_framefmt *f)
{
	*f = (struct v4l2_mbus_framefmt) {
		.width = IRIS_WIDTH, .height = IRIS_HEIGHT, .code = IRIS_CODE,
		.field = V4L2_FIELD_NONE, .colorspace = V4L2_COLORSPACE_RAW,
		.ycbcr_enc = V4L2_YCBCR_ENC_601, .quantization = V4L2_QUANTIZATION_FULL_RANGE,
		.xfer_func = V4L2_XFER_FUNC_NONE,
	};
}

static int iris_enum_code(struct v4l2_subdev *sd, struct v4l2_subdev_state *state,
			  struct v4l2_subdev_mbus_code_enum *c)
{
	if (c->index)
		return -EINVAL;
	c->code = IRIS_CODE;
	return 0;
}

static int iris_enum_size(struct v4l2_subdev *sd, struct v4l2_subdev_state *state,
			  struct v4l2_subdev_frame_size_enum *f)
{
	if (f->index || f->code != IRIS_CODE)
		return -EINVAL;
	f->min_width = f->max_width = IRIS_WIDTH;
	f->min_height = f->max_height = IRIS_HEIGHT;
	return 0;
}

static int iris_set_fmt(struct v4l2_subdev *sd, struct v4l2_subdev_state *state, struct v4l2_subdev_format *f)
{
	iris_fill(&f->format);
	*v4l2_subdev_state_get_format(state, 0) = f->format;
	return 0;
}

static int iris_get_selection(struct v4l2_subdev *sd, struct v4l2_subdev_state *state,
			      struct v4l2_subdev_selection *sel)
{
	switch (sel->target) {
	case V4L2_SEL_TGT_CROP:
	case V4L2_SEL_TGT_CROP_DEFAULT:
	case V4L2_SEL_TGT_CROP_BOUNDS:
	case V4L2_SEL_TGT_NATIVE_SIZE:
		sel->r = (struct v4l2_rect) { 0, 0, IRIS_WIDTH, IRIS_HEIGHT };
		return 0;
	}
	return -EINVAL;
}

static int iris_init_state(struct v4l2_subdev *sd, struct v4l2_subdev_state *state)
{
	iris_fill(v4l2_subdev_state_get_format(state, 0));
	return 0;
}

static const struct v4l2_subdev_video_ops iris_video_ops = { .s_stream = v4l2_subdev_s_stream_helper };
static const struct v4l2_subdev_pad_ops iris_pad_ops = {
	.enum_mbus_code = iris_enum_code,
	.enum_frame_size = iris_enum_size,
	.get_fmt = v4l2_subdev_get_fmt,
	.set_fmt = iris_set_fmt,
	.get_selection = iris_get_selection,
	.enable_streams = iris_enable_streams,
	.disable_streams = iris_disable_streams,
};
static const struct v4l2_subdev_ops iris_ops = { .video = &iris_video_ops, .pad = &iris_pad_ops };
static const struct v4l2_subdev_internal_ops iris_internal_ops = { .init_state = iris_init_state };

static int iris_probe(struct i2c_client *client)
{
	struct device *dev = &client->dev;
	struct iris *s;
	u64 id = 0;
	int ret, i;

	s = devm_kzalloc(dev, sizeof(*s), GFP_KERNEL);
	if (!s)
		return -ENOMEM;
	s->dev = dev;
	v4l2_i2c_subdev_init(&s->sd, client, &iris_ops);
	s->sd.internal_ops = &iris_internal_ops;
	s->regmap = devm_cci_regmap_init_i2c(client, 16);
	if (IS_ERR(s->regmap))
		return PTR_ERR(s->regmap);
	s->xclk = devm_clk_get(dev, NULL);
	if (IS_ERR(s->xclk))
		return dev_err_probe(dev, PTR_ERR(s->xclk), "no clock\n");
	if (clk_get_rate(s->xclk) != IRIS_XCLK_HZ)
		return dev_err_probe(dev, -EINVAL, "clock at %lu Hz\n", clk_get_rate(s->xclk));
	s->reset = devm_gpiod_get(dev, "reset", GPIOD_OUT_HIGH);
	if (IS_ERR(s->reset))
		return dev_err_probe(dev, PTR_ERR(s->reset), "no reset\n");
	for (i = 0; i < ARRAY_SIZE(iris_supply_names); i++)
		s->supplies[i].supply = iris_supply_names[i];
	ret = devm_regulator_bulk_get(dev, ARRAY_SIZE(s->supplies), s->supplies);
	if (ret)
		return dev_err_probe(dev, ret, "no supplies\n");

	for (i = 0; i < 3; i++) {
		ret = iris_power_on(dev);
		if (ret)
			return ret;
		ret = cci_read(s->regmap, IRIS_REG_ID, &id, NULL);
		if (!ret && id == IRIS_ID)
			break;
		iris_power_off(dev);
		msleep(50);
	}
	if (i == 3)
		return dev_err_probe(dev, ret ?: -ENODEV, "no iris camera, id %#llx\n", id);

	ret = iris_init_controls(s);
	if (ret)
		goto off;
	s->sd.flags |= V4L2_SUBDEV_FL_HAS_DEVNODE;
	s->sd.entity.function = MEDIA_ENT_F_CAM_SENSOR;
	s->pad.flags = MEDIA_PAD_FL_SOURCE;
	ret = media_entity_pads_init(&s->sd.entity, 1, &s->pad);
	if (ret)
		goto ctrls;
	s->sd.state_lock = s->ctrls.lock;
	ret = v4l2_subdev_init_finalize(&s->sd);
	if (ret)
		goto entity;
	pm_runtime_set_active(dev);
	pm_runtime_enable(dev);
	ret = v4l2_async_register_subdev_sensor(&s->sd);
	if (ret)
		goto pm;
	pm_runtime_idle(dev);
	dev_info(dev, "iris camera found\n");
	return 0;
pm:
	pm_runtime_disable(dev);
	pm_runtime_set_suspended(dev);
	v4l2_subdev_cleanup(&s->sd);
entity:
	media_entity_cleanup(&s->sd.entity);
ctrls:
	v4l2_ctrl_handler_free(&s->ctrls);
off:
	iris_power_off(dev);
	return ret;
}

static void iris_remove(struct i2c_client *client)
{
	struct v4l2_subdev *sd = i2c_get_clientdata(client);
	struct iris *s = to_iris(sd);

	v4l2_async_unregister_subdev(sd);
	v4l2_subdev_cleanup(sd);
	media_entity_cleanup(&sd->entity);
	v4l2_ctrl_handler_free(&s->ctrls);
	pm_runtime_disable(s->dev);
	if (!pm_runtime_status_suspended(s->dev))
		iris_power_off(s->dev);
	pm_runtime_set_suspended(s->dev);
}

static DEFINE_RUNTIME_DEV_PM_OPS(iris_pm, iris_power_off, iris_power_on, NULL);

static const struct of_device_id iris_match[] = {
	{ .compatible = "msft,cityman-iris" },
	{ }
};
MODULE_DEVICE_TABLE(of, iris_match);

static struct i2c_driver iris_driver = {
	.driver = { .name = "cityman-iris", .of_match_table = iris_match, .pm = pm_ptr(&iris_pm) },
	.probe = iris_probe,
	.remove = iris_remove,
};
module_i2c_driver(iris_driver);
MODULE_DESCRIPTION("Iris camera of the Lumia 950 XL");
MODULE_LICENSE("GPL");
