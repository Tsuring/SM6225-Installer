// SPDX-License-Identifier: GPL-2.0-only
#include <linux/delay.h>
#include <linux/gpio/consumer.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/regulator/consumer.h>

#include <drm/drm_mipi_dsi.h>
#include <drm/drm_modes.h>
#include <drm/drm_panel.h>
#include <video/mipi_display.h>

struct sm6225_panel {
	struct drm_panel panel;
	struct mipi_dsi_device *dsi;
	struct regulator *vddio;
	struct regulator *vdd;
	struct gpio_desc *boost;
	struct gpio_desc *reset;
};

/* 0xff selects an ILI9881C register page. Other entries are register writes. */
static const u8 sm6225_panel_init[][2] = {
	{ 0xff, 0x03 },
	{ 0x01, 0x00 },
	{ 0x02, 0x00 },
	{ 0x03, 0x72 },
	{ 0x04, 0x00 },
	{ 0x05, 0x00 },
	{ 0x06, 0x09 },
	{ 0x07, 0x00 },
	{ 0x08, 0x00 },
	{ 0x09, 0x00 },
	{ 0x0a, 0x00 },
	{ 0x0b, 0x00 },
	{ 0x0c, 0x00 },
	{ 0x0d, 0x00 },
	{ 0x0e, 0x00 },
	{ 0x0f, 0x00 },
	{ 0x10, 0x00 },
	{ 0x11, 0x00 },
	{ 0x12, 0x00 },
	{ 0x13, 0x00 },
	{ 0x14, 0x00 },
	{ 0x15, 0x00 },
	{ 0x16, 0x00 },
	{ 0x17, 0x00 },
	{ 0x18, 0x00 },
	{ 0x19, 0x00 },
	{ 0x1a, 0x00 },
	{ 0x1b, 0x00 },
	{ 0x1c, 0x00 },
	{ 0x1d, 0x00 },
	{ 0x1e, 0x40 },
	{ 0x1f, 0x80 },
	{ 0x20, 0x05 },
	{ 0x21, 0x02 },
	{ 0x22, 0x00 },
	{ 0x23, 0x00 },
	{ 0x24, 0x00 },
	{ 0x25, 0x00 },
	{ 0x26, 0x00 },
	{ 0x27, 0x00 },
	{ 0x28, 0x33 },
	{ 0x29, 0x22 },
	{ 0x2a, 0x00 },
	{ 0x2b, 0x00 },
	{ 0x2c, 0x00 },
	{ 0x2d, 0x00 },
	{ 0x2e, 0x00 },
	{ 0x2f, 0x00 },
	{ 0x30, 0x00 },
	{ 0x31, 0x00 },
	{ 0x32, 0x00 },
	{ 0x33, 0x00 },
	{ 0x34, 0x04 },
	{ 0x35, 0x00 },
	{ 0x36, 0x00 },
	{ 0x37, 0x00 },
	{ 0x38, 0x3c },
	{ 0x39, 0x00 },
	{ 0x3a, 0x00 },
	{ 0x3b, 0x00 },
	{ 0x3c, 0x00 },
	{ 0x3d, 0x00 },
	{ 0x3e, 0x00 },
	{ 0x3f, 0x00 },
	{ 0x40, 0x00 },
	{ 0x41, 0x00 },
	{ 0x42, 0x00 },
	{ 0x43, 0x00 },
	{ 0x44, 0x00 },
	{ 0x50, 0x10 },
	{ 0x51, 0x32 },
	{ 0x52, 0x54 },
	{ 0x53, 0x76 },
	{ 0x54, 0x98 },
	{ 0x55, 0xba },
	{ 0x56, 0x10 },
	{ 0x57, 0x32 },
	{ 0x58, 0x54 },
	{ 0x59, 0x76 },
	{ 0x5a, 0x98 },
	{ 0x5b, 0xba },
	{ 0x5c, 0xdc },
	{ 0x5d, 0xfe },
	{ 0x5e, 0x00 },
	{ 0x5f, 0x01 },
	{ 0x60, 0x00 },
	{ 0x61, 0x15 },
	{ 0x62, 0x14 },
	{ 0x63, 0x0e },
	{ 0x64, 0x0f },
	{ 0x65, 0x0c },
	{ 0x66, 0x0d },
	{ 0x67, 0x06 },
	{ 0x68, 0x02 },
	{ 0x69, 0x02 },
	{ 0x6a, 0x02 },
	{ 0x6b, 0x02 },
	{ 0x6c, 0x02 },
	{ 0x6d, 0x02 },
	{ 0x6e, 0x07 },
	{ 0x6f, 0x02 },
	{ 0x70, 0x02 },
	{ 0x71, 0x02 },
	{ 0x72, 0x02 },
	{ 0x73, 0x02 },
	{ 0x74, 0x02 },
	{ 0x75, 0x01 },
	{ 0x76, 0x00 },
	{ 0x77, 0x14 },
	{ 0x78, 0x15 },
	{ 0x79, 0x0e },
	{ 0x7a, 0x0f },
	{ 0x7b, 0x0c },
	{ 0x7c, 0x0d },
	{ 0x7d, 0x06 },
	{ 0x7e, 0x02 },
	{ 0x7f, 0x02 },
	{ 0x80, 0x02 },
	{ 0x81, 0x02 },
	{ 0x82, 0x02 },
	{ 0x83, 0x02 },
	{ 0x84, 0x07 },
	{ 0x85, 0x02 },
	{ 0x86, 0x02 },
	{ 0x87, 0x02 },
	{ 0x88, 0x02 },
	{ 0x89, 0x02 },
	{ 0x8a, 0x02 },
	{ 0xff, 0x04 },
	{ 0x6c, 0x15 },
	{ 0x6e, 0x6a },
	{ 0x6f, 0x35 },
	{ 0x3a, 0x24 },
	{ 0x8d, 0x14 },
	{ 0x87, 0xba },
	{ 0x26, 0x76 },
	{ 0xb2, 0xd1 },
	{ 0xb5, 0x27 },
	{ 0x31, 0x75 },
	{ 0x30, 0x03 },
	{ 0x3b, 0x98 },
	{ 0x35, 0x1f },
	{ 0x33, 0x14 },
	{ 0x7a, 0x0f },
	{ 0x38, 0x02 },
	{ 0x39, 0x00 },
	{ 0xff, 0x01 },
	{ 0x22, 0x0a },
	{ 0x31, 0x00 },
	{ 0x53, 0x4e },
	{ 0x55, 0x4e },
	{ 0x50, 0xc7 },
	{ 0x51, 0xc2 },
	{ 0x60, 0x26 },
	{ 0x63, 0x00 },
	{ 0xa0, 0x00 },
	{ 0xa1, 0x16 },
	{ 0xa2, 0x24 },
	{ 0xa3, 0x13 },
	{ 0xa4, 0x16 },
	{ 0xa5, 0x2a },
	{ 0xa6, 0x1e },
	{ 0xa7, 0x20 },
	{ 0xa8, 0x8d },
	{ 0xa9, 0x1d },
	{ 0xaa, 0x29 },
	{ 0xab, 0x82 },
	{ 0xac, 0x1f },
	{ 0xad, 0x20 },
	{ 0xae, 0x54 },
	{ 0xaf, 0x29 },
	{ 0xb0, 0x2c },
	{ 0xb1, 0x51 },
	{ 0xb2, 0x5c },
	{ 0xb3, 0x23 },
	{ 0xc0, 0x00 },
	{ 0xc1, 0x15 },
	{ 0xc2, 0x24 },
	{ 0xc3, 0x13 },
	{ 0xc4, 0x17 },
	{ 0xc5, 0x29 },
	{ 0xc6, 0x1e },
	{ 0xc7, 0x1f },
	{ 0xc8, 0x8c },
	{ 0xc9, 0x1d },
	{ 0xca, 0x29 },
	{ 0xcb, 0x81 },
	{ 0xcc, 0x1f },
	{ 0xcd, 0x20 },
	{ 0xce, 0x55 },
	{ 0xcf, 0x29 },
	{ 0xd0, 0x2d },
	{ 0xd1, 0x51 },
	{ 0xd2, 0x5c },
	{ 0xd3, 0x23 },
	{ 0xff, 0x00 },
	{ 0x35, 0x00 },
};

static const struct drm_display_mode sm6225_panel_mode = {
	.clock = 88738,
	.hdisplay = 800,
	.hsync_start = 1080,
	.hsync_end = 1096,
	.htotal = 1112,
	.vdisplay = 1280,
	.vsync_start = 1310,
	.vsync_end = 1314,
	.vtotal = 1330,
};

static int sm6225_panel_write(struct mipi_dsi_device *dsi, u8 reg, u8 value)
{
	u8 page[] = { 0xff, 0x98, 0x81, value };
	u8 write[] = { reg, value };
	struct mipi_dsi_msg msg = {
		.channel = dsi->channel,
		.type = MIPI_DSI_DCS_LONG_WRITE,
		.flags = MIPI_DSI_MSG_USE_LPM,
		.tx_buf = reg == 0xff ? page : write,
		.tx_len = reg == 0xff ? sizeof(page) : sizeof(write),
	};
	ssize_t ret;

	/* The controller uses long DCS packets for its register table. */
	ret = dsi->host->ops->transfer(dsi->host, &msg);
	return ret < 0 ? ret : 0;
}

static void sm6225_panel_power_off(struct sm6225_panel *ctx)
{
	gpiod_set_value_cansleep(ctx->boost, 0);
	regulator_disable(ctx->vdd);
	regulator_disable(ctx->vddio);
}

static int sm6225_panel_prepare(struct drm_panel *panel)
{
	struct sm6225_panel *ctx = container_of(panel, struct sm6225_panel, panel);
	struct mipi_dsi_multi_context seq = { .dsi = ctx->dsi };
	unsigned int i;
	int ret;

	ret = regulator_enable(ctx->vddio);
	if (ret)
		return ret;
	msleep(20);
	ret = regulator_enable(ctx->vdd);
	if (ret) {
		regulator_disable(ctx->vddio);
		return ret;
	}
	msleep(20);

	gpiod_set_value_cansleep(ctx->boost, 1);
	gpiod_set_value_cansleep(ctx->reset, 1);
	msleep(10);
	gpiod_set_value_cansleep(ctx->reset, 0);
	msleep(10);
	gpiod_set_value_cansleep(ctx->reset, 1);
	msleep(10);

	for (i = 0; i < ARRAY_SIZE(sm6225_panel_init); i++) {
		ret = sm6225_panel_write(ctx->dsi, sm6225_panel_init[i][0],
					sm6225_panel_init[i][1]);
		if (ret)
			goto power_off;
	}

	mipi_dsi_dcs_exit_sleep_mode_multi(&seq);
	mipi_dsi_msleep(&seq, 120);
	mipi_dsi_dcs_set_display_on_multi(&seq);
	mipi_dsi_msleep(&seq, 20);
	ret = seq.accum_err;
	if (!ret)
		return 0;

power_off:
	sm6225_panel_power_off(ctx);
	return dev_err_probe(&ctx->dsi->dev, ret, "Panel initialization failed\n");
}

static int sm6225_panel_unprepare(struct drm_panel *panel)
{
	struct sm6225_panel *ctx = container_of(panel, struct sm6225_panel, panel);
	struct mipi_dsi_device *dsi = ctx->dsi;
	unsigned long flags = dsi->mode_flags;

	/* Send both shutdown commands in HS before removing the rails. */
	dsi->mode_flags &= ~MIPI_DSI_MODE_LPM;
	mipi_dsi_dcs_set_display_off(dsi);
	msleep(50);
	mipi_dsi_dcs_enter_sleep_mode(dsi);
	msleep(120);
	dsi->mode_flags = flags;
	sm6225_panel_power_off(ctx);
	return 0;
}

static int sm6225_panel_get_modes(struct drm_panel *panel,
				 struct drm_connector *connector)
{
	struct drm_display_mode *mode;

	mode = drm_mode_duplicate(connector->dev, &sm6225_panel_mode);
	if (!mode)
		return -ENOMEM;

	drm_mode_set_name(mode);
	mode->type = DRM_MODE_TYPE_DRIVER | DRM_MODE_TYPE_PREFERRED;
	drm_mode_probed_add(connector, mode);
	return 1;
}

static const struct drm_panel_funcs sm6225_panel_funcs = {
	.prepare = sm6225_panel_prepare,
	.unprepare = sm6225_panel_unprepare,
	.get_modes = sm6225_panel_get_modes,
};

static int sm6225_panel_probe(struct mipi_dsi_device *dsi)
{
	struct device *dev = &dsi->dev;
	struct sm6225_panel *ctx;
	int ret;

	ctx = devm_drm_panel_alloc(dev, struct sm6225_panel, panel,
				   &sm6225_panel_funcs, DRM_MODE_CONNECTOR_DSI);
	if (IS_ERR(ctx))
		return PTR_ERR(ctx);

	ctx->dsi = dsi;
	ctx->vddio = devm_regulator_get(dev, "vddio");
	if (IS_ERR(ctx->vddio))
		return dev_err_probe(dev, PTR_ERR(ctx->vddio), "Missing vddio\n");
	ret = regulator_set_voltage(ctx->vddio, 1800000, 1800000);
	if (ret)
		return dev_err_probe(dev, ret, "Cannot set vddio voltage\n");

	ctx->vdd = devm_regulator_get(dev, "vdd");
	if (IS_ERR(ctx->vdd))
		return dev_err_probe(dev, PTR_ERR(ctx->vdd), "Missing vdd\n");

	ctx->boost = devm_gpiod_get(dev, "boost", GPIOD_OUT_LOW);
	if (IS_ERR(ctx->boost))
		return dev_err_probe(dev, PTR_ERR(ctx->boost), "Missing boost GPIO\n");
	ctx->reset = devm_gpiod_get(dev, "reset", GPIOD_OUT_LOW);
	if (IS_ERR(ctx->reset))
		return dev_err_probe(dev, PTR_ERR(ctx->reset), "Missing reset GPIO\n");

	ctx->panel.prepare_prev_first = true;
	ret = drm_panel_of_backlight(&ctx->panel);
	if (ret)
		return dev_err_probe(dev, ret, "Cannot get the backlight\n");

	dsi->lanes = 4;
	dsi->format = MIPI_DSI_FMT_RGB888;
	dsi->mode_flags = MIPI_DSI_MODE_VIDEO | MIPI_DSI_MODE_VIDEO_SYNC_PULSE |
			  MIPI_DSI_MODE_VIDEO_NO_HFP | MIPI_DSI_MODE_LPM;
	mipi_dsi_set_drvdata(dsi, ctx);
	drm_panel_add(&ctx->panel);

	ret = mipi_dsi_attach(dsi);
	if (ret)
		drm_panel_remove(&ctx->panel);

	return ret;
}

static void sm6225_panel_remove(struct mipi_dsi_device *dsi)
{
	struct sm6225_panel *ctx = mipi_dsi_get_drvdata(dsi);

	mipi_dsi_detach(dsi);
	drm_panel_remove(&ctx->panel);
}

static const struct of_device_id sm6225_panel_match[] = {
	{ .compatible = "qcom,sm6225-ili9881c" },
	{ }
};
MODULE_DEVICE_TABLE(of, sm6225_panel_match);

static struct mipi_dsi_driver sm6225_panel_driver = {
	.probe = sm6225_panel_probe,
	.remove = sm6225_panel_remove,
	.driver = {
		.name = "panel-sm6225-ili9881c",
		.of_match_table = sm6225_panel_match,
	},
};
module_mipi_dsi_driver(sm6225_panel_driver);

MODULE_DESCRIPTION("ILI9881C 800x1280 DSI panel for SM6225");
MODULE_LICENSE("GPL");
