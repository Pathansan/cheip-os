# GPU of the Lumia 950 XL (Adreno 430)

Status: **draws, off by default** (26 December 2026). OpenGL ES 3.0 on
`/dev/dri/renderD128`, with a patched Mesa. The screen stays on simpledrm and
the shell still draws with the CPU.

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
   off 30 seconds after the start when nobody asks for it. `kernel/0110`.
4. **Depth and stencil** were wrong in Mesa without OCMEM:
   [`mesa-a4xx-sysmem-depth.patch`](mesa-a4xx-sysmem-depth.patch), for 26.3.2.

Two things stop the phone at once, do not try them: reading the registers of
the IOMMU at `0xfdb10000` before TrustZone has set it up, and setting the RPM
clock `ocmemgx` to 0.

## Try it

```sh
touch /var/lib/cheip/cityman-gpu     # then restart; result in /var/log/cityman-gpu.txt
FD_MESA_DEBUG=sysmem <program>       # as root, with the patched Mesa
```

`FD_MESA_DEBUG=sysmem` is needed: without it Mesa uses the OCMEM and the GPU
hangs. If the phone stops while the GPU starts, the next boot skips it.

## Why it is off by default

- **Only root can draw.** The GPU has no address space of its own yet, so a
  program that draws can reach all of the memory. The kernel asks for
  `CAP_SYS_RAWIO`; that check stays.
- An app of the normal user would find the GPU, be refused and show nothing.
- The Mesa of Alpine does not have the patch.
- Depth textures with mipmaps still read wrong.

Next: a driver for the IOMMU of the GPU, now that TrustZone sets it up. With it
every app gets its own memory, root is not needed and the carveout goes away.
