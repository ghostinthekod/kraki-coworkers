// Opens links to Markdown files inside the page instead of as raw text. The rendering is
// marked (https://marked.js.org, MIT) and GitHub's styles (github-markdown-css, MIT), loaded
// from cdnjs on the first click. The text comes from bundle.js (built by build.js: pages
// opened from disk can't fetch other files) or, over HTTP, from the file itself.
//
// Ctrl/Cmd/Shift/middle-click still opens the raw file. Esc or the backdrop closes the viewer.
(function () {
  'use strict';
  var BASE = document.currentScript ? document.currentScript.src.replace(/[^/]*$/, '') : '';
  var MARKED = 'https://cdnjs.cloudflare.com/ajax/libs/marked/12.0.2/marked.min.js';
  var GH_CSS = 'https://cdnjs.cloudflare.com/ajax/libs/github-markdown-css/5.5.1/github-markdown.min.css';
  var ready = null;
  var stack = [];
  var ui = null;

  function isMd(url) { return /\.md$/i.test(url.pathname); }

  function loadScript(src) {
    return new Promise(function (resolve) {
      var s = document.createElement('script');
      s.src = src;
      s.onload = function () { resolve(true); };
      s.onerror = function () { resolve(false); };
      document.head.appendChild(s);
    });
  }

  // The bundle, the renderer and its styles, once.
  function assets() {
    if (ready) return ready;
    var css = document.createElement('link');
    css.rel = 'stylesheet';
    css.href = GH_CSS;
    document.head.appendChild(css);
    ready = Promise.all([window.MD_BUNDLE ? true : loadScript(BASE + 'bundle.js'), window.marked ? true : loadScript(MARKED)]);
    return ready;
  }

  // The packed file whose path ends the URL's path; the longest match wins (README.md is in
  // more than one folder).
  function packed(url) {
    var bundle = window.MD_BUNDLE || {};
    var path = decodeURIComponent(url.pathname);
    var best = null;
    Object.keys(bundle).forEach(function (k) {
      if ((path === '/' + k || path.slice(-k.length - 1) === '/' + k) && (!best || k.length > best.length)) best = k;
    });
    return best ? { key: best, text: bundle[best] } : null;
  }

  // The packed file sharing the most trailing path parts with the URL: a server whose root is
  // docs/ turns ../GUIDE.md into /GUIDE.md. Ties go to the shortest path.
  function nearest(url) {
    var bundle = window.MD_BUNDLE || {};
    var parts = decodeURIComponent(url.pathname).split('/').filter(Boolean);
    var best = null;
    var bestScore = 0;
    Object.keys(bundle).forEach(function (k) {
      var kp = k.split('/');
      var n = 0;
      while (n < kp.length && n < parts.length && kp[kp.length - 1 - n] === parts[parts.length - 1 - n]) n += 1;
      if (n > bestScore || (n === bestScore && n > 0 && k.length < best.length)) { best = k; bestScore = n; }
    });
    return best ? { key: best, text: bundle[best] } : null;
  }

  // From the bundle; over HTTP from the file itself; else the closest packed file.
  function text(url) {
    var hit = packed(url);
    if (hit) return Promise.resolve(hit);
    if (!/^https?:$/.test(location.protocol)) return Promise.resolve(nearest(url));
    return fetch(url.href).then(function (r) { return r.ok ? r.text() : null; })
      .then(function (t) {
        var near = nearest(url);
        if (t === null) return near;
        return { key: near ? near.key : decodeURIComponent(url.pathname).replace(/^\//, ''), text: t };
      })
      .catch(function () { return nearest(url); });
  }

  function build() {
    var style = document.createElement('style');
    style.textContent = [
      '.mdv-backdrop { position: fixed; inset: 0; z-index: 1000; background: rgba(10, 14, 20, 0.55); display: flex; align-items: center; justify-content: center; padding: 16px; }',
      '.mdv-backdrop[hidden], .mdv-bar [hidden] { display: none; }',
      '.mdv-panel { background: var(--surface, #fff); color: var(--fg, #141a22); border: 1px solid var(--line, #d9dee6); border-radius: 12px; width: min(1000px, 100%); height: min(90vh, 100%); display: flex; flex-direction: column; overflow: hidden; box-shadow: 0 20px 60px rgba(0,0,0,.35); }',
      '.mdv-bar { display: flex; align-items: center; gap: 10px; padding: 10px 14px; border-bottom: 1px solid var(--line, #d9dee6); font: 14px var(--font-body, system-ui, sans-serif); }',
      '.mdv-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-mono, monospace); font-size: 13px; color: var(--muted, #586273); }',
      '.mdv-bar button, .mdv-bar a { border: 1px solid var(--line, #d9dee6); background: var(--surface-2, #eef1f5); color: var(--fg, #141a22); border-radius: 7px; padding: 4px 10px; font: 500 13px var(--font-body, system-ui, sans-serif); cursor: pointer; text-decoration: none; white-space: nowrap; }',
      '.mdv-bar button:hover, .mdv-bar a:hover { border-color: var(--accent, #1f5fbf); color: var(--accent, #1f5fbf); }',
      '.mdv-body { flex: 1; overflow: auto; }',
      '.mdv-body .markdown-body { padding: 24px 32px 48px; min-height: 100%; box-sizing: border-box; }',
      '.mdv-body pre.mdv-raw { margin: 0; padding: 24px; white-space: pre-wrap; font: 13px/1.5 var(--font-mono, monospace); }',
      '@media (max-width: 640px) { .mdv-backdrop { padding: 0; } .mdv-panel { height: 100%; border-radius: 0; } .mdv-body .markdown-body { padding: 16px; } }',
    ].join('\n');
    document.head.appendChild(style);
    var backdrop = document.createElement('div');
    backdrop.className = 'mdv-backdrop';
    backdrop.hidden = true;
    backdrop.innerHTML = '<div class="mdv-panel" role="dialog" aria-modal="true" aria-label="Markdown file">'
      + '<div class="mdv-bar"><button type="button" class="mdv-back" aria-label="Back">← Back</button>'
      + '<span class="mdv-title"></span><a class="mdv-raw" target="_blank" rel="noopener">Open the file</a>'
      + '<button type="button" class="mdv-close" aria-label="Close">✕</button></div>'
      + '<div class="mdv-body"></div></div>';
    document.body.appendChild(backdrop);
    backdrop.addEventListener('click', function (e) { if (e.target === backdrop) close(); });
    backdrop.querySelector('.mdv-close').addEventListener('click', close);
    backdrop.querySelector('.mdv-back').addEventListener('click', function () { stack.pop(); show(stack.pop()); });
    document.addEventListener('keydown', function (e) { if (e.key === 'Escape' && !backdrop.hidden) close(); });
    return {
      backdrop: backdrop,
      body: backdrop.querySelector('.mdv-body'),
      title: backdrop.querySelector('.mdv-title'),
      raw: backdrop.querySelector('.mdv-raw'),
      back: backdrop.querySelector('.mdv-back'),
    };
  }

  function close() {
    if (!ui) return;
    ui.backdrop.hidden = true;
    stack = [];
    document.documentElement.style.overflow = '';
  }

  // GitHub's heading ids, so links like adr/0008.md#g5 land on the heading.
  function slug(s, seen) {
    var base = s.trim().toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, '').replace(/\s/g, '-');
    var id = base;
    var n = 0;
    while (seen[id]) { n += 1; id = base + '-' + n; }
    seen[id] = true;
    return id;
  }

  // Links and images are relative to the Markdown file, not to this page.
  function fixLinks(root, fileUrl) {
    var seen = {};
    root.querySelectorAll('h1, h2, h3, h4, h5, h6').forEach(function (h) { if (!h.id) h.id = slug(h.textContent, seen); });
    root.querySelectorAll('img[src]').forEach(function (img) { img.src = new URL(img.getAttribute('src'), fileUrl).href; });
    root.querySelectorAll('a[href]').forEach(function (a) {
      var href = a.getAttribute('href');
      if (href.charAt(0) === '#') {
        a.addEventListener('click', function (e) { e.preventDefault(); scrollTo(href.slice(1)); });
        return;
      }
      var url = new URL(href, fileUrl);
      a.href = url.href;
      if (!/^(https?:|file:)$/.test(url.protocol)) return;
      if (isMd(url)) {
        a.addEventListener('click', function (e) {
          if (e.ctrlKey || e.metaKey || e.shiftKey || e.button === 1) return;
          e.preventDefault();
          show(url);
        });
      } else if (url.origin !== location.origin || url.protocol !== location.protocol) {
        a.target = '_blank';
        a.rel = 'noopener';
      }
    });
  }

  function scrollTo(id) {
    var el = id && document.getElementById(decodeURIComponent(id));
    if (el && ui.body.contains(el)) el.scrollIntoView({ block: 'start' });
  }

  function show(url) {
    if (!url) return close();
    ui = ui || build();
    return assets().then(function () { return text(url); }).then(function (file) {
      if (!file) { location.href = url.href; return; }
      stack.push(url);
      ui.title.textContent = file.key;
      ui.raw.href = url.href.replace(/#.*$/, '');
      ui.back.hidden = stack.length < 2;
      if (window.marked) {
        ui.body.innerHTML = '<article class="markdown-body"></article>';
        ui.body.firstChild.innerHTML = window.marked.parse(file.text);
        fixLinks(ui.body.firstChild, url);
      } else {
        // Offline: the renderer didn't load; the text is still readable.
        ui.body.innerHTML = '<pre class="mdv-raw"></pre>';
        ui.body.firstChild.textContent = file.text;
      }
      ui.backdrop.hidden = false;
      document.documentElement.style.overflow = 'hidden';
      ui.body.scrollTop = 0;
      if (url.hash) scrollTo(url.hash.slice(1));
    });
  }

  document.addEventListener('click', function (e) {
    if (e.defaultPrevented || e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
    var a = e.target.closest && e.target.closest('a[href]');
    if (!a || (ui && ui.backdrop.contains(a))) return;
    var url = new URL(a.getAttribute('href'), location.href);
    if (!isMd(url)) return;
    e.preventDefault();
    stack = [];
    show(url);
  });
})();
