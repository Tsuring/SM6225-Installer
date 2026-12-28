KVERSION ?= $(shell uname -r)
KDIR ?= /lib/modules/$(KVERSION)/build
PWD := $(shell pwd)

obj-m += clk/gcc-sm6225.o
obj-m += clk/dispcc-sm6225.o
obj-m += clk/gpucc-sm6225.o
obj-m += phy/phy-qcom-qmp-ufs.o
obj-m += leds/leds-qcom-lpg.o

ccflags-y += -I$(src)/clk -I$(src)/phy

all:
	$(MAKE) -C $(KDIR) M=$(PWD) modules

clean:
	$(MAKE) -C $(KDIR) M=$(PWD) clean
