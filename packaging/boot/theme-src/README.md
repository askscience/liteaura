# Boot theme sources

`render.mjs` draws every image of the two boot themes from this directory and
writes them, together with the GRUB fonts, into the trees the package ships:

- `packaging/boot/grub-theme/liteaura/`: the GRUB menu (split layout, an icon
  per operating system). `liteaura-update-boot` copies it to
  `/boot/grub/themes/liteaura` and fills in `theme.txt`.
- `packaging/boot/plymouth/liteaura/`: the boot splash (aura, the 9 drawn by
  its stroke, LITEAURA, progress bar).

The outputs are committed, so building the package needs neither a browser
nor `grub-mkfont`. Run the renderer again after changing a design here:

```sh
node packaging/boot/theme-src/render.mjs
```

It needs Playwright with Chromium (the website recorder's copy works through
`PLAYWRIGHT_BROWSERS_PATH`) and `grub-mkfont` (grub-common), with Inter
(fonts-inter) and Noto Sans Mono (fonts-noto-mono) installed.

`icons/` holds operating system logos from Simple Icons
(<https://simpleicons.org>, CC0 1.0). The logos stay trademarks of their
owners; the boot menu uses them only to say which system an entry starts.
Simple Icons has no Windows logo, so Windows gets a plain four-square grid
drawn in `render.mjs`.
