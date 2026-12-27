# GPU of the Lumia 950 XL (Adreno 430)

Status: **draws with SMMUv1 IOMMU, on by default** (26 December 2026). OpenGL
ES 3.0 on `/dev/dri/renderD128` using `qcom_iommu` (`kernel/0110`, `0111`) and
patched Mesa (`pmaports/mesa/`, auto-sysmem when GMEM/OCMEM is absent). The
screen stays on simpledrm.

| Test on an RM-1085 | Result |
|---|---|
| Triangles, textures, blending, depth, stencil at 1080x1920 | same picture as the CPU (llvmpipe) |
| Speed, four full-screen layers at 1080x1920 | GPU 280 to 370 frames/s, CPU 32 |
| GPU off and on again | 8 times out of 8 |
| GPU hang | the driver restarts the GPU, the phone goes on |
| 35 seconds of mixed drawing | no error in 6900 frames; the battery sensor went from 47 to 49 °C |

## What was in the way

1. **The memory unit of the GPU belongs to TrustZone.** It has to be given
   memory for its page tables first (`set_cp_pool_size`, `secure_ptbl_init`),
   then `restore_sec_cfg(18)`, and that last call again after every power-down.
   Without it the first memory access of the GPU stops the phone.
   `kernel/0109` does it.
2. **The OCMEM, the memory inside the chip, cannot be used.** Its TrustZone
   call (`restore_sec_cfg(5)`) never returns, the CPU gets a bus error reading
   it, and the RPM firmware of this phone does not have the OCMEM resource
   (error -6). So the GPU draws straight to memory. That is slower than with
   OCMEM, the picture is the same.
3. **The power rail.** `vdd_gfx` feeds `OXILI_GX_GDSC`; mainline switches it
   off 30 seconds after the start when nobody asks for it. `kernel/0111`.
4. **Depth, stencil, mipmaps, and auto-sysmem** in Mesa without OCMEM: packaged
   in `pmaports/mesa/` (`0001-freedreno-a4xx-sysmem-depth-mipmaps.patch` for
   Mesa 26.3.2; the earlier prototype patch remains here as reference).
5. **SMMUv1 IOMMU (`gpu_iommu`).** `kernel/0110` adds MSM8994 SMMUv1 support
   to `qcom_iommu` (non-secure context bank 0 at `0xfdb18000` with TrustZone
   `restore_sec_cfg(18)` and `set_cp_pool_size` on resume), giving normal apps
   isolated GPU address spaces without `CAP_SYS_RAWIO` or VRAM carveout.

Two things stop the phone at once, do not try them: reading the registers of
the IOMMU at `0xfdb10000` before TrustZone has set it up, and setting the RPM
clock `ocmemgx` to 0.

## Control

`cityman-gpu.start` loads `msm` on boot by default (result in
`/var/log/cityman-gpu.txt`). If the phone stops while the GPU starts, the next
boot skips it until `/var/lib/cheip/cityman-gpu-trying` is removed.

```sh
touch /var/lib/cheip/cityman-gpu-off # disable GPU on next boot
```
