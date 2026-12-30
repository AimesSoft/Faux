/*
 * Faux (.fox) syntax highlighter.
 *
 * A small hand-written tokenizer that follows the lexer in compiler/src/lexer.rs
 * and the keyword set used by compiler/src/parser.rs. It is context-aware in the
 * few places where Faux is: the patch vocabulary (around / before / map / add …)
 * only lights up inside `patch` declarations, ordering words (before / after /
 * optional) only in system / phase / generate headers, and module domains
 * (sim / view / gpu / any) only after `module name :`.
 *
 * Output is one <span class="ln"> per source line so long lines can wrap with a
 * hanging indent. Token classes:
 *   kw   keyword                 lit  true / false / none
 *   wv   weaving vocabulary: patch clauses, next, host., #anchor
 *   ty   type or variant          df   name being declared
 *   st   string                   nu   number
 *   cm   comment                  dc   doc comment (///)
 *   op   operator / punctuation   mk   & and ? (location / optional markers)
 *   bi   world / self
 *
 * Works in the browser (window.FauxHighlight) and in Node (module.exports).
 */
(function (root) {
  'use strict';

  function set(words) {
    var s = Object.create(null);
    words.split(/\s+/).forEach(function (w) { if (w) s[w] = true; });
    return s;
  }

  var KEYWORDS = set(
    'module use struct component resource event enum registry stage phase define ' +
    'generate const fn task system action extern extend patch let var alias if else ' +
    'guard match for in while loop break continue return defer emit start yield with ' +
    'and or not inout ref own move unique pure nosuspend touches interface type'
  );
  var LITERALS = set('true false none');
  var BUILTINS = set('world self');
  // Words that only mean something inside a patch declaration.
  var PATCH_HEAD = set('on at when call expr init order linear');
  var PATCH_CLAUSE = set('around before after map replace case add scale at_least at_most');
  // Ordering words in system / phase / generate / stage headers.
  var ORDER = set('before after optional order');
  var DOMAINS = set('sim view gpu any');
  // Declarations whose following name is a value-level definition.
  var DEF_VALUE = set('fn task system action patch generate resource stage phase const');
  // Declarations whose following name is a type.
  var DEF_TYPE = set('struct component event enum registry interface type');
  var PRIMITIVE = /^(?:[iu](?:8|16|32|64|128|size)|f(?:16|32|64)|fix|bool|char|byte)$/;

  var IDENT_START = /[\p{L}_]/u;
  var IDENT_REST = /[\p{L}\p{N}_]/u;
  var SYMBOLS = ['..', '->', '=>', '==', '!=', '<=', '>=', '<<', '>>', '+=', '-=', '*=',
    '/=', '%=', '??'];

  function escapeHtml(s) {
    return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  }

  /* Split the source into raw tokens: {t: type, v: text}. */
  function lex(src) {
    var out = [];
    var i = 0;
    var n = src.length;
    while (i < n) {
      var c = src[i];
      var start = i;
      if (c === '\n') {
        out.push({ t: 'nl', v: '\n' });
        i++;
      } else if (c === ' ' || c === '\t' || c === '\r') {
        while (i < n && (src[i] === ' ' || src[i] === '\t' || src[i] === '\r')) i++;
        out.push({ t: 'ws', v: src.slice(start, i) });
      } else if (c === '/' && src[i + 1] === '/') {
        while (i < n && src[i] !== '\n') i++;
        var text = src.slice(start, i);
        var doc = text.slice(0, 3) === '///' && text[3] !== '/';
        out.push({ t: doc ? 'dc' : 'cm', v: text });
      } else if (c === '"') {
        i++;
        while (i < n && src[i] !== '"' && src[i] !== '\n') {
          if (src[i] === '\\' && i + 1 < n && src[i + 1] !== '\n') i++;
          i++;
        }
        if (src[i] === '"') i++;
        out.push({ t: 'st', v: src.slice(start, i) });
      } else if (c >= '0' && c <= '9') {
        while (i < n && /[0-9_]/.test(src[i])) i++;
        if (src[i] === '.' && /[0-9]/.test(src[i + 1] || '')) {
          i++;
          while (i < n && /[0-9_]/.test(src[i])) i++;
        }
        while (i < n && IDENT_REST.test(src[i])) i++; // suffixes such as 0x1F or 10u32
        out.push({ t: 'nu', v: src.slice(start, i) });
      } else if (c === '#' && i + 1 < n && IDENT_START.test(src[i + 1])) {
        i++;
        while (i < n && IDENT_REST.test(src[i])) i++;
        out.push({ t: 'anchor', v: src.slice(start, i) });
      } else if (IDENT_START.test(c)) {
        while (i < n && IDENT_REST.test(src[i])) i++;
        out.push({ t: 'id', v: src.slice(start, i) });
      } else {
        var two = src.substr(i, 2);
        if (SYMBOLS.indexOf(two) >= 0) {
          out.push({ t: 'sym', v: two });
          i += 2;
        } else {
          out.push({ t: 'sym', v: c });
          i++;
        }
      }
    }
    return out;
  }

  /* Assign a CSS class to every token, using a little context. */
  function classify(tokens) {
    var depth = 0;           // brace depth
    var patchDepth = -1;     // brace depth at which the current patch was opened
    var inPatchHead = false; // between `patch` and its opening brace
    var lineHead = null;     // first keyword on the current line
    var lineFirst = true;    // no significant token yet on this line
    var afterModuleColon = false;
    var prevSig = null;      // previous significant token
    var defPending = null;   // 'value' | 'type' after a declaring keyword

    function nextSig(k) {
      for (var j = k + 1; j < tokens.length; j++) {
        var t = tokens[j].t;
        if (t !== 'ws') return tokens[j];
      }
      return null;
    }

    for (var k = 0; k < tokens.length; k++) {
      var tok = tokens[k];
      var t = tok.t;
      var v = tok.v;
      var cls = '';

      if (t === 'nl') {
        lineHead = null;
        lineFirst = true;
        afterModuleColon = false;
        defPending = null;
        tok.c = '';
        continue;
      }
      if (t === 'ws') { tok.c = ''; continue; }

      var inPatch = patchDepth >= 0;
      var after = tokens[k + 1];
      var nxt = nextSig(k);
      var prevIsDot = prevSig && prevSig.v === '.';

      if (t === 'cm' || t === 'dc' || t === 'st' || t === 'nu') {
        cls = t;
      } else if (t === 'anchor') {
        cls = 'wv';
      } else if (t === 'sym') {
        if (v === '{') {
          if (inPatchHead) inPatchHead = false;
          depth++;
        } else if (v === '}') {
          depth--;
          if (patchDepth >= 0 && depth <= patchDepth) patchDepth = -1;
        } else if (v === ':' && lineHead === 'module') {
          afterModuleColon = true;
        }
        cls = (v === '&' || v === '?') ? 'mk' : 'op';
      } else if (t === 'id') {
        if (prevIsDot || (KEYWORDS[v] && nxt && nxt.v === ':' && !lineFirst)) {
          // Field access, or a keyword-looking word used as a field / parameter name.
          cls = /^[A-Z]/.test(v) ? 'ty' : '';
        } else if (defPending && !KEYWORDS[v]) {
          cls = defPending === 'type' || /^[A-Z]/.test(v) ? 'ty df' : 'df';
          defPending = null;
        } else if (v === 'patch' && lineFirst) {
          cls = 'kw';
          patchDepth = depth;
          inPatchHead = true;
          defPending = 'value';
        } else if (inPatchHead && (PATCH_HEAD[v] || v === 'match')) {
          cls = v === 'match' ? 'kw' : 'wv';
        } else if (inPatch && lineFirst && PATCH_CLAUSE[v] &&
                   !(nxt && (nxt.v === '.' || nxt.v === '=' || nxt.v === ':'))) {
          cls = 'wv';
        } else if (v === 'next' && nxt && nxt.v === '(') {
          cls = 'wv';
        } else if (v === 'host' && after && after.v === '.') {
          cls = 'wv';
        } else if (!inPatch && lineFirst && PATCH_CLAUSE[v] && nxt &&
                   (nxt.v === '(' || nxt.v === '{') && v !== 'map' && v !== 'add') {
          // A clause shown on its own in a snippet, e.g. `around(target, amount) {`.
          cls = 'wv';
        } else if (ORDER[v] && (lineHead === 'system' || lineHead === 'phase' ||
                   lineHead === 'generate' || lineHead === 'stage')) {
          cls = 'kw';
        } else if (afterModuleColon && DOMAINS[v]) {
          cls = 'kw';
        } else if (KEYWORDS[v]) {
          cls = 'kw';
          if (DEF_VALUE[v]) defPending = 'value';
          else if (DEF_TYPE[v]) defPending = 'type';
        } else if (LITERALS[v]) {
          cls = 'lit';
        } else if (BUILTINS[v]) {
          cls = 'bi';
        } else if (PRIMITIVE.test(v) || /^[A-Z]/.test(v)) {
          cls = 'ty';
        } else if (v === '_') {
          cls = 'op';
        }
        if (lineFirst && KEYWORDS[v] && !lineHead) lineHead = v;
      }

      tok.c = cls;
      prevSig = tok;
      lineFirst = false;
    }
    return tokens;
  }

  /* Render tokens as lines: <span class="ln" style="--i:N">…</span> */
  function render(tokens) {
    var lines = [];
    var cur = '';
    var indent = 0;
    var atStart = true;
    function flush() {
      lines.push('<span class="ln"' + (indent ? ' style="--i:' + indent + '"' : '') + '>' +
        cur + '</span>');
      cur = '';
      indent = 0;
      atStart = true;
    }
    for (var k = 0; k < tokens.length; k++) {
      var tok = tokens[k];
      if (tok.t === 'nl') { flush(); continue; }
      if (atStart) {
        if (tok.t === 'ws') {
          indent = tok.v.replace(/\t/g, '    ').length;
        }
        atStart = false;
      }
      var text = escapeHtml(tok.v);
      cur += tok.c ? '<span class="' + tok.c + '">' + text + '</span>' : text;
    }
    flush();
    return lines.join('');
  }

  /* Plain lines (no tokens) for text blocks, so wrapping behaves the same. */
  function renderPlain(src) {
    return src.split('\n').map(function (line) {
      var m = /^[ \t]*/.exec(line)[0].replace(/\t/g, '    ').length;
      return '<span class="ln"' + (m ? ' style="--i:' + m + '"' : '') + '>' +
        escapeHtml(line) + '</span>';
    }).join('');
  }

  function trimSource(src) {
    // mdBook keeps the final newline of a fence; drop it so there is no empty last line.
    return src.replace(/\n+$/, '');
  }

  function highlight(src) {
    return render(classify(lex(trimSource(src))));
  }

  var api = {
    highlight: highlight,
    plain: function (src) { return renderPlain(trimSource(src)); },
    tokens: function (src) { return classify(lex(trimSource(src))); },
    trimSource: trimSource
  };

  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.FauxHighlight = api;
})(typeof window !== 'undefined' ? window : this);
