# RC2 PVT console experiment

This is a stand-alone kernel and initramfs for early diagnostics. It has no
Cheip OS userspace, interactive shell, Android boot header or installer.
Keep these files off the phone until recovery and board selection are verified.

## Build and test on a Linux host

Use a clean Linux 6.18.68 source tree, GNU make, native build tools,
AArch64 cross GCC and binutils, static AArch64 libc with headers, flex,
bison, bc, OpenSSL and libelf development files, cpp, dtc, fdtget, gzip,
Python 3 and qemu-system-aarch64. Use a dedicated output directory.
From this folder, with LINUX pointing to the extracted source tree, run

```sh
out="$HOME/aura-console-build"
JOBS=4 ./build-console.sh "$LINUX" "$out"
./smoke-test.sh "$out"
```

Tested against [Linux 6.18.68](https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.18.68.tar.xz)
with archive SHA-256
`9d7f704852de64d324b3583de3c639762895dfb4a00ef788a7109ac6591e340b`.
The build checks kernel options, compiles both board variants, validates
memory ranges and USB routing, and produces four separate artifacts.

| Output | Purpose |
| --- | --- |
| arch/arm64/boot/Image | ARM64 kernel with block support disabled |
| aura.cpio.gz | Static PID 1 and minimal RAM filesystem |
| sdm845-razer-aura-usb.dtb | Opt-in experimental USB device tree |
| sdm845-razer-aura-rgb.dtb | USB diagnostics with the experimental LP5523 logo enabled |

QEMU virt supplies its own device tree and PL011 console. The smoke test
looks for PID 1 and ACM function creation in virt.log, then stops the VM
after 20 seconds. There is no Qualcomm USB controller in the VM. This
cannot validate power, board boot, controller binding or USB enumeration.
On hardware, the proposed diagnostic sends a kernel version heartbeat
through ttyGS0 every three seconds once the primary UDC binds. It accepts
no commands. The controller name and recovery path remain untested.

## Observed under LineageOS on RC2 PVT

The live SPMI tree identifies PM8998 at 0/1, PMI8998 at 2/3 and PM8005
at 4/5. Android reported the primary USB gadget configured at high speed.
The HS PHY at 0x088e2000 uses these PM8998 rails, cross-checked against
the running regulator summary.

| Android supply | Mainline supply | Rail | Voltage |
| --- | --- | --- | --- |
| vdd | vdd | L1 | 880 mV |
| vdda18 | vdda-pll | L12 | 1800 mV |
| vdda33 | vdda-phy-dpdm | L24 | 3088 mV |

Android's L24 parent vote refers to L12. Do not infer a physical 3.088 V
supply from a 1.8 V rail. Verify upstream supplies and enable sequencing
before any boot experiment. The USB2-only design follows the
[SDM845 mainline example](https://github.com/torvalds/linux/blob/v6.18/arch/arm64/boot/dts/qcom/sdm845-oneplus-common.dtsi)
without copying board-specific PHY tuning. The TUSB544 redriver on
I2C2 at address 0x12 and SuperSpeed PHY stay outside this experiment.
No Type-C role switching, host mode, battery management or charging support
has been validated. The base tree leaves the primary USB controller off.
