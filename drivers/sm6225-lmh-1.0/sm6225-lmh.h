/* SPDX-License-Identifier: GPL-2.0-only */
#ifndef SM6225_LMH_H
#define SM6225_LMH_H

#define SM6225_LMH_DOMAINS 2
#define SM6225_LMH_OPPS 40
#define SM6225_LMH_DELAY_MS 3

struct sm6225_lmh_table {
	unsigned int khz[SM6225_LMH_OPPS];
	unsigned int count;
	unsigned int maximum;
};

/* Match the floor OPP, falling back to the lowest OPP below the table. */
static inline unsigned int sm6225_lmh_limit(const struct sm6225_lmh_table *table,
					    unsigned int vote)
{
	unsigned int raw = (vote & 0x3ff) * 19200U;
	unsigned int low = ~0U, floor = 0, i;

	for (i = 0; i < table->count; ++i) {
		unsigned int freq = table->khz[i];

		if (freq < low)
			low = freq;
		if (freq <= raw && freq > floor)
			floor = freq;
	}
	return floor ? floor : low;
}

static inline unsigned int sm6225_lmh_sample(const struct sm6225_lmh_table *tables,
					     const unsigned int *votes, unsigned int *limits)
{
	unsigned int mask = 0, i;

	for (i = 0; i < SM6225_LMH_DOMAINS; ++i) {
		limits[i] = sm6225_lmh_limit(&tables[i], votes[i]);
		if (limits[i] < tables[i].maximum)
			mask |= 1U << i;
	}
	return mask;
}
#endif
