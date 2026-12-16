import { icon, toast, button, input, select, slider, toggleRow, listThemes, getActiveTheme, getThemeManifest, applyAppearance, getAccent, setAccent, getGradient, setGradient, accentPresets, gradientPresets, gradientToCss, getFont, setFont, FONT_THEME, iconsetOptions, getIconsetChoice, setIconset, tintEnabled, setTint, refreshIcons, switchTheme, listItem } from '../../ui/index.js';
import { refreshPluginIcons } from '../pluginIcon.js';
import { listFonts } from '../fonts.js';
import { t } from '../i18n.js';
import { isPluginActive } from '../activePlugins.js';
import { MOTION_CHOICES, TERMINAL_STYLES, getTerminalStyle, setTerminalStyle, getDesktopSurface, setDesktopSurface, getImmersive, setImmersive, getHudChips, setHudChips, getHudWidgets, setHudWidgets, orbIsAttached, ORB_REACTS, BAR_SCALE_MIN, BAR_SCALE_MAX, LAUNCHER_STYLES, getLauncher, setLauncher } from '../preferences.js';
import { SCALE_OPTIONS, getDisplayScale, setDisplayScale } from '../display.js';
import { getBackground, setBackground, renderBackgroundPresets, uploadBackground as uploadBackgroundFile, removeBackgroundImage as removeBackgroundPhoto } from '../background.js';
import { pickFiles } from '../files.js';
import { el, field, sliderField, pageHeading, pageTabs } from './controls.js';
import { stylePreview, windowPreview, barPreview, launcherPreview } from './previews.js';
import { selectSettingsSection } from '../settingsWindow.js';
import { mountVoiceDots, orbEffectOptions } from '../voiceDots.js';
import { revealRegion, disposeMotion } from '../../ui/motion.js';

/** Build the appearance section with resources owned by its current mount. */
export function createAppearancePanelSection({ on, cleanups, resources }) {
  function buildAccentSwatches(container) {
    container.textContent = '';
    const current = getAccent();
    const presets = accentPresets();

    for (const preset of presets) {
      const b = el('button', 'swatch');
      b.type = 'button';
      b.dataset.accent = preset.value;
      b.style.background = preset.value;
      b.title = preset.label;
      b.setAttribute('role', 'radio');
      b.setAttribute('aria-label', preset.label);
      on(b, 'click', () => {
        setAccent(preset.value);
        applyAppearance();
        markActive(container, (n) => n.dataset.accent === preset.value);
      });
      container.appendChild(b);
    }

    const custom = el('label', 'swatch swatch--custom');
    custom.dataset.accent = 'custom';
    custom.title = t('settings.appearance.customAccent', null, 'Custom accent');
    custom.appendChild(icon('ui/plus', { size: 16 }));
    const color = input({ type: 'color' });
    color.value = presets.some((p) => p.value === current) ? presets[0]?.value || '#ffffff' : current;
    color.setAttribute('aria-label', t('settings.appearance.customAccentColor', null, 'Custom accent color'));
    on(color, 'input', () => {
      setAccent(color.value);
      applyAppearance();
      markActive(container, (n) => n.dataset.accent === current || n.dataset.accent === 'custom');
    });
    custom.appendChild(color);
    container.appendChild(custom);

    const isPreset = presets.some((p) => p.value === current);
    markActive(container, (n) =>
      n.dataset.accent === current || (n.dataset.accent === 'custom' && !isPreset));
  }

  function buildGradientSwatches(container) {
    container.textContent = '';
    const current = getGradient();
    for (const preset of gradientPresets()) {
      const b = el('button', 'swatch swatch--gradient');
      b.type = 'button';
      b.dataset.gradientId = preset.id;
      b.style.background = gradientToCss(preset);
      b.title = preset.label;
      b.setAttribute('role', 'radio');
      b.setAttribute('aria-label', preset.label);
      on(b, 'click', () => {
        setGradient({ id: preset.id, angle: preset.angle, stops: preset.stops });
        applyAppearance();
        markActive(container, (n) => n.dataset.gradientId === preset.id);
      });
      container.appendChild(b);
    }
    markActive(container, (n) => n.dataset.gradientId === current.id);
    // A child's trophies unlock a few gradients of their own.
    void import('../familyTrophies.js').then((m) => m.rewardGradients()).then((rewards) => {
      for (const preset of rewards) {
        const b = el('button', 'swatch swatch--gradient swatch--reward');
        b.type = 'button';
        b.dataset.gradientId = preset.id;
        b.style.background = gradientToCss(preset);
        b.title = preset.label;
        b.setAttribute('role', 'radio');
        b.setAttribute('aria-label', preset.label);
        on(b, 'click', () => {
          setGradient({ id: preset.id, angle: preset.angle, stops: preset.stops });
          applyAppearance();
          markActive(container, (n) => n.dataset.gradientId === preset.id);
        });
        container.appendChild(b);
      }
      markActive(container, (n) => n.dataset.gradientId === getGradient().id);
    }).catch(() => {});
  }

  function markActive(container, isActive) {
    container?.querySelectorAll('.swatch').forEach((node) => {
      node.classList.toggle('is-active', isActive(node));
    });
  }

  /* ── Background ─────────────────────────────────────────────── */

  function buildBackgroundControls() {
    const mode = select({
      options: [
        { value: 'none', label: t('settings.appearance.background.none', null, 'None (default mesh)') },
        { value: 'gradient', label: t('settings.appearance.background.gradient', null, 'Gradient') },
        { value: 'image', label: t('settings.appearance.background.image', null, 'Image') },
        { value: 'animated', label: t('settings.appearance.background.animated', null, 'Animated') },
      ],
      onChange: (value) => {
        setBackground({ mode: value });
        syncBackground();
      },
    });
    const gradientNote = el('div', 'settings-hint hidden', t('settings.appearance.background.gradientNote', null, 'Uses the gradient chosen under Gradient in this section.'));

    const presetGrid = el('div', 'bg-preset-grid');
    presetGrid.setAttribute('role', 'radiogroup');
    const pickBackgroundImage = async () => {
      const [file] = await pickFiles({ accept: 'image/*' });
      if (file) void uploadBackground(file, syncBackground);
    };
    // Uploading is the "Upload" card in the wallpaper grid itself; the row
    // below only carries Remove once a photo of the user's own is set.
    const removeBtn = button({ label: t('settings.appearance.background.remove', null, 'Remove photo'), icon: 'ui/trash', variant: 'danger', size: 'sm' });
    removeBtn.classList.add('hidden');
    const imageRow = el('div', 'background-image-row');
    imageRow.append(removeBtn);
    const imageHint = el('p', 'settings-hint');

    const imageControls = el('div', 'hidden');
    imageControls.append(presetGrid, imageRow, imageHint);

    const animSelect = select({
      options: [
        { value: 'aurora', label: t('settings.appearance.background.aurora', null, 'Aurora drift') },
        { value: 'shimmer', label: t('settings.appearance.background.shimmer', null, 'Shimmer') },
      ],
      onChange: (value) => setBackground({ animation: value }),
    });
    const animControls = el('div', 'hidden');
    cleanups.push(() => { disposeMotion(gradientNote); disposeMotion(imageControls); disposeMotion(animControls); });
    animControls.append(field(t('settings.appearance.background.animation', null, 'Animation'), animSelect));

    const syncBackground = () => {
      const bg = getBackground();
      mode.select.value = bg.mode || 'none';
      revealRegion(gradientNote, bg.mode === 'gradient');
      revealRegion(imageControls, bg.mode === 'image');
      revealRegion(animControls, bg.mode === 'animated');
      animSelect.select.value = bg.animation || 'aurora';
      removeBtn.classList.toggle('hidden', !bg.url);
      imageHint.textContent = bg.mode === 'image'
        ? (bg.url
          ? t('settings.appearance.background.photoHint', null, 'Your photo is dimmed so the interface stays readable.')
          : t('settings.appearance.background.wallpaperHint', null, 'Built-in wallpapers. Pick one, or upload your own image. It is dimmed so the interface stays readable.'))
        : '';

      renderBackgroundPresets(presetGrid, {
        onSelect: (preset) => {
          setBackground({ mode: 'image', preset: preset.id, url: null });
          void import('../familyTrophies.js').then((m) => m.familyEvent('wallpaper')).catch(() => {});
          syncBackground();
        },
        onUpload: () => void pickBackgroundImage(),
      });
    };

    on(removeBtn, 'click', () => void removeBackgroundImage(syncBackground));

    syncBackground();
    const backgroundDetails = el('div');
    backgroundDetails.append(gradientNote, imageControls, animControls);
    return [
      field(t('settings.appearance.background.type', null, 'Type'), mode, { details: backgroundDetails }),
    ];
  }

  async function uploadBackground(file, sync) {
    if (await uploadBackgroundFile(file)) sync();
  }

  async function removeBackgroundImage(sync) {
    await removeBackgroundPhoto();
    sync();
  }

  /* ── Account ────────────────────────────────────────────────── */

  function buildWindowSurfaceControls() {
    const surface = getDesktopSurface();
    const titleControl = slider({
      min: 28, max: 48, step: 1, value: surface.title_height,
      onInput: (value) => {
        title.value.textContent = `${value}px`;
        setDesktopSurface({ title_height: value });
      },
    });
    const title = sliderField(t('settings.appearance.titleBarHeight', null, 'Title bar height'), `${surface.title_height}px`, titleControl);

    const radiusControl = slider({
      min: 0, max: 32, step: 1, value: surface.window_radius,
      onInput: (value) => {
        radius.value.textContent = `${value}px`;
        setDesktopSurface({ window_radius: value });
      },
    });
    const radius = sliderField(t('settings.appearance.windowCorners', null, 'Window corners'), `${surface.window_radius}px`, radiusControl);

    const opacityControl = slider({
      min: 60, max: 100, step: 1, value: surface.window_opacity,
      onInput: (value) => {
        opacity.value.textContent = `${value}%`;
        setDesktopSurface({ window_opacity: value });
      },
    });
    const opacity = sliderField(t('settings.appearance.windowOpacity', null, 'Window opacity'), `${surface.window_opacity}%`, opacityControl);

    const blurControl = slider({
      min: 0, max: 24, step: 1, value: surface.glass_blur,
      onInput: (value) => {
        blur.value.textContent = `${value}px`;
        setDesktopSurface({ glass_blur: value });
      },
    });
    const blur = sliderField(t('settings.appearance.glassBlur', null, 'Glass blur'), `${surface.glass_blur}px`, blurControl);

    const background = toggleRow({
      label: t('settings.appearance.windowBackground', null, 'Blurred window background'),
      hint: t('settings.appearance.windowBackgroundHint', null, 'The soft blurred mirror behind a window: its photo, PDF page, artwork or the accent glow. Turn off for flat, fully opaque-looking windows.'),
      checked: surface.window_background,
      onChange: (checked) => setDesktopSurface({ window_background: checked }),
    });

    const shadow = toggleRow({
      label: t('settings.appearance.windowShadows', null, 'Window shadows'),
      hint: t('settings.appearance.windowShadowsHint', null, 'Give windows a soft drop shadow instead of a flat hairline.'),
      checked: surface.window_shadow,
      onChange: (checked) => setDesktopSurface({ window_shadow: checked }),
    });

    return [
      pageHeading(t('settings.appearance.windowSurface', null, 'Window surface'), 'windows'),
      windowPreview(),
      title.wrap,
      radius.wrap,
      opacity.wrap,
      blur.wrap,
      background,
      shadow,
    ];
  }

  function buildTopBarControls() {
    const immersive = getImmersive();
    // A phone hides every window's title bar; this is the way to keep it.
    const phoneTitles = toggleRow({
      label: t('settings.appearance.phoneTitles', null, 'Window titles on a phone'),
      checked: immersive.phone_titles,
      onChange: (checked) => setImmersive({ phone_titles: checked }),
    });
    // Never, always (back at the edge), or only while a window covers the bar.
    const hideOptions = () => [
      { value: 'never', label: t('settings.appearance.barHide.never', null, 'Never') },
      { value: 'auto', label: t('settings.appearance.barHide.auto', null, 'Always, back at the edge') },
      { value: 'intelli', label: t('settings.appearance.barHide.intelli', null, 'Intellihide, when a window covers it') },
    ];
    const barHide = select({
      options: hideOptions(),
      onChange: (value) => setImmersive({ bar_hide: value }),
    });
    barHide.select.value = immersive.bar_hide;
    // A split bar's bottom dock hides on its own terms.
    const dockHide = select({
      options: hideOptions(),
      onChange: (value) => setImmersive({ dock_hide: value }),
    });
    dockHide.select.value = immersive.dock_hide;
    // The focused window's menu at the start of a split bar's top half.
    const windowMenu = select({
      options: [
        { value: 'off', label: t('settings.appearance.windowMenu.off', null, 'Off') },
        { value: 'single', label: t('settings.appearance.windowMenu.single', null, 'One item: the window\'s name') },
        { value: 'menubar', label: t('settings.appearance.windowMenu.menubar', null, 'Menu bar, as on a Mac') },
      ],
      onChange: (value) => setImmersive({ window_menu: value }),
    });
    windowMenu.select.value = immersive.window_menu;
    const barPosition = select({
      options: [
        { value: 'top', label: t('common.top', null, 'Top') },
        { value: 'left', label: t('common.left', null, 'Left') },
        { value: 'right', label: t('common.right', null, 'Right') },
        { value: 'bottom', label: t('common.bottom', null, 'Bottom') },
        { value: 'center', label: t('common.center', null, 'Center') },
        { value: 'split', label: t('settings.appearance.barSplit', null, 'Split: status on top, apps below') },
      ],
      onChange: (value) => {
        setImmersive({ bar_position: value });
        syncAttached();
        syncSplit();
      },
    });
    barPosition.select.value = immersive.bar_position;
    const barStyle = select({
      options: [
        { value: 'rail', label: t('settings.appearance.barStyle.rail', null, 'Rail: one bar along the edge') },
        { value: 'isles', label: t('settings.appearance.barStyle.isles', null, 'Isles: three pills along the edge') },
        { value: 'strip', label: t('settings.appearance.barStyle.strip', null, 'Strip: a thin edge-to-edge line of type') },
        { value: 'capsule', label: t('settings.appearance.barStyle.capsule', null, 'Capsule: compact, opens on approach') },
      ],
      onChange: (value) => setImmersive({ bar_style: value }),
    });
    barStyle.select.value = immersive.bar_style;

    const barSizeControl = slider({
      min: BAR_SCALE_MIN, max: BAR_SCALE_MAX, step: 5, value: immersive.bar_scale,
      onInput: (value) => {
        barSize.value.textContent = `${Math.round(value)}%`;
        setImmersive({ bar_scale: Number(value) });
      },
    });
    const barSize = sliderField(
      t('settings.appearance.topBarSize', null, 'Dock size'),
      `${immersive.bar_scale}%`,
      barSizeControl,
    );
    const dockSizeControl = slider({
      min: BAR_SCALE_MIN, max: BAR_SCALE_MAX, step: 5, value: immersive.dock_scale,
      onInput: (value) => {
        dockSize.value.textContent = `${Math.round(value)}%`;
        setImmersive({ dock_scale: Number(value) });
      },
    });
    const dockSize = sliderField(
      t('settings.appearance.dockSize', null, 'Bottom dock size'),
      `${immersive.dock_scale}%`,
      dockSizeControl,
    );
    const autohideOrb = toggleRow({
      label: t('settings.appearance.autohideOrb', null, 'Autohide the voice bar'),
      hint: t('settings.appearance.autohideOrbHint', null, 'Slide the voice bar away until the pointer reaches the edge it docks to.'),
      checked: immersive.autohide_orb,
      onChange: (checked) => setImmersive({ autohide_orb: checked }),
    });
    const orbPosition = select({
      options: [
        { value: 'bottom-center', label: t('settings.appearance.orbPosition.bottomCenter', null, 'Bottom centre') },
        { value: 'bottom-left', label: t('settings.appearance.orbPosition.bottomLeft', null, 'Bottom left') },
        { value: 'bottom-right', label: t('settings.appearance.orbPosition.bottomRight', null, 'Bottom right') },
        { value: 'top-left', label: t('settings.appearance.orbPosition.topLeft', null, 'In the top bar') },
      ],
      onChange: (value) => {
        setImmersive({ orb_position: value });
        syncAttached();
      },
    });
    orbPosition.select.value = immersive.orb_position;

    /* The bar's plate: the top bar's own (the default — the dots take the
       theme's text), a dark or light plate whatever the theme, or the accent.
       The colour only means something on the accent plate (the accent, or
       every accent at once), so it shows there alone. */
    const orbStyle = select({
      options: [
        { value: 'bar', label: t('settings.appearance.orbStyle.bar', null, 'Top bar') },
        { value: 'dark', label: t('settings.appearance.orbStyle.dark', null, 'Dark') },
        { value: 'light', label: t('settings.appearance.orbStyle.light', null, 'Light') },
        { value: 'accent', label: t('settings.appearance.orbStyle.accent', null, 'Accent') },
        // The Touch Bar's plate: dark, lit by the accent from one corner.
        { value: 'aurora', label: t('settings.appearance.orbStyle.aurora', null, 'Aurora') },
      ],
      onChange: (value) => {
        setImmersive({ orb_style: value });
        syncColour();
      },
    });
    orbStyle.select.value = immersive.orb_style;

    const orbColor = select({
      options: [
        { value: 'accent', label: t('settings.appearance.orbColor.accent', null, 'Theme accent') },
        { value: 'palette', label: t('settings.appearance.orbColor.palette', null, 'All accents together') },
      ],
      onChange: (value) => setImmersive({ orb_color: value }),
    });
    orbColor.select.value = immersive.orb_color;
    const orbColorField = field(t('settings.appearance.orbColor', null, 'Voice bar colour'), orbColor);
    function syncColour() {
      orbColorField.classList.toggle('hidden', orbStyle.select.value !== 'accent');
    }
    syncColour();

    const orbWidthControl = slider({
      min: 64, max: 400, step: 4, value: immersive.orb_width,
      onInput: (value) => {
        orbWidth.value.textContent = `${Math.round(value)} px`;
        setImmersive({ orb_width: Number(value) });
      },
    });
    const orbWidth = sliderField(
      t('settings.appearance.orbWidth', null, 'Width'),
      `${immersive.orb_width} px`,
      orbWidthControl,
    );

    const orbHeightControl = slider({
      min: 24, max: 72, step: 2, value: immersive.orb_height,
      onInput: (value) => {
        orbHeight.value.textContent = `${Math.round(value)} px`;
        setImmersive({ orb_height: Number(value) });
      },
    });
    const orbHeight = sliderField(
      t('settings.appearance.orbHeight', null, 'Height'),
      `${immersive.orb_height} px`,
      orbHeightControl,
    );

    // In a split bar's dock the button is an icon: its rounding is a setting.
    const orbRadiusControl = slider({
      min: 0, max: 50, step: 1, value: immersive.orb_radius,
      onInput: (value) => {
        orbRadius.value.textContent = `${Math.round(value * 2)}%`;
        setImmersive({ orb_radius: Number(value) });
      },
    });
    const orbRadius = sliderField(
      t('settings.appearance.orbRadius', null, 'Assistant button roundness'),
      `${immersive.orb_radius * 2}%`,
      orbRadiusControl,
    );

    const orbBorder = select({
      options: [
        { value: 'none', label: t('settings.appearance.orbBorder.none', null, 'None') },
        { value: 'hairline', label: t('settings.appearance.orbBorder.hairline', null, 'Hairline') },
        { value: 'palette', label: t('settings.appearance.orbBorder.palette', null, 'All accents (ring)') },
      ],
      onChange: (value) => setImmersive({ orb_border: value }),
    });
    orbBorder.select.value = immersive.orb_border;

    /* The dot grid inside the bar (voiceDots.js): how it moves and what it
       follows. The preview beside the effect is the same renderer on a looped
       demo exchange (listen → tools → speak), in the bar's own colours. */
    const reactLabels = {
      voice: t('settings.appearance.orbReact.voice', null, 'Voice'),
      tools: t('settings.appearance.orbReact.tools', null, 'Tools'),
      both: t('settings.appearance.orbReact.both', null, 'Both'),
    };
    const orbEffect = select({
      options: orbEffectOptions(),
      onChange: (value) => setImmersive({ orb_effect: value }),
    });
    orbEffect.select.value = immersive.orb_effect;
    const orbReact = select({
      options: ORB_REACTS.map((value) => ({ value, label: reactLabels[value] })),
      onChange: (value) => setImmersive({ orb_react: value }),
    });
    orbReact.select.value = immersive.orb_react;
    const dotsPreview = el('span', 'orb-preview');
    dotsPreview.setAttribute('aria-hidden', 'true');
    const preview = mountVoiceDots(dotsPreview, {
      demo: true,
      options: () => ({ effect: orbEffect.select.value, react: orbReact.select.value }),
    });
    cleanups.push(() => preview.destroy());
    const orbEffectRow = el('span', 'orb-effect-control');
    orbEffectRow.append(orbEffect.select, dotsPreview);

    /* Riding the top bar the voice bar takes the rail's size and hides with the
       bar, so the size and its own autohide only mean something on the edge it
       holds alone. */
    const ownEdgeRows = [autohideOrb, orbWidth.wrap, orbHeight.wrap];
    function syncAttached() {
      const attached = orbIsAttached();
      for (const row of ownEdgeRows) row.classList.toggle('hidden', attached);
    }
    syncAttached();

    /* Split, the two halves are set apart: the bar's own rows name the top
       half, and the bottom dock gets a hiding mode and a size of its own. */
    const barHideField = field(t('settings.appearance.barHide', null, 'Hide the dock'), barHide, {
      hint: t('settings.appearance.barHideHint', null,
        'A hidden dock comes back when the pointer rests at its edge.'),
    });
    const dockHideField = field(t('settings.appearance.dockHide', null, 'Hide the bottom dock'), dockHide);
    const windowMenuField = field(t('settings.appearance.windowMenu', null, 'Window menu in the top dock'), windowMenu);
    const barHideLabel = barHideField.querySelector('.settings-label');
    function syncSplit() {
      const split = barPosition.select.value === 'split';
      barHideLabel.textContent = split
        ? t('settings.appearance.barHideTop', null, 'Hide the top dock')
        : t('settings.appearance.barHide', null, 'Hide the dock');
      barSize.name.textContent = split
        ? t('settings.appearance.topBarSizeTop', null, 'Top dock size')
        : t('settings.appearance.topBarSize', null, 'Dock size');
      dockHideField.classList.toggle('hidden', !split);
      windowMenuField.classList.toggle('hidden', !split);
      dockSize.wrap.classList.toggle('hidden', !split);
      orbRadius.wrap.classList.toggle('hidden', !split);
    }
    syncSplit();

    // On a phone the layout decides these (preferences.js → effectiveImmersive);
    // css/mobile.css rests them there.
    const desktopOnly = (node) => { node.classList.add('settings-desktop-only'); return node; };
    return [
      pageHeading(t('settings.appearance.topBarHeading', null, 'Top bar & voice bar'), 'bar'),
      barPreview(),
      phoneTitles,
      desktopOnly(barHideField),
      desktopOnly(dockHideField),
      desktopOnly(windowMenuField),
      desktopOnly(field(t('settings.appearance.topBarStyle', null, 'Top bar style'), barStyle, {
        hint: t('settings.appearance.topBarStyleHint', null,
          'Every style works in every position, and the voice bar moves with the top bar when it is placed there.'),
      })),
      desktopOnly(field(t('settings.appearance.topBarPosition', null, 'Top bar position'), barPosition)),
      desktopOnly(barSize.wrap),
      desktopOnly(dockSize.wrap),
      desktopOnly(autohideOrb),
      desktopOnly(field(t('settings.appearance.orbPosition', null, 'Voice bar position'), orbPosition, {
        hint: t('settings.appearance.orbPositionHint', null,
          'In the dock, the voice bar sits in the dock\'s row, takes its height and rounding, '
          + 'and moves and hides with it on whichever screen edge the dock sits. '
          + 'With a split bar it is the bottom dock\'s first icon, rounded as set below. '
          + 'Width, height and the voice bar\'s own autohide apply only in the other positions.'),
      })),
      field(t('settings.appearance.orbStyle', null, 'Voice bar style'), orbStyle),
      orbColorField,
      field(t('settings.appearance.orbEffect', null, 'Voice bar effect'), orbEffectRow),
      field(t('settings.appearance.orbReact', null, 'Dots react to'), orbReact),
      orbWidth.wrap,
      orbHeight.wrap,
      orbRadius.wrap,
      field(t('settings.appearance.orbBorder', null, 'Voice bar border'), orbBorder, {
        hint: t('settings.appearance.orbBorderHint', null, 'Border of the bar itself.'),
      }),
    ];
  }

  /* Content of the clock and weather chips: the clock's date and the weather
   * description can each be hidden, leaving the time and the icon + degrees —
   * see hudWidgetsShared.js + preferences.js. */
  /** The plugin launcher the three-finger swipe down opens. */
  function buildLauncherControls() {
    const launcher = getLauncher();
    const labels = {
      grid: t('settings.appearance.launcher.grid', null, 'Grid: every plugin as a big icon, search on top'),
      sheet: t('settings.appearance.launcher.sheet', null, 'Sheet: a sheet from the dock, plugins by category'),
      command: t('settings.appearance.launcher.command', null, 'Command: a palette from the dock, keyboard first'),
      mosaic: t('settings.appearance.launcher.mosaic', null, 'Mosaic: recent files as tiles above every plugin'),
    };
    const style = select({
      options: LAUNCHER_STYLES.map((value) => ({ value, label: labels[value] })),
      onChange: (value) => setLauncher({ style: value }),
    });
    style.select.value = launcher.style;
    const recents = toggleRow({
      label: t('settings.appearance.launcher.recents', null, 'Show recent files'),
      hint: t('settings.appearance.launcher.recentsHint', null, 'The newest files of your home folders, with their previews. The same list as Recent in Files (needs the Files plugin).'),
      checked: launcher.recents,
      onChange: (checked) => setLauncher({ recents: checked }),
    });
    const windows = toggleRow({
      label: t('settings.appearance.launcher.windows', null, 'Show open windows'),
      hint: t('settings.appearance.launcher.windowsHint', null, 'Previews of the open windows in the launcher. Off by default: swiping up already shows every window.'),
      checked: launcher.windows,
      onChange: (checked) => setLauncher({ windows: checked }),
    });
    return [
      pageHeading(t('settings.appearance.launcher.heading', null, 'Launcher'), 'launcher'),
      launcherPreview(),
      field(t('settings.appearance.launcher.style', null, 'Launcher style'), style, {
        hint: t('settings.appearance.launcher.styleHint', null, 'Swipe down with three fingers to open it. It follows your theme, icons and motion.'),
      }),
      recents,
      windows,
      // What its search field may look in lives in Settings > Search.
      listItem({
        leading: 'ui/search',
        title: t('settings.appearance.launcher.searchLink', null, 'What the search looks in'),
        trailing: 'ui/chevron-right',
        onClick: () => selectSettingsSection('search'),
      }),
    ];
  }

  function buildHudWidgetControls() {
    const widgets = getHudWidgets();
    const clockDate = toggleRow({
      label: t('settings.appearance.clockDate', null, 'Clock date'),
      hint: t('settings.appearance.clockDateHint', null, 'Show the date beside the time in the top bar.'),
      checked: widgets.clock_date,
      onChange: (checked) => setHudWidgets({ clock_date: checked }),
    });
    const weatherText = toggleRow({
      label: t('settings.appearance.weatherText', null, 'Weather description'),
      hint: t('settings.appearance.weatherTextHint', null, 'Show the conditions in words beside the temperature. Off leaves just the icon and the degrees.'),
      checked: widgets.weather_text,
      onChange: (checked) => setHudWidgets({ weather_text: checked }),
    });

    return [
      pageHeading(t('settings.appearance.topBarWidgets', null, 'Top bar widgets'), 'bar'),
      el('p', 'settings-hint', t('settings.appearance.topBarWidgetsHint', null, 'Choose what the clock and weather buttons in the top bar show.')),
      clockDate,
      weatherText,
    ];
  }

  /* Content of the top-bar host status chips: the device label and the numeric
   * percentage (volume / signal / battery) can each be hidden. Both off leaves
   * an icon-only button — see hudChipsShared.js + preferences.js. */
  function buildHudChipControls() {
    const chips = getHudChips();
    const names = toggleRow({
      label: t('settings.appearance.deviceNames', null, 'Device names'),
      hint: t('settings.appearance.deviceNamesHint', null, 'Show the device or network name in the sound, network, Bluetooth and battery buttons.'),
      checked: chips.name,
      onChange: (checked) => setHudChips({ name: checked }),
    });
    const percent = toggleRow({
      label: t('settings.appearance.percentages', null, 'Percentages'),
      hint: t('settings.appearance.percentagesHint', null, 'Show volume, signal and battery numbers. Turn both off for icon-only buttons.'),
      checked: chips.percent,
      onChange: (checked) => setHudChips({ percent: checked }),
    });

    return [
      pageHeading(t('settings.appearance.hostStatusChips', null, 'Status buttons'), 'bar'),
      el('p', 'settings-hint', t('settings.appearance.hostStatusChipsHint', null, 'Choose what the sound, network, Bluetooth and battery buttons in the top bar show.')),
      names,
      percent,
    ];
  }

  /* ── System ─────────────────────────────────────────────────── */

  /** Terminal style — only when the Terminal plugin is installed. A style
   *  is the cursor's motion and the surface's shape; colours stay the theme's. */
  function buildTerminalControls() {
    if (!isPluginActive('terminal')) return [];
    const labels = {
      smear: t('settings.appearance.terminal.smear', null, 'Minimal: bare text, a block cursor that smears as it moves'),
      glass: t('settings.appearance.terminal.glass', null, 'Glass: translucent, an accent beam that sheds sparks'),
      paper: t('settings.appearance.terminal.paper', null, 'Paper: command marks in the margin, a highlighter trail'),
      blocks: t('settings.appearance.terminal.blocks', null, 'Blocks: every command a card, a springy block cursor'),
    };
    const style = select({
      options: TERMINAL_STYLES.map((value) => ({ value, label: labels[value] })),
      onChange: (value) => setTerminalStyle(value),
    });
    style.select.value = getTerminalStyle();
    return [
      pageHeading(t('settings.appearance.terminal.heading', null, 'Terminal'), 'style'),
      field(t('settings.appearance.terminal.style', null, 'Terminal style'), style, {
        hint: t('settings.appearance.terminal.hint', null, 'Colours follow the theme and your accent. Command marks and blocks need bash or zsh; reduced motion and the power saver turn the cursor trail off.'),
      }),
    ];
  }

  function buildAppearancePanel() {
    const theme = select({
      onChange: async (value) => {
        // The change plays the motion language's view transition, opening
        // from the picker itself.
        await switchTheme(value, { origin: theme.select });
        void import('../familyTrophies.js').then((m) => m.familyEvent('theme')).catch(() => {});
        buildAccentSwatches(accentSwatches);
        buildGradientSwatches(gradientSwatches);
      },
    });

    const iconset = select({
      options: iconsetOptions().map(({ value, label }) => ({ value, label })),
      onChange: (value) => {
        setIconset(value);
        refreshIcons();
        refreshPluginIcons();
      },
    });
    iconset.select.value = getIconsetChoice();
    const iconsetField = field(t('settings.appearance.iconset', null, 'Icon set'), iconset, {
      hint: iconsetOptions().find((o) => o.value === getIconsetChoice())?.hint
        || t('settings.appearance.iconsetHint', null, 'Infinity is coloured; Slot-Beauty is the monochrome line set. Themes may still override individual icons.'),
    });

    const tintIcons = toggleRow({
      label: t('settings.appearance.tintedIcons', null, 'Accent-tinted icons'),
      hint: t('settings.appearance.tintedIconsHint', null, 'Recolour the set’s artwork (folders, app and file icons) to your accent. Off keeps each set’s native colours.'),
      checked: tintEnabled(),
      onChange: (checked) => {
        setTint(checked);
        refreshIcons();
        refreshPluginIcons();
      },
    });

    const accentSwatches = el('div', 'swatch-row');
    accentSwatches.setAttribute('role', 'radiogroup');
    const gradientSwatches = el('div', 'swatch-row swatch-row--gradient');
    gradientSwatches.setAttribute('role', 'radiogroup');

    const stopA = input({ type: 'color' });
    stopA.value = '#ffffff';
    const stopB = input({ type: 'color' });
    stopB.value = '#8a8a8a';
    const angle = slider({ min: 0, max: 360, step: 5, value: 135, onInput: () => applyCustomGradient() });
    const customControls = el('div', 'gradient-custom-controls');
    customControls.append(stopA, stopB, angle);
    const custom = el('details', 'gradient-custom');
    const summary = el('summary');
    summary.append(icon('ui/chevron-right', { size: 12 }), el('span', null, t('settings.appearance.customGradient', null, 'Custom gradient')));
    custom.appendChild(summary);
    custom.appendChild(customControls);

    function applyCustomGradient() {
      setGradient({ id: 'custom', stops: [stopA.value, stopB.value], angle: Number(angle.value) });
      applyAppearance();
      markActive(gradientSwatches, (n) => n.dataset.gradientId === 'custom');
    }
    on(stopA, 'input', applyCustomGradient);
    on(stopB, 'input', applyCustomGradient);
    on(angle, 'input', applyCustomGradient);

    const font = select({
      options: [{ value: getFont(), label: getFont() }],
      onChange: (value) => setFont(value),
    });
    // Populated from the host's installed fonts (GET /api/fonts). The current
    // choice is kept even when it is not installed here, so a preference carried
    // from another machine never silently resets.
    void listFonts().then((families) => {
      const values = families.slice();
      const current = getFont();
      if (current !== FONT_THEME && !values.includes(current)) values.unshift(current);
      font.setOptions([
        ...values.map((f) => ({ value: f, label: f })),
        { value: FONT_THEME, label: t('settings.appearance.themeDefault', null, 'Theme default') },
      ]);
      font.select.value = getFont();
    });
    font.select.value = getFont();
    const fontField = field(t('settings.appearance.globalFont', null, 'Global font'), font, {
      hint: t('settings.appearance.globalFontHint', null, 'Every installed system font is listed. “Theme default” restores the active theme’s own fonts.'),
    });

    const backgroundChildren = buildBackgroundControls();
    const windowSurfaceChildren = buildWindowSurfaceControls();
    const topBarChildren = buildTopBarControls();
    const launcherChildren = buildLauncherControls();
    const hudWidgetChildren = buildHudWidgetControls();
    const hudChipChildren = buildHudChipControls();

    // Interface scale: a host setting, applied by the kiosk shell as page zoom.
    // Changing it re-lays-out the page, so the Terminal re-fits automatically.
    const scale = select({
      options: SCALE_OPTIONS.map((o) => ({
        value: o.value,
        label: o.value === 'auto' ? t('settings.appearance.scale.auto', null, o.label) : o.label,
      })),
      onChange: (value) => void applyScale(value),
    });
    const scaleField = field(t('settings.appearance.interfaceScale', null, 'Interface scale'), scale);
    const scaleHint = el('p', 'settings-hint');
    scaleField.appendChild(scaleHint);

    async function refreshScale() {
      try {
        const data = await getDisplayScale();
        const stored = data?.scale ?? 'auto';
        scale.select.value = String(stored);
        const resolved = data?.resolved;
        const pct = typeof resolved === 'number' && Number.isFinite(resolved)
          ? Math.round(resolved * 100) : null;
        const dpi = data?.dpi;
        const panel = typeof dpi === 'number' && dpi > 0
          ? t('settings.appearance.scale.panel', { dpi: Math.round(dpi) }, ` on this ${Math.round(dpi)}-DPI screen`)
          : '';
        scaleHint.textContent = pct
          ? t('settings.appearance.scale.applied', { percent: pct, panel }, `Currently ${pct}%${panel}. Scales the whole desktop. Auto follows this screen's pixel density, the right default on a high-DPI screen, and it also cuts rendering cost.`)
          : t('settings.appearance.scale.hint', null, `Scales the whole desktop. Auto follows this screen's pixel density, the right default on a high-DPI screen, and it also cuts rendering cost.`);
      } catch (_) {
        scaleHint.textContent = t('settings.appearance.scale.readFailed', null, 'Could not read the current scale.');
      }
    }

    async function applyScale(value) {
      try {
        await setDisplayScale(value);
        await refreshScale();
        toast(t('settings.appearance.scale.updated', null, 'Interface scale updated'));
      } catch (err) {
        toast(err?.message || t('settings.appearance.scale.updateFailed', null, 'Could not change the interface scale'), { type: 'error' });
        void refreshScale();
      }
    }

    // Deferred so the swatches exist in the DOM before they are built.
    queueMicrotask(() => {
      buildAccentSwatches(accentSwatches);
      buildGradientSwatches(gradientSwatches);
      custom.open = getGradient().id === 'custom';
      const g = getGradient();
      if (g.id === 'custom' && g.stops?.length >= 2) {
        stopA.value = g.stops[0];
        stopB.value = g.stops[1];
        if (Number.isFinite(g.angle)) angle.value = String(g.angle);
      }
      void listThemes().then((themes) => {
        theme.setOptions(themes.map((name) => ({
          value: name,
          label: name === getActiveTheme() ? (getThemeManifest()?.label || name) : name.charAt(0).toUpperCase() + name.slice(1),
        })));
        theme.select.value = getActiveTheme();
      });
      void refreshScale();
    });

    const motionLabels = {
      kinetic: t('settings.appearance.motion.kinetic', null, 'Kinetic: curtains, masks and moving type'),
      fluid: t('settings.appearance.motion.fluid', null, 'Fluid: springs that grow out of where you tapped'),
      depth: t('settings.appearance.motion.depth', null, 'Depth: things arrive from depth, the rest steps back'),
    };
    const motion = select({
      options: MOTION_CHOICES.map((value) => ({ value, label: motionLabels[value] })),
      onChange: (value) => setDesktopSurface({ motion: value }),
    });
    motion.select.value = getDesktopSurface().motion;
    const motionField = field(t('settings.appearance.motion.label', null, 'Motion'), motion);

    const tabs = pageTabs({
      id: 'appearance',
      label: t('settings.appearance.pages', null, 'Appearance pages'),
      pages: [
        { value: 'style', label: t('settings.appearance.page.style', null, 'Style') },
        { value: 'windows', label: t('settings.appearance.page.windows', null, 'Windows') },
        { value: 'bar', label: t('settings.appearance.page.bar', null, 'Bar') },
        { value: 'launcher', label: t('settings.appearance.page.launcher', null, 'Launcher') },
        { value: 'background', label: t('settings.appearance.page.background', null, 'Background') },
      ],
    });

    return [
      tabs,
      pageHeading(t('settings.appearance.themeColours', null, 'Theme & colours'), 'style'),
      stylePreview(),
      field(t('settings.appearance.theme', null, 'Theme'), theme),
      motionField,
      iconsetField,
      tintIcons,
      field(t('settings.appearance.accent', null, 'Accent'), accentSwatches),
      field(t('settings.appearance.gradient', null, 'Gradient'), gradientSwatches),
      custom,
      fontField,
      ...buildTerminalControls(),
      pageHeading(t('common.display', null, 'Display'), 'windows'),
      scaleField,
      ...windowSurfaceChildren,
      ...topBarChildren,
      ...hudWidgetChildren,
      ...hudChipChildren,
      ...launcherChildren,
      pageHeading(t('settings.appearance.background.heading', null, 'Background'), 'background'),
      el('p', 'settings-hint', t('settings.appearance.background.hint', null, 'The full-screen backdrop behind the desktop: the default mesh, your gradient, a photo, or a subtle animation.')),
      ...backgroundChildren,
    ];
  }


  return buildAppearancePanel();
}
