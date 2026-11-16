// Diagrams and screenshots: shown fitted to the page; a click (or the Zoom button) opens them
// full screen at their real size, with wheel/pinch zoom around the pointer and drag to pan.
// Shared by every docs page (it was docs/architecture.html's own viewer). It adds its styles
// and its dialog itself, and attaches to every figure.diagram and figure.shot with an <img>.
(function () {
  'use strict';
  var css = [
    // Fitted on the page: a large diagram is an overview here, the viewer shows the detail.
    // Fitted to the column (each image's size is set from its width attribute, below).
    'figure.diagram .scroll { overflow-x: hidden !important; }',
    'figure.dv { position: relative; }',
    'figure.dv img { cursor: zoom-in; }',
    '.zoom-btn { position: absolute; top: 10px; right: 10px; z-index: 1; font: 500 13px var(--font-body, system-ui); color: var(--fg); background: var(--surface); border: 1px solid var(--line); border-radius: 8px; padding: 5px 10px; cursor: pointer; }',
    '.zoom-btn:hover { background: var(--surface-2); }',
    '.zoom-btn:focus-visible, .vbtns button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }',
    'dialog#dviewer { width: 100vw; height: 100vh; max-width: none; max-height: none; margin: 0; padding: 0; border: 0; background: var(--bg); color: var(--fg); }',
    'dialog#dviewer[open] { display: flex; flex-direction: column; }',
    'dialog#dviewer::backdrop { background: rgba(0, 0, 0, 0.5); }',
    '#dviewer .vbar { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; padding: max(10px, env(safe-area-inset-top, 0px)) max(16px, env(safe-area-inset-right, 0px)) 10px max(16px, env(safe-area-inset-left, 0px)); border-bottom: 1px solid var(--line); background: var(--surface); }',
    '#dviewer .vbar span { font-family: var(--font-display, system-ui); font-weight: 600; font-size: 16px; min-width: 0; }',
    '#dviewer .vbtns { display: flex; gap: 6px; align-items: center; }',
    '#dviewer .vbtns button { font: 500 14px var(--font-body, system-ui); color: var(--fg); background: var(--surface-2); border: 1px solid var(--line); border-radius: 8px; padding: 6px 12px; min-width: 40px; cursor: pointer; }',
    '#dviewer .vbtns button:hover { border-color: var(--accent); }',
    '#dviewer .vbtns output { font: 500 13px var(--font-mono, monospace); color: var(--muted); min-width: 48px; text-align: center; font-variant-numeric: tabular-nums; }',
    '#dviewer .vstage { position: relative; flex: 1; overflow: hidden; touch-action: none; cursor: grab; background: var(--surface); }',
    '#dviewer .vstage.dragging { cursor: grabbing; }',
    '#dviewer .vstage img { position: absolute; left: 0; top: 0; transform-origin: 0 0; max-width: none; user-select: none; -webkit-user-drag: none; }',
    '#dviewer .vhint { position: absolute; left: 50%; bottom: max(12px, env(safe-area-inset-bottom, 0px)); transform: translateX(-50%); font-size: 12px; color: var(--muted); background: var(--surface-2); border: 1px solid var(--line); border-radius: 999px; padding: 4px 12px; pointer-events: none; white-space: nowrap; }',
  ].join('\n');

  var figures = Array.prototype.filter.call(document.querySelectorAll('figure.diagram, figure.shot'), function (f) { return f.querySelector('img'); });
  if (!figures.length) return;

  var style = document.createElement('style');
  style.textContent = css;
  document.head.appendChild(style);
  var dlg = document.createElement('dialog');
  dlg.id = 'dviewer';
  dlg.setAttribute('aria-labelledby', 'dvtitle');
  dlg.innerHTML = '<div class="vbar"><span id="dvtitle">Diagram</span><div class="vbtns">'
    + '<button type="button" data-act="out" aria-label="Zoom out">−</button><output id="dvzoom">100%</output>'
    + '<button type="button" data-act="in" aria-label="Zoom in">+</button><button type="button" data-act="fit">Fit</button>'
    + '<button type="button" data-act="one">100%</button><button type="button" data-act="close" aria-label="Close viewer">Close</button>'
    + '</div></div><div class="vstage" id="dvstage"><img id="dvimg" alt="">'
    + '<div class="vhint">Scroll or pinch to zoom · drag to pan · double-click to zoom in · Esc to close</div></div>';
  document.body.appendChild(dlg);

  var stage = dlg.querySelector('#dvstage');
  var img = dlg.querySelector('#dvimg');
  var title = dlg.querySelector('#dvtitle');
  var zoomOut = dlg.querySelector('#dvzoom');
  var s = 1, x = 0, y = 0, nw = 1, nh = 1;
  var MIN = 0.1, MAX = 8;

  function apply() {
    img.style.transform = 'translate(' + x + 'px,' + y + 'px) scale(' + s + ')';
    zoomOut.textContent = Math.round(s * 100) + '%';
  }
  function zoomAt(cx, cy, f) {
    var ns = Math.min(MAX, Math.max(MIN, s * f));
    f = ns / s;
    x = cx - (cx - x) * f;
    y = cy - (cy - y) * f;
    s = ns;
    apply();
  }
  function center() {
    var r = stage.getBoundingClientRect();
    x = (r.width - nw * s) / 2;
    y = (r.height - nh * s) / 2;
    apply();
  }
  // Fit, but never blown up past real size: a small screenshot stays sharp.
  function fit() {
    var r = stage.getBoundingClientRect();
    s = Math.min(1, Math.min(r.width / nw, r.height / nh) * 0.94);
    center();
  }
  function one() { s = 1; center(); }
  function mid() { var r = stage.getBoundingClientRect(); return [r.width / 2, r.height / 2]; }

  // The image showing right now (light or dark copy).
  function visibleImg(fig) {
    var imgs = fig.querySelectorAll('img');
    for (var i = 0; i < imgs.length; i++) if (imgs[i].offsetParent !== null) return imgs[i];
    return imgs[0];
  }
  // The viewer's title: the heading right above the figure, else its section's heading.
  function heading(fig) {
    var prev = fig.previousElementSibling;
    if (prev && /^H[2-4]$/.test(prev.tagName)) return prev.textContent;
    var sec = fig.closest('section');
    var h = sec && sec.querySelector('h2, h3');
    return h ? h.textContent : 'Diagram';
  }
  function open(fig) {
    var src = visibleImg(fig);
    // The width attribute is the drawing's real size; an SVG's naturalWidth can be anything.
    nw = +src.getAttribute('width') || src.naturalWidth || 1;
    nh = +src.getAttribute('height') || src.naturalHeight || 1;
    img.src = src.currentSrc || src.getAttribute('src');
    img.width = nw; img.height = nh;
    img.alt = src.alt;
    title.textContent = heading(fig);
    if (typeof dlg.showModal === 'function') dlg.showModal(); else dlg.setAttribute('open', '');
    requestAnimationFrame(fit);
  }

  // A diagram fills the column but never grows past its real size: D2's SVGs have no size of
  // their own, so the width attribute is the only measure of it.
  function fitToColumn(fig) {
    if (!fig.classList.contains('diagram')) return;
    Array.prototype.forEach.call(fig.querySelectorAll('img'), function (i) {
      var w = +i.getAttribute('width');
      i.style.setProperty('min-width', '0', 'important');
      i.style.setProperty('width', '100%', 'important');
      i.style.setProperty('max-width', w ? 'min(100%, ' + w + 'px)' : '100%', 'important');
      i.style.setProperty('height', 'auto', 'important');
      i.style.setProperty('margin-left', 'auto');
      i.style.setProperty('margin-right', 'auto');
    });
  }

  figures.forEach(function (fig) {
    fitToColumn(fig);
    fig.classList.add('dv');
    var btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'zoom-btn';
    btn.textContent = 'Zoom';
    btn.setAttribute('aria-label', 'Open this image in the zoom viewer');
    btn.addEventListener('click', function () { open(fig); });
    fig.insertBefore(btn, fig.firstChild);
    fig.addEventListener('click', function (e) { if (e.target.tagName === 'IMG') open(fig); });
  });

  dlg.querySelector('.vbtns').addEventListener('click', function (e) {
    var act = e.target.getAttribute && e.target.getAttribute('data-act');
    var m = mid();
    if (act === 'in') zoomAt(m[0], m[1], 1.25);
    else if (act === 'out') zoomAt(m[0], m[1], 0.8);
    else if (act === 'fit') fit();
    else if (act === 'one') one();
    else if (act === 'close') dlg.close();
  });

  stage.addEventListener('wheel', function (e) {
    e.preventDefault();
    var r = stage.getBoundingClientRect();
    zoomAt(e.clientX - r.left, e.clientY - r.top, Math.exp(-e.deltaY * 0.0015));
  }, { passive: false });

  stage.addEventListener('dblclick', function (e) {
    var r = stage.getBoundingClientRect();
    zoomAt(e.clientX - r.left, e.clientY - r.top, 2);
  });

  var pointers = {}, lastDist = 0, lastMid = null;
  function pts() { return Object.keys(pointers).map(function (k) { return pointers[k]; }); }
  stage.addEventListener('pointerdown', function (e) {
    stage.setPointerCapture(e.pointerId);
    pointers[e.pointerId] = { x: e.clientX, y: e.clientY };
    stage.classList.add('dragging');
    var p = pts();
    if (p.length === 2) {
      lastDist = Math.hypot(p[0].x - p[1].x, p[0].y - p[1].y);
      lastMid = { x: (p[0].x + p[1].x) / 2, y: (p[0].y + p[1].y) / 2 };
    }
  });
  stage.addEventListener('pointermove', function (e) {
    var prev = pointers[e.pointerId];
    if (!prev) return;
    var p = pts();
    if (p.length === 1) {
      x += e.clientX - prev.x;
      y += e.clientY - prev.y;
      pointers[e.pointerId] = { x: e.clientX, y: e.clientY };
      apply();
      return;
    }
    pointers[e.pointerId] = { x: e.clientX, y: e.clientY };
    p = pts();
    var d = Math.hypot(p[0].x - p[1].x, p[0].y - p[1].y);
    var m = { x: (p[0].x + p[1].x) / 2, y: (p[0].y + p[1].y) / 2 };
    var r = stage.getBoundingClientRect();
    if (lastDist) zoomAt(m.x - r.left, m.y - r.top, d / lastDist);
    if (lastMid) { x += m.x - lastMid.x; y += m.y - lastMid.y; apply(); }
    lastDist = d; lastMid = m;
  });
  function up(e) {
    delete pointers[e.pointerId];
    if (pts().length < 2) { lastDist = 0; lastMid = null; }
    if (!pts().length) stage.classList.remove('dragging');
  }
  stage.addEventListener('pointerup', up);
  stage.addEventListener('pointercancel', up);

  dlg.addEventListener('keydown', function (e) {
    var m = mid();
    if (e.key === '+' || e.key === '=') { zoomAt(m[0], m[1], 1.25); e.preventDefault(); }
    else if (e.key === '-') { zoomAt(m[0], m[1], 0.8); e.preventDefault(); }
    else if (e.key === '0') { fit(); e.preventDefault(); }
  });
  window.addEventListener('resize', function () { if (dlg.open) fit(); });
})();
