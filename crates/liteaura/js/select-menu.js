/*
 * select-menu.js — every page's <select> opens an in-page list, never the
 * platform popup.
 *
 * QtWebEngine 6.8 segfaults the whole shell when a native <select> dropdown
 * opens. On X11 (QTBUG-135036, fixed upstream in Qt 6.9.2) the popup is a
 * native window and Qt then handles an X event for a window that is already
 * gone; on Wayland the crash is in QtWaylandClient 6.8.2 as the popup opens. The shell's own controls avoid it with web/ui's `useSelectMenu()`;
 * a web page in the Browser (a sign-up form's country list) has no such
 * guard, so one click there restarted LiteAura.
 *
 * Injected at document creation into every frame of every view (see
 * `Shell::scriptSources` in shim/liteaura.cpp). It takes the gestures that
 * would open the popup (a primary mousedown on the field; Space, Enter, F4,
 * Alt+Up/Down on a focused field), cancels them, and draws the options in a
 * closed shadow root over the page. Choosing one sets the value and fires
 * `input` and `change`, as the popup would. Selects already armed by web/ui
 * (`data-select-menu-armed`) and list boxes (`multiple`, `size` > 1, which
 * have no popup) are left alone.
 */
(() => {
  'use strict';
  if (window.__liteauraSelectMenu) return;
  window.__liteauraSelectMenu = true;

  const MAX_HEIGHT = 320;
  let open = null;

  function popupSelect(target) {
    const el = target && target.closest ? target.closest('select') : null;
    if (!el || el.multiple || el.size > 1) return null;
    if (el.dataset && el.dataset.selectMenuArmed) return null;
    return el;
  }

  function close() {
    if (!open) return;
    const o = open;
    open = null;
    o.dispose();
  }

  function css(dark) {
    const bg = dark ? '#2b2b2f' : '#ffffff';
    const fg = dark ? '#f1f1f3' : '#1d1d1f';
    const dim = dark ? '#8e8e93' : '#8a8a8e';
    const hi = dark ? '#3d3d44' : '#e8eefc';
    const line = dark ? 'rgba(255,255,255,.12)' : 'rgba(0,0,0,.14)';
    return `
      :host { all: initial; }
      .menu { position: fixed; box-sizing: border-box; overflow-y: auto; overscroll-behavior: contain;
        background: ${bg}; color: ${fg}; border: 1px solid ${line}; border-radius: 8px;
        box-shadow: 0 8px 28px rgba(0,0,0,.22); padding: 4px; outline: none;
        font: 14px/1.3 system-ui, -apple-system, "Segoe UI", sans-serif; z-index: 2147483647; }
      .opt { padding: 6px 10px; border-radius: 5px; cursor: default; white-space: nowrap;
        overflow: hidden; text-overflow: ellipsis; }
      .opt.sel { font-weight: 600; }
      .opt.act { background: ${hi}; }
      .opt.off { color: ${dim}; }
      .opt.in { padding-left: 22px; }
      .group { padding: 6px 10px 2px; color: ${dim}; font-weight: 600; font-size: 12px; }
    `;
  }

  function show(el) {
    if (el.disabled) return;
    const again = open && open.select === el;
    close();
    if (again) return;
    const options = Array.from(el.options);
    if (!options.length) return;

    const host = document.createElement('liteaura-select-menu');
    host.style.cssText = 'all:initial;position:fixed;inset:0 auto auto 0;width:0;height:0;z-index:2147483647;';
    const root = host.attachShadow({ mode: 'closed' });
    const dark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
    const style = document.createElement('style');
    style.textContent = css(dark);
    const menu = document.createElement('div');
    menu.className = 'menu';
    menu.setAttribute('role', 'listbox');
    menu.tabIndex = -1;
    root.append(style, menu);

    const rows = [];
    let lastGroup = null;
    options.forEach((opt, index) => {
      const group = opt.parentElement && opt.parentElement.tagName === 'OPTGROUP' ? opt.parentElement : null;
      if (group && group !== lastGroup) {
        const head = document.createElement('div');
        head.className = 'group';
        head.textContent = group.label || '';
        menu.append(head);
      }
      lastGroup = group;
      const off = opt.disabled || !!(group && group.disabled);
      const row = document.createElement('div');
      row.className = 'opt' + (off ? ' off' : '') + (index === el.selectedIndex ? ' sel' : '') + (group ? ' in' : '');
      row.setAttribute('role', 'option');
      row.textContent = opt.label || opt.text || opt.value || ' ';
      row.addEventListener('mousedown', (e) => { e.preventDefault(); e.stopPropagation(); });
      row.addEventListener('mousemove', () => { if (!off) activate(index, false); });
      row.addEventListener('click', (e) => { e.preventDefault(); e.stopPropagation(); choose(index); });
      menu.append(row);
      rows.push({ row, off });
    });

    let active = el.selectedIndex;
    function enabled(i) { return i >= 0 && i < rows.length && !rows[i].off; }
    function activate(i, scroll) {
      if (rows[active]) rows[active].row.classList.remove('act');
      active = i;
      if (!rows[active]) return;
      rows[active].row.classList.add('act');
      if (scroll) rows[active].row.scrollIntoView({ block: 'nearest' });
    }
    function step(from, dir) {
      for (let i = from + dir; i >= 0 && i < rows.length; i += dir) if (enabled(i)) return i;
      return from;
    }
    function choose(i) {
      close();
      el.focus({ preventScroll: true });
      if (!enabled(i) || i === el.selectedIndex) return;
      el.selectedIndex = i;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    }

    (document.body || document.documentElement).append(host);

    function place() {
      const r = el.getBoundingClientRect();
      const vh = window.innerHeight;
      const vw = window.innerWidth;
      const below = vh - r.bottom - 8;
      const above = r.top - 8;
      const want = Math.min(MAX_HEIGHT, menu.scrollHeight + 2);
      const down = below >= Math.min(want, 160) || below >= above;
      const height = Math.max(80, Math.min(want, down ? below : above));
      const width = Math.min(Math.max(r.width, 160), vw - 16);
      menu.style.maxHeight = height + 'px';
      menu.style.minWidth = width + 'px';
      menu.style.maxWidth = Math.max(width, Math.min(480, vw - 16)) + 'px';
      const left = Math.max(8, Math.min(r.left, vw - menu.offsetWidth - 8));
      menu.style.left = left + 'px';
      menu.style.top = (down ? r.bottom + 2 : Math.max(8, r.top - 2 - Math.min(height, menu.offsetHeight))) + 'px';
    }
    place();
    activate(enabled(active) ? active : step(-1, 1), true);
    menu.focus({ preventScroll: true });

    let typed = '';
    let typedAt = 0;
    function onKey(e) {
      if (e.key === 'Escape' || e.key === 'Tab') { e.preventDefault(); close(); el.focus({ preventScroll: true }); return; }
      if (e.key === 'ArrowDown') { e.preventDefault(); activate(step(active, 1), true); return; }
      if (e.key === 'ArrowUp') { e.preventDefault(); activate(step(active, -1), true); return; }
      if (e.key === 'Home') { e.preventDefault(); activate(step(-1, 1), true); return; }
      if (e.key === 'End') { e.preventDefault(); activate(step(rows.length, -1), true); return; }
      if (e.key === 'PageDown') { e.preventDefault(); for (let n = 0; n < 8; n += 1) activate(step(active, 1), true); return; }
      if (e.key === 'PageUp') { e.preventDefault(); for (let n = 0; n < 8; n += 1) activate(step(active, -1), true); return; }
      if (e.key === 'Enter' || (e.key === ' ' && !typed)) { e.preventDefault(); choose(active); return; }
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        const now = Date.now();
        typed = (now - typedAt > 800 ? '' : typed) + e.key.toLowerCase();
        typedAt = now;
        for (let k = 1; k <= rows.length; k += 1) {
          const i = (active + (typed.length > 1 ? 0 : 1) + k - 1) % rows.length;
          if (enabled(i) && rows[i].row.textContent.trim().toLowerCase().startsWith(typed)) { activate(i, true); break; }
        }
      }
    }
    function onOutside(e) {
      if (e.composedPath().includes(host)) return;
      if (e.target === el) return; // the field's own mousedown toggles it
      close();
    }
    function onScroll(e) {
      if (e.target === menu || (e.composedPath && e.composedPath().includes(host))) return;
      close();
    }
    menu.addEventListener('keydown', onKey);
    menu.addEventListener('blur', () => setTimeout(() => {
      if (open && open.menu === menu && !menu.matches(':focus-within')) close();
    }, 0));
    window.addEventListener('mousedown', onOutside, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', close);

    open = {
      select: el,
      menu,
      dispose() {
        window.removeEventListener('mousedown', onOutside, true);
        window.removeEventListener('scroll', onScroll, true);
        window.removeEventListener('resize', close);
        host.remove();
      },
    };
  }

  window.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    const el = popupSelect(e.target);
    if (!el || el.disabled) return;
    e.preventDefault();
    el.focus({ preventScroll: true });
    show(el);
  }, true);

  window.addEventListener('keydown', (e) => {
    const el = popupSelect(e.target);
    if (!el || el.disabled) return;
    const opens = e.key === ' ' || e.key === 'Enter' || e.key === 'F4'
      || (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp'));
    if (!opens) return;
    e.preventDefault();
    e.stopPropagation();
    show(el);
  }, true);
})();
