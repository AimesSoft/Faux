/*
 * Faux docs — interactive behaviour.
 * Structure (sidebar, outline, highlighted code) is already in place from
 * toc.js; this file wires up theme, navigation, code tools, diagrams and search.
 */
(function () {
  'use strict';

  var PAGE = window.FAUX_PAGE || {};
  var doc = document.documentElement;
  var body = document.body;
  var reduceMotion = window.matchMedia && matchMedia('(prefers-reduced-motion: reduce)').matches;

  function $(sel, root) { return (root || document).querySelector(sel); }
  function $$(sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); }
  function store(key, value) { try { localStorage.setItem(key, value); } catch (e) {} }
  function load(key) { try { return localStorage.getItem(key); } catch (e) { return null; } }
  function announce(text) {
    var el = $('#announcer');
    if (!el) return;
    el.textContent = '';
    setTimeout(function () { el.textContent = text; }, 30);
  }
  function isTyping(el) {
    el = el || document.activeElement;
    if (!el) return false;
    var tag = el.tagName;
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable;
  }
  function loadScript(src) {
    return new Promise(function (resolve, reject) {
      var s = document.createElement('script');
      s.src = src;
      s.onload = resolve;
      s.onerror = function () { reject(new Error('无法载入 ' + src)); };
      document.head.appendChild(s);
    });
  }

  /* ------------------------------------------------------------------ theme */

  var themeListeners = [];
  var systemDark = window.matchMedia && matchMedia('(prefers-color-scheme: dark)');

  function themePref() {
    var p = load('faux-theme');
    return p === 'light' || p === 'dark' ? p : 'system';
  }
  function applyTheme() {
    var pref = themePref();
    var dark = pref === 'dark' || (pref === 'system' && systemDark && systemDark.matches);
    var before = doc.getAttribute('data-theme');
    doc.setAttribute('data-theme', dark ? 'dark' : 'light');
    doc.setAttribute('data-theme-pref', pref);
    $$('input[name="faux-theme"]').forEach(function (r) { r.checked = r.value === pref; });
    var btn = $('#theme-btn');
    if (btn) {
      var label = { system: '跟随系统', light: '浅色', dark: '深色' }[pref];
      btn.setAttribute('aria-label', '配色：' + label);
      btn.title = '配色：' + label;
    }
    if (before !== doc.getAttribute('data-theme')) themeListeners.forEach(function (fn) { fn(); });
  }
  $$('input[name="faux-theme"]').forEach(function (r) {
    r.addEventListener('change', function () {
      if (r.value === 'system') { try { localStorage.removeItem('faux-theme'); } catch (e) {} }
      else store('faux-theme', r.value);
      applyTheme();
    });
  });
  if (systemDark) {
    var onSystem = function () { if (themePref() === 'system') applyTheme(); };
    if (systemDark.addEventListener) systemDark.addEventListener('change', onSystem);
    else if (systemDark.addListener) systemDark.addListener(onSystem);
  }
  window.addEventListener('storage', function (e) { if (e.key === 'faux-theme') applyTheme(); });
  applyTheme();

  // Popover fallback for browsers without the Popover API.
  (function () {
    var pop = $('#theme-pop');
    var btn = $('#theme-btn');
    if (!pop || !btn) return;
    var native = typeof pop.showPopover === 'function';
    if (native) {
      pop.addEventListener('toggle', function (e) {
        btn.setAttribute('aria-expanded', e.newState === 'open');
        if (e.newState === 'open') {
          var r = btn.getBoundingClientRect();
          pop.style.top = Math.round(r.bottom + 8) + 'px';
          pop.style.right = Math.max(8, Math.round(window.innerWidth - r.right)) + 'px';
          var checked = $('input:checked', pop);
          if (checked) checked.focus();
        }
      });
      return;
    }
    pop.removeAttribute('popover');
    pop.classList.add('pop-fallback');
    btn.setAttribute('aria-expanded', 'false');
    function close() { pop.classList.remove('is-open'); btn.setAttribute('aria-expanded', 'false'); }
    btn.addEventListener('click', function (e) {
      e.stopPropagation();
      var open = !pop.classList.contains('is-open');
      pop.classList.toggle('is-open', open);
      btn.setAttribute('aria-expanded', open);
    });
    document.addEventListener('click', function (e) { if (!pop.contains(e.target)) close(); });
    document.addEventListener('keydown', function (e) { if (e.key === 'Escape') close(); });
  })();

  /* ---------------------------------------------------------------- sidebar */

  (function () {
    var scroll = $('#sidebar-scroll');
    if (!scroll) return;

    $$('.nav-group-btn', scroll).forEach(function (btn) {
      btn.addEventListener('click', function () {
        var group = btn.parentNode;
        var list = document.getElementById(btn.getAttribute('aria-controls'));
        var open = btn.getAttribute('aria-expanded') !== 'true';
        btn.setAttribute('aria-expanded', open);
        group.classList.toggle('is-open', open);
        if (list) list.hidden = !open;
        var name = group.getAttribute('data-group');
        var saved = [];
        try { saved = JSON.parse(load('faux-nav-open') || '[]'); } catch (e) {}
        saved = saved.filter(function (n) { return n !== name; });
        if (open) saved.push(name);
        store('faux-nav-open', JSON.stringify(saved));
      });
    });

    // Keep the sidebar's scroll position across page loads; reveal the current page.
    var cur = $('.nav-link.is-current', scroll);
    var saved = null;
    try { saved = sessionStorage.getItem('faux-nav-scroll'); } catch (e) {}
    if (saved !== null) scroll.scrollTop = +saved;
    if (cur) {
      var r = cur.getBoundingClientRect();
      var s = scroll.getBoundingClientRect();
      if (r.top < s.top + 8 || r.bottom > s.bottom - 8) {
        scroll.scrollTop += r.top - s.top - s.height / 3;
      }
    }
    window.addEventListener('pagehide', function () {
      try { sessionStorage.setItem('faux-nav-scroll', String(scroll.scrollTop)); } catch (e) {}
    });
  })();

  /* Mobile drawer */
  (function () {
    var toggle = $('#nav-toggle');
    var sidebar = $('#sidebar');
    var scrim = $('#scrim');
    var main = $('#content');
    if (!toggle || !sidebar) return;
    var mq = window.matchMedia('(max-width: 59.99rem)');

    function setOpen(open, restoreFocus) {
      doc.classList.toggle('nav-open', open);
      toggle.setAttribute('aria-expanded', open);
      toggle.setAttribute('aria-label', open ? '关闭目录' : '打开目录');
      if (scrim) scrim.hidden = !open;
      if (main) {
        if (open) main.setAttribute('inert', '');
        else main.removeAttribute('inert');
      }
      if (open) {
        var target = $('.nav-link.is-current', sidebar) || $('a, button', sidebar);
        if (target) target.focus({ preventScroll: false });
      } else if (restoreFocus) {
        toggle.focus();
      }
    }
    toggle.addEventListener('click', function () {
      setOpen(!doc.classList.contains('nav-open'), true);
    });
    if (scrim) scrim.addEventListener('click', function () { setOpen(false, true); });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && doc.classList.contains('nav-open')) setOpen(false, true);
    });
    sidebar.addEventListener('click', function (e) {
      var a = e.target.closest && e.target.closest('a[href]');
      if (a && mq.matches) setOpen(false, false);
    });
    var onChange = function () { if (!mq.matches) setOpen(false, false); };
    if (mq.addEventListener) mq.addEventListener('change', onChange);
    else if (mq.addListener) mq.addListener(onChange);
  })();

  /* ----------------------------------------------------------------- code */

  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      return navigator.clipboard.writeText(text).catch(function () { return legacyCopy(text); });
    }
    return legacyCopy(text);
  }
  function legacyCopy(text) {
    return new Promise(function (resolve, reject) {
      var ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      var ok = false;
      try { ok = document.execCommand('copy'); } catch (e) {}
      ta.remove();
      if (ok) resolve(); else reject(new Error('copy failed'));
    });
  }

  var wrapPref = load('faux-code-wrap');
  function defaultWrap() {
    if (wrapPref === 'on') return true;
    if (wrapPref === 'off') return false;
    return window.matchMedia('(max-width: 40rem)').matches;
  }

  function setupCode() {
    var blocks = $$('.code-block');
    var wrapAll = defaultWrap();
    blocks.forEach(function (block) {
      var pre = $('pre', block);
      var copy = $('.code-copy', block);
      var wrapBtn = $('.code-wrap', block);
      var label = $('.code-btn-label', copy);
      var timer = null;

      copy.addEventListener('click', function () {
        var text = pre.fauxSource != null ? pre.fauxSource : pre.textContent;
        copyText(text).then(function () {
          block.classList.add('is-copied');
          if (label) label.textContent = '已复制';
          announce('代码已复制');
          clearTimeout(timer);
          timer = setTimeout(function () {
            block.classList.remove('is-copied');
            if (label) label.textContent = '复制';
          }, 1600);
        }, function () {
          if (label) label.textContent = '复制失败';
          announce('无法访问剪贴板，请手动选择代码复制');
        });
      });

      function setWrap(on) {
        block.classList.toggle('is-wrapped', on);
        wrapBtn.setAttribute('aria-pressed', on);
        wrapBtn.title = on ? '取消自动换行' : '自动换行';
      }
      wrapBtn.addEventListener('click', function () {
        var on = !block.classList.contains('is-wrapped');
        wrapPref = on ? 'on' : 'off';
        store('faux-code-wrap', wrapPref);
        $$('.code-block').forEach(function (b) {
          var btn = $('.code-wrap', b);
          b.classList.toggle('is-wrapped', on);
          btn.setAttribute('aria-pressed', on);
          btn.title = on ? '取消自动换行' : '自动换行';
        });
        measure();
      });
      if (wrapAll) setWrap(true);
    });

    // Show the wrap toggle and make the block keyboard-scrollable only when it overflows.
    function measure() {
      blocks.forEach(function (block) {
        var pre = $('pre', block);
        var btn = $('.code-wrap', block);
        var wrapped = block.classList.contains('is-wrapped');
        if (wrapped) block.classList.remove('is-wrapped');
        var overflow = pre.scrollWidth > pre.clientWidth + 1;
        if (wrapped) block.classList.add('is-wrapped');
        btn.hidden = !(overflow || wrapped);
        block.classList.toggle('overflows', overflow && !wrapped);
        if (overflow && !wrapped) {
          pre.setAttribute('tabindex', '0');
          pre.setAttribute('aria-label', '代码（可横向滚动）');
        } else {
          pre.removeAttribute('tabindex');
          pre.removeAttribute('aria-label');
        }
      });
      $$('.table-wrap').forEach(function (w) {
        var overflow = w.scrollWidth > w.clientWidth + 1;
        w.classList.toggle('overflows', overflow);
        if (overflow) {
          w.setAttribute('tabindex', '0');
          w.setAttribute('role', 'region');
          w.setAttribute('aria-label', '表格（可横向滚动）');
        } else {
          w.removeAttribute('tabindex');
          w.removeAttribute('role');
          w.removeAttribute('aria-label');
        }
      });
    }
    measure();
    var t = null;
    window.addEventListener('resize', function () { clearTimeout(t); t = setTimeout(measure, 120); });
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(measure);
  }
  setupCode();

  // Other languages: use mdBook's bundled highlight.js only if such blocks exist.
  (function () {
    var pending = $$('code[data-hl="pending"]');
    if (!pending.length || !PAGE.hljs) return;
    loadScript(PAGE.hljs).then(function () {
      if (!window.hljs) return;
      pending.forEach(function (code) {
        try {
          if (window.hljs.highlightElement) window.hljs.highlightElement(code);
          else window.hljs.highlightBlock(code);
        } catch (e) {}
        code.removeAttribute('data-hl');
      });
    }).catch(function () {});
  })();

  /* ------------------------------------------------------------- diagrams */

  (function () {
    var figs = $$('figure.diagram');
    if (!figs.length || !PAGE.mermaid) return;
    var ready = null;
    var counter = 0;

    function cssVar(name) {
      return getComputedStyle(doc).getPropertyValue(name).trim();
    }
    function config() {
      var dark = doc.getAttribute('data-theme') === 'dark';
      return {
        startOnLoad: false,
        securityLevel: 'strict',
        theme: 'base',
        fontFamily: cssVar('--font-sans'),
        flowchart: { htmlLabels: true, curve: 'basis', padding: 12, nodeSpacing: 36, rankSpacing: 44 },
        themeVariables: {
          darkMode: dark,
          background: cssVar('--paper'),
          fontFamily: cssVar('--font-sans'),
          fontSize: '14px',
          primaryColor: cssVar('--shelf'),
          primaryTextColor: cssVar('--ink'),
          primaryBorderColor: cssVar('--rule-strong'),
          secondaryColor: cssVar('--accent-soft'),
          secondaryTextColor: cssVar('--ink'),
          secondaryBorderColor: cssVar('--accent-line'),
          tertiaryColor: cssVar('--paper'),
          tertiaryTextColor: cssVar('--ink'),
          tertiaryBorderColor: cssVar('--rule'),
          lineColor: cssVar('--ink-3'),
          textColor: cssVar('--ink'),
          mainBkg: cssVar('--shelf'),
          nodeBorder: cssVar('--rule-strong'),
          clusterBkg: dark ? 'rgba(159,179,255,0.05)' : 'rgba(46,71,166,0.035)',
          clusterBorder: cssVar('--accent-line'),
          titleColor: cssVar('--accent'),
          edgeLabelBackground: cssVar('--paper')
        }
      };
    }
    function render() {
      ready = ready || loadScript(PAGE.mermaid).then(function () { return window.mermaid; });
      return ready.then(function (mermaid) {
        if (!mermaid) throw new Error('mermaid missing');
        mermaid.initialize(config());
        return figs.reduce(function (p, fig) {
          return p.then(function () {
            var pre = $('pre.mermaid', fig) || fig.querySelector('.mermaid');
            // Mermaid 11 no longer reads "\n" inside labels as a line break.
            var src = pre.fauxSource.replace(/\\n/g, '<br/>');
            var id = 'faux-diagram-' + (++counter);
            return mermaid.render(id, src).then(function (out) {
              var holder = document.createElement('div');
              holder.className = 'diagram-svg';
              holder.innerHTML = out.svg;
              var svg = holder.querySelector('svg');
              if (svg) {
                svg.setAttribute('role', 'img');
                svg.setAttribute('aria-label', '流程图');
                svg.removeAttribute('height');
                // Keep the drawing at its natural size; the figure scrolls if it is wider.
                var vb = (svg.getAttribute('viewBox') || '').split(/[\s,]+/);
                var natural = parseFloat(vb[2]);
                if (natural > 0) {
                  svg.style.maxWidth = 'none';
                  svg.style.width = Math.round(natural) + 'px';
                }
              }
              var old = $('.diagram-svg', fig);
              if (old) old.remove();
              fig.appendChild(holder);
              fig.classList.remove('is-loading', 'is-failed');
              fig.classList.add('is-ready');
              if (fig.scrollWidth > fig.clientWidth + 1) {
                fig.setAttribute('tabindex', '0');
                fig.setAttribute('role', 'region');
                fig.setAttribute('aria-label', '流程图（可横向滚动）');
                fig.classList.add('overflows');
              }
            }).catch(function (err) {
              fig.classList.remove('is-loading');
              fig.classList.add('is-failed');
              console.warn('Diagram failed to render', err);
              var stray = document.getElementById('d' + id);
              if (stray) stray.remove();
            });
          });
        }, Promise.resolve());
      }).catch(function () {
        figs.forEach(function (fig) { fig.classList.remove('is-loading'); fig.classList.add('is-failed'); });
      });
    }
    render();
    themeListeners.push(render);
  })();

  /* -------------------------------------------------------------- outline */

  (function () {
    var links = $$('.outline a[data-target], .outline-inline a[data-target]');
    var railLinks = $$('.outline a[data-target]');
    if (!links.length) return;
    var heads = railLinks.map(function (a) { return document.getElementById(a.getAttribute('data-target')); })
      .filter(Boolean);
    var inline = $('.outline-inline');
    if (inline) {
      $$('a', inline).forEach(function (a) { a.addEventListener('click', function () { inline.open = false; }); });
    }
    if (!heads.length) return;
    var active = null;
    var ticking = false;
    function update() {
      ticking = false;
      var line = parseFloat(getComputedStyle(doc).getPropertyValue('--topbar-h')) * 16 || 56;
      line += 32;
      var pick = heads[0];
      for (var i = 0; i < heads.length; i++) {
        if (heads[i].getBoundingClientRect().top <= line) pick = heads[i];
        else break;
      }
      var atBottom = window.innerHeight + window.scrollY >= doc.scrollHeight - 4;
      if (atBottom && heads[heads.length - 1].getBoundingClientRect().top < window.innerHeight) {
        pick = heads[heads.length - 1];
      }
      if (window.scrollY < 8) pick = null;
      if (pick === active) return;
      active = pick;
      railLinks.forEach(function (a) {
        var on = pick && a.getAttribute('data-target') === pick.id;
        a.classList.toggle('is-active', !!on);
        if (on) a.setAttribute('aria-current', 'location');
        else a.removeAttribute('aria-current');
      });
    }
    window.addEventListener('scroll', function () {
      if (!ticking) { ticking = true; requestAnimationFrame(update); }
    }, { passive: true });
    window.addEventListener('hashchange', update);
    update();
  })();

  /* --------------------------------------------------- keyboard: prev/next */

  document.addEventListener('keydown', function (e) {
    if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    if (isTyping() || doc.classList.contains('nav-open')) return;
    var dlg = $('#search');
    if (dlg && dlg.open) return;
    var a = document.activeElement;
    if (a && a !== body && a.closest && a.closest('pre, .table-wrap, .diagram, .sidebar')) return;
    var link = $(e.key === 'ArrowLeft' ? '.pager-prev' : '.pager-next');
    if (link) { e.preventDefault(); window.location.href = link.href; }
  });

  /* --------------------------------------------------------------- search */

  (function () {
    var dlg = $('#search');
    var trigger = $('#search-open');
    if (!dlg || !trigger || !PAGE.searchIndex) return;
    var input = $('#search-input');
    var list = $('#search-results');
    var status = $('#search-status');
    var closeBtn = $('#search-close');
    var records = null;
    var loading = null;
    var results = [];
    var activeIndex = -1;
    var lastQuery = '';

    var isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
    var key = $('.search-trigger-key', trigger);
    if (key) key.textContent = isMac ? '⌘K' : 'Ctrl K';

    function fold(s) {
      // Case-fold and turn full-width ASCII into half-width, keeping string length.
      return String(s).toLowerCase().replace(/[！-～]/g, function (c) {
        return String.fromCharCode(c.charCodeAt(0) - 0xFEE0);
      }).replace(/　/g, ' ');
    }

    function loadIndex() {
      if (loading) return loading;
      window.search = window.search || {};
      setStatus('正在载入搜索索引…');
      loading = loadScript(PAGE.searchIndex).then(function () {
        var s = window.search || {};
        var docs = s.index && s.index.documentStore && s.index.documentStore.docs;
        var urls = s.doc_urls || [];
        if (!docs) throw new Error('index missing');
        records = urls.map(function (url, i) {
          var d = docs[String(i)] || docs[i] || {};
          var crumbs = (d.breadcrumbs || '').split(' » ');
          var page = FauxNav.pageByHtml(url);
          return {
            url: url,
            title: d.title || crumbs[crumbs.length - 1] || '',
            body: d.body || '',
            pageTitle: crumbs[0] || '',
            crumbs: crumbs,
            part: page && page.group && page.group.title ? page.group.title : '',
            order: i,
            isTop: i === 0 || url.split('#')[0] !== String(urls[i - 1]).split('#')[0],
            fTitle: fold(d.title || ''),
            fBody: fold(d.body || ''),
            fCrumbs: fold(d.breadcrumbs || '')
          };
        });
        return records;
      }).catch(function (err) {
        loading = null;
        setStatus('搜索索引载入失败。请确认 searchindex 文件和页面在一起，然后重试。');
        throw err;
      });
      return loading;
    }

    function setStatus(text) { status.textContent = text; }

    var CJK = /[㐀-鿿豈-﫿]/;
    function terms(q) {
      var seen = {};
      return fold(q).split(/\s+/).filter(function (t) {
        if (!t || seen[t]) return false;
        seen[t] = true;
        return true;
      });
    }
    function count(hay, needle, cap) {
      var n = 0, i = hay.indexOf(needle);
      while (i >= 0 && n < cap) { n++; i = hay.indexOf(needle, i + needle.length); }
      return n;
    }
    function wordRe(t) {
      return new RegExp('(^|[^a-z0-9_])' + t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '($|[^a-z0-9_])');
    }

    function search(q) {
      var ts = terms(q);
      if (!ts.length) return { list: [], fuzzy: false };
      var out = [];
      records.forEach(function (r) {
        var score = 0;
        for (var i = 0; i < ts.length; i++) {
          var t = ts[i];
          var inTitle = r.fTitle.indexOf(t) >= 0;
          var inCrumbs = r.fCrumbs.indexOf(t) >= 0;
          var n = count(r.fBody, t, 12);
          if (!inTitle && !inCrumbs && !n) return;
          if (inTitle) score += 14 + (r.fTitle === t ? 10 : 0) + (r.isTop ? 12 : 0);
          if (inCrumbs && !inTitle) score += 4;
          if (n) score += 3 + Math.min(n, 8) * 1.2;
          if (/^[a-z0-9_]+$/.test(t)) {
            var re = wordRe(t);
            if (inTitle && re.test(r.fTitle)) score += 8;
            if (n && re.test(r.fBody)) score += 3;
          }
        }
        out.push({ r: r, score: score });
      });
      var fuzzy = false;
      if (!out.length && CJK.test(q)) {
        // Fall back to character bigrams so "补丁顺序" still finds "补丁的顺序".
        var grams = [];
        ts.forEach(function (t) {
          if (t.length < 2) { grams.push(t); return; }
          for (var i = 0; i < t.length - 1; i++) grams.push(t.substr(i, 2));
        });
        records.forEach(function (r) {
          var hit = 0, score = 0;
          grams.forEach(function (g) {
            var inT = r.fTitle.indexOf(g) >= 0;
            var n = count(r.fBody, g, 6);
            if (inT || n) { hit++; score += (inT ? 6 : 0) + Math.min(n, 6); }
          });
          if (hit / grams.length >= 0.6) out.push({ r: r, score: score * hit / grams.length });
        });
        fuzzy = out.length > 0;
      }
      out.sort(function (a, b) { return b.score - a.score || a.r.order - b.r.order; });
      return { list: out.slice(0, 40), fuzzy: fuzzy, terms: ts };
    }

    function escapeHtml(s) {
      return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
    }
    function highlight(text, ts) {
      var f = fold(text);
      var marks = [];
      ts.forEach(function (t) {
        var i = f.indexOf(t);
        while (i >= 0) { marks.push([i, i + t.length]); i = f.indexOf(t, i + t.length); }
      });
      if (!marks.length) return escapeHtml(text);
      marks.sort(function (a, b) { return a[0] - b[0]; });
      var merged = [];
      marks.forEach(function (m) {
        var last = merged[merged.length - 1];
        if (last && m[0] <= last[1]) last[1] = Math.max(last[1], m[1]);
        else merged.push(m.slice());
      });
      var html = '', at = 0;
      merged.forEach(function (m) {
        html += escapeHtml(text.slice(at, m[0])) + '<mark>' + escapeHtml(text.slice(m[0], m[1])) + '</mark>';
        at = m[1];
      });
      return html + escapeHtml(text.slice(at));
    }
    function teaser(r, ts) {
      var body = r.body;
      var pos = -1, len = 0;
      ts.forEach(function (t) {
        var i = r.fBody.indexOf(t);
        if (i >= 0 && (pos < 0 || i < pos)) { pos = i; len = t.length; }
      });
      var start, end;
      if (pos < 0) { start = 0; end = Math.min(body.length, 90); }
      else {
        start = Math.max(0, pos - 28);
        // Prefer to start at a sentence boundary close before the match.
        var cut = body.slice(start, pos).search(/[。；！？.;!?][^。；！？.;!?]*$/);
        if (cut >= 0 && start > 0) start += cut + 1;
        end = Math.min(body.length, pos + len + 80);
      }
      var text = body.slice(start, end).trim();
      return (start > 0 ? '…' : '') + highlight(text, ts) + (end < body.length ? '…' : '');
    }

    function render(q) {
      if (!records) return;
      var res = search(q);
      results = res.list;
      activeIndex = results.length ? 0 : -1;
      if (!q.trim()) {
        list.innerHTML = '';
        setStatus('在全部页面的标题、正文和代码中查找。中文可直接输入词语，多个关键词用空格分开。');
        input.setAttribute('aria-expanded', 'false');
        input.removeAttribute('aria-activedescendant');
        return;
      }
      if (!results.length) {
        list.innerHTML = '';
        setStatus('没有找到包含“' + q.trim() + '”的内容。可以换一个说法，或减少关键词。');
        input.setAttribute('aria-expanded', 'false');
        input.removeAttribute('aria-activedescendant');
        return;
      }
      var ts = res.terms || terms(q);
      var hlParam = encodeURIComponent(q.trim());
      list.innerHTML = results.map(function (x, i) {
        var r = x.r;
        var url = r.url;
        var hash = url.indexOf('#');
        var target = PAGE.root + (hash >= 0 ? url.slice(0, hash) + '?hl=' + hlParam + url.slice(hash) : url + '?hl=' + hlParam);
        var where = [];
        if (r.part) where.push(r.part);
        if (r.pageTitle && r.pageTitle !== r.title) where.push(r.pageTitle);
        if (r.crumbs.length > 2) where = where.concat(r.crumbs.slice(1, -1));
        return '<li role="option" id="sr-' + i + '" aria-selected="' + (i === activeIndex) + '">' +
          '<a href="' + escapeHtml(target) + '" tabindex="-1">' +
          (where.length ? '<span class="sr-where">' + where.map(escapeHtml).join('<span class="sep" aria-hidden="true"> / </span>') + '</span>' : '') +
          '<span class="sr-title">' + highlight(r.title, ts) + '</span>' +
          '<span class="sr-teaser">' + teaser(r, ts) + '</span></a></li>';
      }).join('');
      setStatus((res.fuzzy ? '没有完全匹配的结果，下面是相近的 ' : '找到 ') + results.length + (results.length >= 40 ? '+ ' : ' ') + '个结果');
      input.setAttribute('aria-expanded', 'true');
      setActive(0);
    }

    function setActive(i) {
      var items = $$('li[role="option"]', list);
      if (!items.length) return;
      activeIndex = (i + items.length) % items.length;
      items.forEach(function (li, k) { li.setAttribute('aria-selected', k === activeIndex); });
      var li = items[activeIndex];
      input.setAttribute('aria-activedescendant', li.id);
      var lr = li.getBoundingClientRect(), cr = list.getBoundingClientRect();
      if (lr.top < cr.top) list.scrollTop -= cr.top - lr.top + 4;
      else if (lr.bottom > cr.bottom) list.scrollTop += lr.bottom - cr.bottom + 4;
    }

    function open() {
      if (dlg.open) { input.focus(); input.select(); return; }
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', '');
      body.classList.add('search-open');
      var saved = null;
      try { saved = sessionStorage.getItem('faux-search-q'); } catch (e) {}
      if (saved && !input.value) input.value = saved;
      input.focus();
      input.select();
      loadIndex().then(function () { render(input.value); }).catch(function () {});
    }
    function close() {
      if (typeof dlg.close === 'function' && dlg.open) dlg.close();
      else dlg.removeAttribute('open');
    }
    dlg.addEventListener('close', function () {
      body.classList.remove('search-open');
      trigger.focus();
    });

    trigger.addEventListener('click', open);
    trigger.addEventListener('pointerenter', function () { loadIndex().catch(function () {}); }, { once: true });
    closeBtn.addEventListener('click', close);
    dlg.addEventListener('click', function (e) {
      if (e.target === dlg) close();
    });
    list.addEventListener('click', function (e) {
      var a = e.target.closest('a');
      if (!a) return;
      var url = new URL(a.href, location.href);
      if (url.pathname === location.pathname) {
        // Same page: just jump.
        close();
      }
    });

    var debounce = null;
    input.addEventListener('input', function () {
      clearTimeout(debounce);
      var q = input.value;
      try { sessionStorage.setItem('faux-search-q', q); } catch (e) {}
      debounce = setTimeout(function () {
        if (q === lastQuery) return;
        lastQuery = q;
        if (records) render(q);
        else loadIndex().then(function () { render(input.value); }).catch(function () {});
      }, 60);
    });
    input.addEventListener('keydown', function (e) {
      if (e.isComposing || e.keyCode === 229) return; // IME composition (pinyin input)
      if (e.key === 'Escape') { e.preventDefault(); close(); }
      else if (e.key === 'ArrowDown') { e.preventDefault(); setActive(activeIndex + 1); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); setActive(activeIndex - 1); }
      else if (e.key === 'Enter') {
        var li = $$('li[role="option"]', list)[activeIndex];
        var a = li && $('a', li);
        if (a) { e.preventDefault(); a.click(); }
      }
    });

    document.addEventListener('keydown', function (e) {
      if (e.defaultPrevented) return;
      var k = e.key;
      if ((e.metaKey || e.ctrlKey) && !e.altKey && (k === 'k' || k === 'K')) {
        e.preventDefault();
        if (dlg.open) close(); else open();
        return;
      }
      if (dlg.open || isTyping() || e.metaKey || e.ctrlKey || e.altKey) return;
      if (k === '/' || k === 's' || k === 'S') {
        e.preventDefault();
        open();
      }
    });
  })();

  /* Highlight the search terms on the page we arrived at (CSS Custom Highlight API). */
  (function () {
    var q = null;
    try { q = new URLSearchParams(location.search).get('hl'); } catch (e) {}
    if (!q || !window.CSS || !CSS.highlights || typeof Highlight === 'undefined') return;
    var prose = $('#prose');
    if (!prose) return;
    var ts = q.toLowerCase().split(/\s+/).filter(Boolean);
    if (!ts.length) return;
    var ranges = [];
    var walker = document.createTreeWalker(prose, NodeFilter.SHOW_TEXT, null);
    var node;
    while ((node = walker.nextNode()) && ranges.length < 400) {
      var text = node.nodeValue.toLowerCase();
      ts.forEach(function (t) {
        var i = text.indexOf(t);
        while (i >= 0) {
          var r = new Range();
          r.setStart(node, i);
          r.setEnd(node, i + t.length);
          ranges.push(r);
          i = text.indexOf(t, i + t.length);
        }
      });
    }
    if (!ranges.length) return;
    var hl = new Highlight();
    ranges.forEach(function (r) { hl.add(r); });
    CSS.highlights.set('faux-search', hl);
    var clear = function () {
      CSS.highlights.delete('faux-search');
      document.removeEventListener('keydown', onKey);
      try {
        var url = new URL(location.href);
        url.searchParams.delete('hl');
        history.replaceState(history.state, '', url.href);
      } catch (e) {}
    };
    var onKey = function (e) { if (e.key === 'Escape') clear(); };
    document.addEventListener('keydown', onKey);
    setTimeout(function () {
      document.addEventListener('click', clear, { once: true });
    }, 0);
  })();

  /* After an in-page anchor jump, move focus to the target heading for screen readers. */
  window.addEventListener('hashchange', function () {
    var id = decodeURIComponent(location.hash.slice(1));
    var el = id && document.getElementById(id);
    if (el && /^H[1-6]$/.test(el.tagName)) {
      el.setAttribute('tabindex', '-1');
      el.focus({ preventScroll: true });
    }
  });

  if (reduceMotion) doc.classList.add('reduce-motion');
})();
