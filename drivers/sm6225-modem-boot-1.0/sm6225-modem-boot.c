// SPDX-License-Identifier: GPL-2.0-only
/* Start the modem only after both local QRTR file services are registered. */
#include <linux/module.h>
#include <linux/of.h>
#include <linux/platform_device.h>
#include <linux/remoteproc.h>
#include <linux/soc/qcom/qmi.h>
#include <linux/workqueue.h>

#define RMTFS_ID 14
#define TFTP_ID 4096

struct modem_gate {
	struct qmi_handle qmi;
	struct delayed_work work;
	struct device *dev;
	struct rproc *modem;
	phandle target;
	unsigned long ready;
	unsigned int tries;
	bool stopping;
	bool pas_loaded;
	bool owned;
};

static bool services_ready(struct modem_gate *g)
{
	return !READ_ONCE(g->stopping) && READ_ONCE(g->ready) == (BIT(0) | BIT(1));
}

static int service_up(struct qmi_handle *qmi, struct qmi_service *s)
{
	struct modem_gate *g = container_of(qmi, struct modem_gate, qmi);

	if (s->node != qmi->sq.sq_node || s->version != 1 || s->instance ||
	    (s->service != RMTFS_ID && s->service != TFTP_ID))
		return -EINVAL;
	set_bit(s->service == TFTP_ID, &g->ready);
	if (services_ready(g))
		mod_delayed_work(system_freezable_wq, &g->work, msecs_to_jiffies(150));
	return 0;
}

static void service_down(struct qmi_handle *qmi, struct qmi_service *s)
{
	struct modem_gate *g = container_of(qmi, struct modem_gate, qmi);

	clear_bit(s->service == TFTP_ID, &g->ready);
}

static const struct qmi_ops service_ops = {
	.new_server = service_up,
	.del_server = service_down,
};

static void modem_start(struct work_struct *work)
{
	struct modem_gate *g = container_of(to_delayed_work(work), struct modem_gate, work);
	struct rproc *r;
	int ret;

	if (g->modem || !services_ready(g))
		return;
	if (!g->pas_loaded) {
		dev_info(g->dev, "local RMTFS and TFTP registered, requesting PAS\n");
		ret = request_module("qcom_q6v5_pas");
		if (ret) {
			dev_err(g->dev, "PAS load failed: %d\n", ret);
			return;
		}
		g->pas_loaded = true;
	}
	r = rproc_get_by_phandle(g->target);
	if (!r) {
		if (++g->tries < 80 && services_ready(g))
			mod_delayed_work(system_freezable_wq, &g->work, msecs_to_jiffies(250));
		else
			dev_err(g->dev, "modem unavailable after PAS registration\n");
		return;
	}
	mutex_lock(&r->lock);
	if (!services_ready(g) || !r->firmware || strcmp(r->firmware, "qcom/modem/modem.mdt") ||
	    strcmp(r->name, "modem") || r->auto_boot || r->state != RPROC_OFFLINE) {
		dev_err(g->dev, "unexpected modem identity, state or service change\n");
		mutex_unlock(&r->lock);
		rproc_put(r);
		return;
	}
	/* Preserve the previous board policy before the first boot request. */
	r->recovery_disabled = true;
	mutex_unlock(&r->lock);
	g->modem = r;
	ret = rproc_boot(r);
	if (ret) {
		dev_err(g->dev, "modem boot failed: %d\n", ret);
		return;
	}
	g->owned = true;
	dev_info(g->dev, "modem running from firmware DT reference\n");
}

static int modem_probe(struct platform_device *pdev)
{
	struct modem_gate *g;
	struct device_node *np;
	int ret;

	if (!of_machine_is_compatible("qcom,sm6225-qcm4325"))
		return -ENODEV;
	g = devm_kzalloc(&pdev->dev, sizeof(*g), GFP_KERNEL);
	if (!g)
		return -ENOMEM;
	np = of_parse_phandle(pdev->dev.of_node, "qcom,modem", 0);
	if (!np)
		return -EINVAL;
	if (of_device_is_available(np) && of_device_is_compatible(np, "qcom,sm6115-mpss-pas"))
		g->target = np->phandle;
	of_node_put(np);
	if (!g->target)
		return -EINVAL;
	g->dev = &pdev->dev;
	platform_set_drvdata(pdev, g);
	INIT_DELAYED_WORK(&g->work, modem_start);
	ret = qmi_handle_init(&g->qmi, 0, &service_ops, NULL);
	if (ret)
		return ret;
	ret = qmi_add_lookup(&g->qmi, RMTFS_ID, 1, 0);
	if (!ret)
		ret = qmi_add_lookup(&g->qmi, TFTP_ID, 1, 0);
	if (ret) {
		WRITE_ONCE(g->stopping, true);
		qmi_handle_release(&g->qmi);
		cancel_delayed_work_sync(&g->work);
	}
	return ret;
}

static void modem_remove(struct platform_device *pdev)
{
	struct modem_gate *g = platform_get_drvdata(pdev);

	WRITE_ONCE(g->stopping, true);
	qmi_handle_release(&g->qmi);
	cancel_delayed_work_sync(&g->work);
	if (g->owned)
		rproc_shutdown(g->modem);
	if (g->modem)
		rproc_put(g->modem);
}

static const struct of_device_id modem_devices[] = {
	{ .compatible = "qcom,sm6225-modem-boot" },
	{}
};
MODULE_DEVICE_TABLE(of, modem_devices);

static struct platform_driver modem_driver = {
	.probe = modem_probe,
	.remove = modem_remove,
	.driver = {
		.name = "sm6225-modem-boot",
		.of_match_table = modem_devices,
		.suppress_bind_attrs = true,
	},
};
module_platform_driver(modem_driver);
MODULE_DESCRIPTION("SM6225 local QRTR modem startup");
MODULE_LICENSE("GPL");
