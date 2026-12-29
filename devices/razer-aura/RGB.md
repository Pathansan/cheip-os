# Razer Phone 2 rear RGB logo

The experimental RGB device tree adds the LP5523 on the RC2 PVT phone.
It keeps the USB diagnostic setup so the board can be checked with the
same early-boot tools. The logo path uses the Linux LED class.

| Item | Configuration |
| --- | --- |
| Bus | QUP SE4 at 0x890000, address 0x32 |
| Logic enable | TLMM GPIO23, active high |
| LDO enable | TLMM GPIO26, active high |
| Clock | DT requests internal. The mainline driver uses automatic clock selection. |
| Green | Channels 0, 2, 4 |
| Blue | Channels 1, 3, 5 |
| Red | Channels 6, 7, 8 |
| Current | 8 mA per channel, capped at the observed Android operating current |

The GPIOs and operating current come from the captured PVT Android device
tree. The color order matches
[LineageOS ChromaManager](https://github.com/LineageOS/android_device_razer_aura/blob/lineage-22.2/parts/src/org/lineageos/settings/chroma/ChromaManager.java).
The mainline driver toggles GPIO23. The experimental tree holds the LDO
enable high with a GPIO hog so the driver can probe. Off sets PWM to zero.
LDO power sequencing and suspend behavior still need hardware testing.

## Build and control

Run the [console build](CONSOLE.md) to generate
`sdm845-razer-aura-rgb.dtb` beside the existing USB diagnostic DTB. The
build checks the compiled I²C target, GPIOs, color mapping and current
limits. The Android boot-image packager still targets the existing USB
diagnostic DTB. The RGB DTB is for development until device-tree handoff
and recovery work on the phone.

Once a Linux userspace boots the RGB tree, check for all nine
`aura-logo:channel0` through `aura-logo:channel8` entries under
`/sys/class/leds`. Run the script with permission to write their
brightness attributes. Use low brightness for the first hardware check.

```sh
./aura-logo ff0000 10
./aura-logo 00ff00 10
./aura-logo 0000ff 10
./aura-logo off
```

The command supports solid colors, brightness from 0 to 100 percent,
and off. It is separate from Cheip OS Settings. For host tests,
`AURA_LED_CLASS` can point to a mock LED class directory.
