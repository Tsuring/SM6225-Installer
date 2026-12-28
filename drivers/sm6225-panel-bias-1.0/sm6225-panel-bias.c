// SPDX-License-Identifier: GPL-2.0-only
/* Read back the two panel bias selectors without changing panel power. */
#include <linux/i2c.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/slab.h>

struct sm6225_bias {
	unsigned int target_uv[2];
};

static int sm6225_bias_read(struct i2c_client *client, u8 reg, unsigned int *uv)
{
	u8 selector;
	struct i2c_msg msgs[] = {
		{ .addr = client->addr, .len = 1, .buf = &reg },
		{ .addr = client->addr, .flags = I2C_M_RD, .len = 1, .buf = &selector },
	};
	int ret;

	ret = i2c_transfer(client->adapter, msgs, ARRAY_SIZE(msgs));
	if (ret < 0)
		return ret;
	if (ret != ARRAY_SIZE(msgs))
		return -EIO;
	if (selector > 25)
		return -ERANGE;

	*uv = 4000000 + 100000 * selector;
	return 0;
}

/* Probe-time targets only. Reading sysfs never starts a new transfer. */
static ssize_t target0_uv_show(struct device *dev,
			       struct device_attribute *attr, char *buf)
{
	const struct sm6225_bias *bias = dev_get_drvdata(dev);

	return sysfs_emit(buf, "%u\n", bias->target_uv[0]);
}
static DEVICE_ATTR_RO(target0_uv);

static ssize_t target1_uv_show(struct device *dev,
			       struct device_attribute *attr, char *buf)
{
	const struct sm6225_bias *bias = dev_get_drvdata(dev);

	return sysfs_emit(buf, "%u\n", bias->target_uv[1]);
}
static DEVICE_ATTR_RO(target1_uv);

static struct attribute *sm6225_bias_attrs[] = {
	&dev_attr_target0_uv.attr,
	&dev_attr_target1_uv.attr,
	NULL
};
ATTRIBUTE_GROUPS(sm6225_bias);

static int sm6225_bias_probe(struct i2c_client *client)
{
	struct device_node *bus;
	struct sm6225_bias *bias;
	int ret, i;

	if (client->addr != 0x3e || client->flags & I2C_CLIENT_TEN ||
	    !of_machine_is_compatible("qcom,sm6225-qcm4325"))
		return -ENODEV;
	bus = of_find_node_by_path("/soc@0/geniqup@4ac0000/i2c@4a88000");
	if (!bus)
		return -ENODEV;
	ret = client->adapter->dev.of_node == bus ? 0 : -ENODEV;
	of_node_put(bus);
	if (ret)
		return ret;
	if (client->dev.of_node &&
	    !of_device_is_compatible(client->dev.of_node, "qcom,sm6225-panel-bias"))
		return -ENODEV;
	if (!i2c_check_functionality(client->adapter, I2C_FUNC_I2C))
		return -EOPNOTSUPP;
	bias = devm_kzalloc(&client->dev, sizeof(*bias), GFP_KERNEL);
	if (!bias)
		return -ENOMEM;

	for (i = 0; i < ARRAY_SIZE(bias->target_uv); i++) {
		ret = sm6225_bias_read(client, i, &bias->target_uv[i]);
		if (ret)
			return dev_err_probe(&client->dev, ret, "selector %d unavailable\n", i);
	}
	i2c_set_clientdata(client, bias);
	return 0;
}

static const struct of_device_id sm6225_bias_ids[] = {
	{ .compatible = "qcom,sm6225-panel-bias" },
	{ }
};
MODULE_DEVICE_TABLE(of, sm6225_bias_ids);

/* Explicit client on the same physical bus for kernels without the DT child. */
static const struct i2c_device_id sm6225_bias_i2c_ids[] = {
	{ "sm6225-panel-bias" }, {}
};
MODULE_DEVICE_TABLE(i2c, sm6225_bias_i2c_ids);

static struct i2c_driver sm6225_bias_driver = {
	.driver = {
		.name = "sm6225-panel-bias",
		.of_match_table = sm6225_bias_ids,
		.dev_groups = sm6225_bias_groups,
	},
	.probe = sm6225_bias_probe,
	.id_table = sm6225_bias_i2c_ids,
};
module_i2c_driver(sm6225_bias_driver);

MODULE_DESCRIPTION("SM6225 read-only panel bias selector snapshot");
MODULE_LICENSE("GPL");
