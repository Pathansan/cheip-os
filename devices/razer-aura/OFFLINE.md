# Aura boot container and fallback checks

**Offline prototype only. Do not flash.** The Android overlays from both
slots fail against the Linux tree. Bootloader behavior and a reliable
return to Android remain unverified. This repository contains no device
backups, raw GPT, Android images, signing keys or firmware dumps.

## Reproduce the container check

Start with the [console build](CONSOLE.md). Use a separate output directory
for the prototype. Tools used here were Python 3.14, Android mkbootimg
34.0.5, [AOSP avbtool 1.3.0](https://android.googlesource.com/platform/external/avb/+/refs/tags/android-15.0.0_r1/avbtool.py)
and dtc with fdtget, fdtput and fdtoverlay. From the board directory run

```sh
python3 package_console.py "$out" --avbtool "$AVBTOOL"
python3 package_console.py "$out" --avbtool "$AVBTOOL" --verify-only
./test_handoff.sh "$out/sdm845-razer-aura-usb.dtb"
AURA_OUT="$out" AURA_DTBO="$ANDROID_DTBO" python3 -B -m unittest
```

AVBTOOL points to the Python script. ANDROID_DTBO is a matching local aura
dtbo.img for the optional integration test. Use --mkbootimg to override
the executable path. The script writes aura-offline.img under the build
directory and validates a temporary boot.img by partition name. The
64 MiB container uses the observed v1 layout, 4096-byte pages, gzip
kernel with one appended DTB, and separate compressed initramfs. Kernel,
ramdisk and tags offsets are 0x8000, 0x01000000 and 0x100. Android OS
version fields are zero because this is a Linux diagnostic build.

The v1 ID checks payload consistency. The AVB footer includes an unsigned
SHA-256 hash descriptor. It does not establish authenticity or satisfy
the installed vbmeta boot descriptor. Neither slot's vbmeta was changed.

## Test the overlay boundary

For each matching Android boot and dtbo pair, use local copies only.

```sh
python3 -B check_overlays.py "$ANDROID_BOOT" "$ANDROID_DTBO" \
    "$out/sdm845-razer-aura-usb.dtb"
```

On the development phone each RC2 MP and PVT overlay merged with the Android
base in its slot. Both revisions in both slots required 130 symbols missing
from the prototype. The expected exit code is 1 with FDT_ERR_NOTFOUND.
Recheck after kernel changes. Missing symbols refer to Android-specific
devices and bindings. Adding dummy labels would mask incorrect wiring.

The PVT test fixture separately exercises root identity merging using
temporary files. It validates the memory and USB graph after the merge.
It does not model the vendor bootloader's DT selection algorithm, implement
an Android DTBO partition, or resolve the Android overlay failures.

## Interpret fallback evidence

```sh
python3 check_slots.py "$GPT_PREFIX"
```

GPT_PREFIX is a private, read-only snapshot starting at LBA 0 on the UFS
logical unit containing boot_a and boot_b. Include the complete primary
entry array. The reader assumes 4096-byte sectors, checks both CRCs and
decodes the [Qualcomm A/B attribute layout](https://github.com/qualcomm-linux/qcom-ptool/blob/main/qcom_ptool/schema/partitions.schema.json).
Cross-check with the running boot control HAL. A GPT backup is device
specific and must never be copied to another device.

Both slots were marked successful, B active. The
[Android bootloader specification](https://source.android.com/docs/core/architecture/bootloader/updating)
describes retry accounting for slots that have not yet been marked
successful. A direct partition write can leave the old success flag in place.
A hung kernel also needs an independent reset. Stored counters cannot
demonstrate either a reset or an automatic switch. A working bootloader
USB connection or another independently tested recovery path is still
needed before an on-device experiment.

## Diagnostic Android DT table

`build_diagnostic_dtbo.py` builds a separate Android v0 table containing
minimal MP and PVT identity overlays for the USB diagnostic kernel.
It preserves the entry selection fields from a local Aura reference and
checks each overlay with libfdt, the memory map and the USB topology.

```sh
python3 build_diagnostic_dtbo.py "$ANDROID_DTBO" \
    "$out/sdm845-razer-aura-usb.dtb" "$out/aura-diagnostic.dtbo"
```

Use a new output path. The result demonstrates that the Linux diagnostic
tree can merge with purpose-built overlays. The stock Android DTBO belongs
with its Android kernel. The new table is an offline artifact pending
verification of bootloader selection and a working recovery path. It is
not a Cheip OS installer.
