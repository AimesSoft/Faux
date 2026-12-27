/*
 * Faux docs — navigation model and render-before-paint helpers.
 *
 * mdBook renders this file once per build (as toc-<hash>.js) from SUMMARY.md,
 * so nothing here knows the page list in advance. Each page calls the
 * FauxNav.* functions from small inline scripts while it is being parsed, which
 * puts the sidebar, breadcrumbs, highlighted code and the outline in place before
 * first paint. Interactive behaviour lives in book.js.
 */
(function () {
  'use strict';

  var RAW = [
    { name: "首页", path: "introduction.md", section: "" },
    { part: "入门" },
    { name: "第一个补丁", path: "quick-start.md", section: "1." },
    { name: "系统概览", path: "overview.md", section: "2." },
    { name: "当前状态", path: "status.md", section: "3." },
    { name: "从可扩展到可演化", path: "evolution.md", section: "4." },
    { part: "语言导览" },
    { name: "值与变量", path: "tour/values-and-variables.md", section: "5." },
    { name: "内建类型", path: "tour/built-in-types.md", section: "6." },
    { name: "函数与传递方式", path: "tour/functions.md", section: "7." },
    { name: "控制流", path: "tour/control-flow.md", section: "8." },
    { name: "结构与枚举", path: "tour/structs-and-enums.md", section: "9." },
    { name: "位置与别名", path: "tour/places.md", section: "10." },
    { name: "集合", path: "tour/collections.md", section: "11." },
    { name: "模块与域", path: "tour/modules.md", section: "12." },
    { name: "泛型与接口", path: "tour/generics.md", section: "13." },
    { name: "模块状态", path: "tour/module-state.md", section: "14." },
    { name: "类型下标与声明形式", path: "tour/type-index-and-forms.md", section: "15." },
    { name: "故障与可选值", path: "tour/faults.md", section: "16." },
    { name: "用标准库写小程序", path: "tour/using-std.md", section: "17." },
    { part: "写游戏" },
    { name: "游戏框架、实体与组件", path: "game/world-and-entities.md", section: "18." },
    { name: "查询", path: "game/queries.md", section: "19." },
    { name: "系统与阶段", path: "game/systems-and-phases.md", section: "20." },
    { name: "事件与持久动作", path: "game/events.md", section: "21." },
    { name: "任务与挂起", path: "game/tasks.md", section: "22." },
    { name: "数据阶段", path: "game/data-stages.md", section: "23." },
    { name: "模拟域与表现域", path: "game/sim-and-view.md", section: "24." },
    { name: "外部声明与外壳", path: "game/extern-and-shell.md", section: "25." },
    { name: "一帧怎样运行", path: "game/running.md", section: "26." },
    { name: "不开窗口测试游戏", path: "game/testing.md", section: "27." },
    { part: "写模组" },
    { name: "第一个模组：纯内容包", path: "mods/first-mod.md", section: "28." },
    { name: "补丁基础", path: "mods/patches.md", section: "29." },
    { name: "选择器与宿主变量", path: "mods/selectors.md", section: "30." },
    { name: "扩展结构与枚举", path: "mods/extending-types.md", section: "31." },
    { name: "可交换的数值修改", path: "mods/adjustments.md", section: "32." },
    { name: "顺序与冲突", path: "mods/ordering-and-conflicts.md", section: "33." },
    { name: "注入挂起", path: "mods/suspending.md", section: "34." },
    { name: "表现域模组", path: "mods/view-mods.md", section: "35." },
    { name: "故障与卸载迁移", path: "mods/failure-and-uninstall.md", section: "36." },
    { name: "权限边界", path: "mods/permissions.md", section: "37." },
    { part: "完整示例" },
    { name: "运行《潮庭》", path: "game/playing-tidegarden.md", section: "38." },
    { part: "参考" },
    { name: "标准库", path: "reference/std.md", section: "39." },
    { name: "编译器 fauxc", path: "reference/compiler.md", section: "40." },
    { part: "附录" },
    { name: "术语表", path: "glossary.md", section: "41." },
    { name: "常见问题", path: "faq.md", section: "42." },
    { name: "设计背景", path: "design-background.md", section: "43." },
    { name: "正确性验证", path: "verification.md", section: "44." },

  ];

  /* ---------- helpers ---------- */

  var ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", '#x27': "'", '#x60': '`', '#x3D': '=', '#39': "'" };
  function decode(s) {
    return String(s || '').replace(/&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);/g, function (m, e) {
      if (ENTITIES[e] !== undefined) return ENTITIES[e];
      if (e[0] === '#') {
        var code = e[1] === 'x' || e[1] === 'X' ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
        return isNaN(code) ? m : String.fromCodePoint(code);
      }
      return m;
    });
  }
  function esc(s) {
    return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }
  function toHtml(p) { return p ? p.replace(/\.md$/i, '.html').replace(/\\/g, '/') : ''; }
  function encodePath(p) { return p.split('/').map(encodeURIComponent).join('/'); }

  var PAGE = window.FAUX_PAGE || { path: '', root: '' };
  var ROOT = PAGE.root || '';

  /* ---------- model ---------- */

  var groups = [];   // { id, title, pages: [] }
  var pages = [];    // { title, path, html, depth, group, index }
  var current = null;

  (function build() {
    var group = { id: 'part-0', title: null, pages: [] };
    groups.push(group);
    var partCount = 0;
    RAW.forEach(function (item) {
      if (item.part !== undefined) {
        partCount++;
        group = { id: 'part-' + partCount, title: decode(item.part), pages: [] };
        groups.push(group);
        return;
      }
      var section = item.section || '';
      var depth = section ? Math.max(1, (section.match(/\./g) || []).length) : 1;
      var page = {
        title: decode(item.name),
        path: decode(item.path),
        html: toHtml(decode(item.path)),
        depth: depth,
        group: group,
        index: pages.length
      };
      group.pages.push(page);
      pages.push(page);
    });
    groups = groups.filter(function (g) { return g.pages.length || g.title; });

    var path = PAGE.path;
    if (PAGE.isIndex) {
      current = pages.filter(function (p) { return p.path; })[0] || null;
    } else {
      for (var i = 0; i < pages.length; i++) {
        if (pages[i].path === path) { current = pages[i]; break; }
      }
    }
  })();

  var home = pages.filter(function (p) { return p.path; })[0] || null;

  function href(page) { return ROOT + encodePath(page.html); }
  function homeHref() { return ROOT + (home ? encodePath(home.html) : 'index.html'); }
  function pageByHtml(html) {
    html = decodeURIComponent(String(html || '').split('#')[0].split('?')[0]);
    for (var i = 0; i < pages.length; i++) if (pages[i].html === html) return pages[i];
    return null;
  }

  /* ---------- sidebar ---------- */

  function openGroups() {
    try { return JSON.parse(localStorage.getItem('faux-nav-open') || '[]'); } catch (e) { return []; }
  }

  function renderSidebar(el) {
    var open = openGroups();
    var html = '';
    groups.forEach(function (g, gi) {
      var items = g.pages.map(function (p) {
        var isCur = p === current;
        var cls = 'nav-link depth-' + Math.min(p.depth, 4) + (isCur ? ' is-current' : '');
        if (!p.path) {
          return '<li><span class="' + cls + ' is-draft" aria-disabled="true">' + esc(p.title) + '</span></li>';
        }
        return '<li><a class="' + cls + '" href="' + esc(href(p)) + '"' +
          (isCur ? ' aria-current="page"' : '') + '>' + esc(p.title) + '</a></li>';
      }).join('');
      if (!g.title) {
        html += '<ul class="nav-list nav-loose">' + items + '</ul>';
        return;
      }
      var hasCur = current && current.group === g;
      var isOpen = hasCur || open.indexOf(g.title) >= 0;
      var listId = 'nav-' + g.id;
      html += '<div class="nav-group' + (isOpen ? ' is-open' : '') + (hasCur ? ' has-current' : '') +
        '" data-group="' + esc(g.title) + '">' +
        '<button type="button" class="nav-group-btn" aria-expanded="' + isOpen + '" aria-controls="' + listId + '">' +
        '<span class="nav-group-title">' + esc(g.title) + '</span>' +
        '<span class="nav-group-count" aria-hidden="true">' + g.pages.length + '</span>' +
        '<svg class="chev" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 4l4 4-4 4"/></svg>' +
        '</button>' +
        '<ul class="nav-list" id="' + listId + '"' + (isOpen ? '' : ' hidden') + '>' + items + '</ul>' +
        '</div>';
    });
    el.innerHTML = html;
  }

  /* ---------- breadcrumbs ---------- */

  function renderCrumbs(el) {
    if (!current || current === home || PAGE.is404) { el.remove(); return; }
    var g = current.group;
    var parts = '<li><a href="' + esc(homeHref()) + '">' + esc(home ? home.title : '首页') + '</a></li>';
    if (g.title) {
      parts += '<li><a href="' + esc(homeHref()) + '#' + g.id + '">' + esc(g.title) + '</a></li>';
    }
    var pos = '';
    var list = g.pages;
    var at = list.indexOf(current);
    if (g.title && list.length > 1 && at >= 0) {
      var ticks = list.map(function (p, i) {
        return '<i' + (i === at ? ' class="on"' : '') + '></i>';
      }).join('');
      pos = '<p class="crumbs-pos"><span class="ticks" aria-hidden="true">' + ticks + '</span>' +
        '<span class="sr-only">本部分</span>第 ' + (at + 1) + ' 篇，共 ' + list.length + ' 篇</p>';
    }
    el.outerHTML = '<nav class="crumbs" aria-label="当前位置"><ol>' + parts + '</ol>' + pos + '</nav>';
  }

  /* ---------- content enhancement ---------- */

  var COPY_ICON = '<svg class="i-copy" viewBox="0 0 20 20" aria-hidden="true"><rect x="7" y="7" width="9.5" height="9.5" rx="1.6"/><path d="M13 7V4.9c0-.8-.6-1.4-1.4-1.4H4.9c-.8 0-1.4.6-1.4 1.4v6.7c0 .8.6 1.4 1.4 1.4H7"/></svg>' +
    '<svg class="i-check" viewBox="0 0 20 20" aria-hidden="true"><path d="M4.5 10.5l3.5 3.5 7.5-8"/></svg>';
  var WRAP_ICON = '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3.5 5.5h13M3.5 10h10.5a2.5 2.5 0 0 1 0 5H10M11.8 13.2 10 15l1.8 1.8M3.5 14.5h3.5"/></svg>';
  var ADMONITION = { note: '注意', tip: '提示', important: '重要', warning: '警告', caution: '小心' };

  function langOf(code) {
    var m = /(?:^|\s)language-([\w+#-]+)/.exec(code.className || '');
    return m ? m[1].toLowerCase() : '';
  }

  function enhanceCode(prose) {
    var blocks = prose.querySelectorAll('pre > code');
    for (var i = 0; i < blocks.length; i++) {
      var code = blocks[i];
      var pre = code.parentNode;
      if (pre.classList.contains('mermaid') || pre.parentNode.classList.contains('code-block')) continue;
      var lang = langOf(code);
      var src = window.FauxHighlight ? window.FauxHighlight.trimSource(code.textContent) : code.textContent;
      if (lang === 'fx' || lang === 'faux') {
        code.innerHTML = window.FauxHighlight.highlight(src);
        code.classList.add('fx', 'lines');
      } else if (!lang || lang === 'text' || lang === 'txt' || lang === 'plain' || lang === 'plaintext' || lang === 'console' || lang === 'output') {
        code.innerHTML = window.FauxHighlight.plain(src);
        code.classList.add('lines');
      } else {
        code.setAttribute('data-hl', 'pending');
      }
      var wrap = document.createElement('div');
      wrap.className = 'code-block';
      if (lang) wrap.setAttribute('data-lang', lang);
      pre.parentNode.insertBefore(wrap, pre);
      wrap.appendChild(pre);
      pre.fauxSource = src;
      var tools = document.createElement('div');
      tools.className = 'code-tools';
      tools.innerHTML =
        '<button type="button" class="code-btn code-wrap" aria-pressed="false" hidden title="自动换行">' + WRAP_ICON + '<span class="sr-only">自动换行</span></button>' +
        '<button type="button" class="code-btn code-copy" title="复制代码">' + COPY_ICON + '<span class="code-btn-label">复制</span></button>';
      wrap.appendChild(tools);
    }
  }

  function enhanceDiagrams(prose) {
    var diagrams = prose.querySelectorAll('pre.mermaid');
    for (var i = 0; i < diagrams.length; i++) {
      var pre = diagrams[i];
      pre.fauxSource = pre.textContent;
      var fig = document.createElement('figure');
      fig.className = 'diagram is-loading';
      pre.parentNode.insertBefore(fig, pre);
      fig.appendChild(pre);
    }
  }

  function enhanceTables(prose) {
    var tables = prose.querySelectorAll('table');
    for (var i = 0; i < tables.length; i++) {
      var t = tables[i];
      if (t.parentNode.classList.contains('table-wrap')) continue;
      var w = document.createElement('div');
      w.className = 'table-wrap';
      t.parentNode.insertBefore(w, t);
      w.appendChild(t);
      var cols = t.rows[0] ? t.rows[0].cells.length : 0;
      t.classList.add('cols-' + Math.min(cols, 6));
    }
  }

  function enhanceCallouts(prose) {
    var titles = prose.querySelectorAll('.blockquote-tag-title');
    for (var i = 0; i < titles.length; i++) {
      var box = titles[i].closest('.blockquote-tag');
      var kind = box && /blockquote-tag-(\w+)/.exec(box.className);
      if (!kind || !ADMONITION[kind[1]]) continue;
      var svg = titles[i].querySelector('svg');
      titles[i].textContent = '';
      if (svg) titles[i].appendChild(svg);
      titles[i].appendChild(document.createTextNode(ADMONITION[kind[1]]));
    }
  }

  /* Resolve a relative href against the current page; report whether it leaves the book. */
  function resolve(hrefValue) {
    var base = (PAGE.isIndex ? '' : PAGE.path).split('/');
    base.pop();
    var path = hrefValue.split('#')[0].split('?')[0];
    var segs = base.concat(path.split('/'));
    var out = [];
    var outside = false;
    for (var i = 0; i < segs.length; i++) {
      var s = segs[i];
      if (s === '' || s === '.') continue;
      if (s === '..') { if (out.length) out.pop(); else outside = true; continue; }
      out.push(s);
    }
    return { outside: outside, path: out.join('/') };
  }

  function enhanceLinks(prose) {
    var links = prose.querySelectorAll('a[href]');
    for (var i = 0; i < links.length; i++) {
      var a = links[i];
      var h = a.getAttribute('href');
      if (!h || h[0] === '#' || a.classList.contains('header')) continue;
      if (/^[a-z][a-z0-9+.-]*:/i.test(h) || h.slice(0, 2) === '//') {
        if (/^https?:/i.test(h)) { a.classList.add('ext'); a.setAttribute('rel', 'noopener'); }
        continue;
      }
      var r = resolve(h);
      if (r.outside) {
        // A file elsewhere in the repository (not part of the book). mdBook turned
        // its .md into .html; point back at the source file and say what it is.
        var src = h.replace(/\.html(?=$|[#?])/, '.md');
        a.setAttribute('href', src);
        a.classList.add('repo-file');
        a.title = '仓库中的文件（不在本文档内）：' + decodeURIComponent(r.path.replace(/\.html$/, '.md'));
        continue;
      }
      if (/\.html$/.test(r.path) && pages.length && !pageByHtml(decodeURIComponent(r.path))) {
        a.classList.add('missing');
        a.title = '这个页面目前不在文档目录中';
      }
    }
  }

  function headingHtml(h) {
    var src = h.querySelector('a.header') || h;
    var clone = src.cloneNode(true);
    var junk = clone.querySelectorAll('a, .heading-anchor');
    for (var i = 0; i < junk.length; i++) {
      if (junk[i].classList.contains('heading-anchor')) junk[i].remove();
      else junk[i].replaceWith.apply(junk[i], Array.prototype.slice.call(junk[i].childNodes));
    }
    return clone.innerHTML;
  }

  function enhanceHeadings(prose) {
    var hs = prose.querySelectorAll('h2[id], h3[id], h4[id]');
    for (var i = 0; i < hs.length; i++) {
      var h = hs[i];
      var a = h.querySelector('a.header');
      if (!a) continue;
      var mark = document.createElement('span');
      mark.className = 'heading-anchor';
      mark.setAttribute('aria-hidden', 'true');
      mark.textContent = '#';
      a.appendChild(mark);
    }
  }

  var outlineItems = '';

  function buildOutline(prose) {
    var hs = Array.prototype.slice.call(prose.querySelectorAll('h2[id], h3[id]'))
      .filter(function (h) { return !h.closest('.home-index'); });
    if (hs.length < 2 || document.body.classList.contains('is-home')) {
      document.body.classList.add('no-rail');
      return;
    }
    outlineItems = hs.map(function (h) {
      return '<li class="lvl-' + h.tagName.charAt(1) + '"><a href="#' + esc(encodeURIComponent(h.id)) +
        '" data-target="' + esc(h.id) + '">' + headingHtml(h) + '</a></li>';
    }).join('');
    // A compact copy for widths where the rail is hidden.
    var h1 = prose.querySelector('h1');
    var det = document.createElement('details');
    det.className = 'outline-inline';
    det.innerHTML = '<summary>本页内容 <span class="outline-count">' + hs.length + ' 节</span></summary><ol>' + outlineItems + '</ol>';
    var after = h1;
    if (h1 && h1.nextElementSibling && h1.nextElementSibling.tagName === 'P') after = h1.nextElementSibling;
    if (after) after.insertAdjacentElement('afterend', det);
    else prose.insertBefore(det, prose.firstChild);
  }

  function renderRail(rail) {
    if (!rail) return;
    if (!outlineItems) { rail.remove(); return; }
    rail.innerHTML = '<nav class="outline" aria-labelledby="outline-title"><p class="outline-title" id="outline-title">本页内容</p><ol>' + outlineItems + '</ol></nav>';
  }

  function buildHome(prose) {
    if (!document.body.classList.contains('is-home')) return;
    var h1 = prose.querySelector('h1');
    // Hero: the title and the paragraphs that introduce it.
    if (h1) {
      var hero = document.createElement('header');
      hero.className = 'home-hero';
      var mark = document.querySelector('.topbar .wordmark');
      if (mark) {
        var big = mark.cloneNode(true);
        big.setAttribute('class', 'wordmark wordmark-hero');
        var holder = document.createElement('div');
        holder.className = 'home-mark';
        holder.setAttribute('aria-hidden', 'true');
        holder.appendChild(big);
        hero.appendChild(holder);
      }
      prose.insertBefore(hero, h1);
      var node = h1;
      var first = true;
      while (node && !/^H[2-6]$/.test(node.tagName) && !(node.tagName === 'HR')) {
        var next = node.nextElementSibling;
        if (node.tagName === 'P' && first) { node.classList.add('lede'); first = false; }
        hero.appendChild(node);
        node = next;
      }
    }
    // Section index built from SUMMARY.md.
    var parts = groups.filter(function (g) { return g.title && g.pages.length; });
    if (!parts.length) return;
    var html = '<h2 class="sr-only" id="home-index-title">全部内容</h2><div class="hi-grid">';
    parts.forEach(function (g) {
      html += '<section class="hi-part" id="' + g.id + '" aria-labelledby="' + g.id + '-t">' +
        '<h3 class="hi-title" id="' + g.id + '-t">' + esc(g.title) + '<span class="hi-count">' + g.pages.length + ' 篇</span></h3><ol class="hi-list">';
      g.pages.forEach(function (p) {
        html += '<li class="depth-' + Math.min(p.depth, 3) + '">' + (p.path
          ? '<a href="' + esc(href(p)) + '">' + esc(p.title) + '</a>'
          : '<span class="is-draft">' + esc(p.title) + '</span>') + '</li>';
      });
      html += '</ol></section>';
    });
    html += '</div>';
    var idx = document.createElement('section');
    idx.className = 'home-index';
    idx.setAttribute('aria-labelledby', 'home-index-title');
    idx.innerHTML = html;
    var heroEl = prose.querySelector('.home-hero');
    if (heroEl) heroEl.insertAdjacentElement('afterend', idx);
    else prose.insertBefore(idx, prose.firstChild);
  }

  function enhance(prose) {
    if (!prose) return;
    try { enhanceCode(prose); } catch (e) { console.error(e); }
    try { enhanceDiagrams(prose); } catch (e) { console.error(e); }
    try { enhanceTables(prose); } catch (e) { console.error(e); }
    try { enhanceCallouts(prose); } catch (e) { console.error(e); }
    try { enhanceLinks(prose); } catch (e) { console.error(e); }
    try { enhanceHeadings(prose); } catch (e) { console.error(e); }
    try { buildHome(prose); } catch (e) { console.error(e); }
    try { buildOutline(prose); } catch (e) { console.error(e); }
  }

  function enhancePager(nav) {
    if (!nav) return;
    if (!nav.children.length) { nav.remove(); return; }
    var links = nav.querySelectorAll('a[data-path]');
    for (var i = 0; i < links.length; i++) {
      var target = pageByHtml(links[i].getAttribute('data-path'));
      if (target && current && target.group !== current.group && target.group.title) {
        var label = document.createElement('span');
        label.className = 'pager-part';
        label.textContent = target.group.title;
        links[i].insertBefore(label, links[i].querySelector('.pager-title'));
      }
    }
  }

  window.FauxNav = {
    groups: groups,
    pages: pages,
    current: current,
    home: home,
    href: href,
    pageByHtml: pageByHtml,
    renderSidebar: renderSidebar,
    renderCrumbs: renderCrumbs,
    enhance: enhance,
    enhancePager: enhancePager,
    renderRail: renderRail
  };
})();
