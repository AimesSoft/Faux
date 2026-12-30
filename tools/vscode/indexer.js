'use strict';

const fs = require('node:fs');
const path = require('node:path');

const SYMBOLS = [
  '???', '..', '->', '=>', '==', '!=', '<=', '>=', '<<', '>>',
  '+=', '-=', '*=', '/=', '%=', '??', '::',
  '(', ')', '[', ']', '{', '}', ',', ':', ';', '.', '=', '<', '>',
  '+', '-', '*', '/', '%', '&', '?', '!', '#', '@',
];

const SYMBOL_ALIASES = new Map([
  ['→', '->'],
  ['⇒', '=>'],
  ['≠', '!='],
  ['≤', '<='],
  ['≥', '>='],
]);

const WORD_ALIASES = new Map([
  ['faux', 'false'],
  ['vrai', 'true'],
  ['zzz', 'yield'],
  ['∅', 'none'],
  ['🩹', 'patch'],
  ['…', 'todo'],
]);

const IDENT_START_RE = /^[\p{Alphabetic}_]$/u;
const IDENT_CONT_RE = /^[\p{Alphabetic}\p{N}_]$/u;

const SELECTOR_STEPS = [
  { label: 'expr', detail: '表达式锚点选择器', doc: '匹配带 `#anchor` 标注的整条表达式（需后接 `#锚点名`）。' },
  { label: 'call', detail: '函数调用选择器', doc: '匹配对指定被调函数的调用，如 `at call foo[1]` 或 `at call max#2`。' },
  { label: 'match', detail: '分支匹配选择器', doc: '匹配针对指定枚举/值的 `match` 表达式。' },
  { label: 'init', detail: '局部初始化选择器', doc: '匹配指定局部变量的初始化表达式，如 `at init local`。' },
  { label: 'let', detail: '绑定语句选择器', doc: '匹配指定名称的 `let`/`var` 绑定语句。' },
  { label: 'field', detail: '字段访问选择器', doc: '匹配指定名称的字段访问表达式。' },
  { label: 'name', detail: '标识符引用选择器', doc: '匹配指定变量/符号引用。' },
  { label: 'arg', detail: '实参位置选择器', doc: '匹配调用的第 N 个实参（1-based），如 `arg 1`。' },
  { label: 'binary', detail: '二元运算选择器', doc: '匹配指定二元运算符表达式，如 `binary +`。' },
  { label: 'lit', detail: '字面量选择器', doc: '匹配指定字面量，如 `lit -1`、`lit true`。' },
  { label: 'if', detail: 'if 条件分支选择器', doc: '匹配 `if` 表达式节点。' },
  { label: 'then', detail: 'then 分支选择器', doc: '匹配 `if` 的真分支块。' },
  { label: 'else', detail: 'else 分支选择器', doc: '匹配 `if` 的假分支块。' },
  { label: 'cond', detail: '条件选择器', doc: '匹配条件列表节点。' },
  { label: 'loop', detail: '循环选择器', doc: '匹配 `loop`/`while`/`for` 循环节点。' },
  { label: 'body', detail: '块体选择器', doc: '匹配循环或函数体块。' },
  { label: 'return', detail: '返回语句选择器', doc: '匹配 `return` 语句。' },
  { label: 'fn', detail: '闭包选择器', doc: '匹配匿名闭包表达式 `fn(...) { ... }`。' },
  { label: 'block', detail: '代码块选择器', doc: '匹配花括号代码块。' },
  { label: 'array', detail: '数组字面量选择器', doc: '匹配 `[...]` 数组表达式。' },
  { label: 'tuple', detail: '元组表达式选择器', doc: '匹配 `(...)` 元组表达式。' },
  { label: 'record', detail: '结构字面量选择器', doc: '匹配结构字面量。' },
  { label: 'update', detail: '结构更新选择器', doc: '匹配 `expr with { ... }` 更新表达式。' },
  { label: 'index', detail: '下标访问选择器', doc: '匹配 `base[index]` 下标表达式。' },
  { label: 'unary', detail: '一元运算选择器', doc: '匹配一元运算表达式。' },
  { label: 'try', detail: '可选传播选择器', doc: '匹配后缀 `?` 表达式。' },
  { label: 'force', detail: '强制解包选择器', doc: '匹配后缀 `!` 表达式。' },
  { label: 'assign', detail: '赋值语句选择器', doc: '匹配赋值语句。' },
  { label: 'alias', detail: '别名语句选择器', doc: '匹配 `alias` 绑定语句。' },
  { label: 'guard', detail: '守卫语句选择器', doc: '匹配 `guard ... else` 语句。' },
  { label: 'with', detail: '作用域资源选择器', doc: '匹配 `with` 语句。' },
  { label: 'break', detail: '跳出循环选择器', doc: '匹配 `break` 语句。' },
  { label: 'continue', detail: '继续循环选择器', doc: '匹配 `continue` 语句。' },
  { label: 'yield', detail: '任务挂起选择器', doc: '匹配 `yield` 语句。' },
  { label: 'defer', detail: '延迟块选择器', doc: '匹配 `defer` 语句。' },
  { label: 'start', detail: '任务启动选择器', doc: '匹配 `start` 语句。' },
  { label: 'define', detail: '注册表定义选择器', doc: '匹配 `define` 表达式。' },
  { label: 'default', detail: '默认分支选择器', doc: '匹配默认分支或默认值节点。' },
  { label: '..', detail: '任意深度通配步骤', doc: '匹配零层或多层嵌套子节点，如 `.. > binary +`。' },
];

const BUILTIN_TYPES = new Map([
  ['i8', { sig: 'builtin type i8', doc: '8 位有符号整数（`-128..127`），默认做溢出检查。' }],
  ['i16', { sig: 'builtin type i16', doc: '16 位有符号整数（`-32768..32767`），默认做溢出检查。' }],
  ['i32', { sig: 'builtin type i32', doc: '32 位有符号整数，Faux 常用整数类型，默认做溢出检查。' }],
  ['i64', { sig: 'builtin type i64', doc: '64 位有符号整数，适合分数、计数器与大范围整数。' }],
  ['u8', { sig: 'builtin type u8', doc: '8 位无符号整数（`0..255`）。' }],
  ['u16', { sig: 'builtin type u16', doc: '16 位无符号整数（`0..65535`）。' }],
  ['u32', { sig: 'builtin type u32', doc: '32 位无符号整数，适合索引与无符号计数。' }],
  ['u64', { sig: 'builtin type u64', doc: '64 位无符号整数。' }],
  ['f32', { sig: 'builtin type f32', doc: '32 位浮点数，主要用于 `view` / `gpu` 表现域渲染计算。' }],
  ['f64', { sig: 'builtin type f64', doc: '64 位双精度浮点数，用于非确定性表现域计算。' }],
  ['fix', { sig: 'builtin type fix', doc: '确定性定点数，在模拟域（`sim`）中跨平台逐位一致，适合游戏物理与坐标。' }],
  ['bool', { sig: 'builtin type bool', doc: '布尔类型，取值为 `true`（别名 `vrai`）或 `false`（别名 `faux`）。' }],
  ['Text', { sig: 'builtin type Text', doc: 'UTF-8 不可变文本字符串类型。' }],
  ['Array', { sig: 'builtin type Array<T> // 写作 [T]', doc: '动态数组类型，写作 `[T]`；提供 `len`、`first`、`push`、`pop`、`clear`、`contains` 等方法。' }],
  ['Map', { sig: 'builtin type Map<K, V>', doc: '键值映射表类型，支持下标访问 `m[k]?` 与 `has`、`remove`、`len` 方法。' }],
  ['OrderedMap', { sig: 'builtin type OrderedMap<K, V>', doc: '按确定性顺序迭代的键值映射表类型。' }],
  ['Set', { sig: 'builtin type Set<T>', doc: '集合类型，支持 `insert`、`remove`、`has`、`len` 方法。' }],
  ['Id', { sig: 'builtin type Id<Registry>', doc: '指向指定 `registry` 注册表条目的强类型键，可用 `Registry[id]` 读取定义。' }],
  ['Wrap', { sig: 'builtin type Wrap<T>', doc: '回绕算术包装类型（允许整数溢出回绕，如随机数状态 `Wrap<u64>`），用 `.value` 取内部值。' }],
  ['Sat', { sig: 'builtin type Sat<T>', doc: '饱和算术包装类型（溢出时钳制在最大/最小值）。' }],
  ['Self', { sig: 'keyword type Self', doc: '在 `interface` 或 `impl` 中指代当前实现类型本身。' }],
]);

// 只在工作区缺少协议源码且当前作用域确实引入了该声明时使用。
const RUNNER = 'std.game';
const RUNNER_FALLBACK = new Map([
  ['Entity', { sig: 'extern struct Entity', doc: '实体句柄，由标准库 `std.game` 提供。`id[C]?` 读取组件，`id[C] = ...` 安装或覆盖组件，`id.has::<C>()` 与 `id.remove::<C>()` 检查和移除组件。' }],
  ['spawn', { sig: 'extern fn spawn(components...) -> Entity', doc: '标准库 `std.game`：创建新实体并挂载给定组件，返回实体句柄 `Entity`。' }],
  ['destroy', { sig: 'extern fn destroy(entity: Entity)', doc: '标准库 `std.game`：销毁指定实体及其全部组件。' }],
  ['emit', { sig: 'extern fn emit<T: Event>(value: T)', doc: '标准库 `std.game`：发出一个事件，本段结束时公开。' }],
  ...[1, 2, 3, 4].map(n => [
    `query${n}`,
    {
      sig: `extern fn query${n}<${['A', 'B', 'C', 'D'].slice(0, n).map(t => `${t}: Component`).join(', ')}>()`,
      doc: `标准库 \`std.game\`：按 ${n} 列组件查询实体。\`C\` 只读，\`&C\` 可写，\`C?\` 可选，\`not C\` 排除，例如 \`for (id, channel, store) in query2::<Channel, &Store>()\`。`,
    },
  ]),
  ['pairs', { sig: 'extern fn pairs(query)', doc: '标准库 `std.game`：遍历一个查询里互异的实体对，例如 `pairs(query1::<Position>())`。' }],
  ['inputs', { sig: 'extern fn inputs<T>() -> [T]', doc: '标准库 `std.game`：读取当前帧送入模拟域的指定类型外部输入，写作 `inputs::<Command>()`。' }],
  ['events', { sig: 'extern fn events<T: Event>() -> [T]', doc: '标准库 `std.game`：读取当前可见的指定类型事件（由 `emit` 发出），写作 `events::<Hit>()`。' }],
]);

const BUILTIN_VALUES = new Map([
  ['schedule', { sig: 'builtin fn schedule(action_call, frames: i32)', doc: '安排一个 `action` 在指定帧数后自动执行，例如 `schedule(refund(10), frames: 500)`。' }],
  ['host', { sig: 'builtin host', doc: '在 `extend` 或宿主上下文中引用被扩展宿主实例。' }],
  ['next', { sig: 'builtin fn next(args...)', doc: '在补丁 `around` / `linear around` 中调用被拦截的原实现或下一个补丁层。' }],
  ['self', { sig: 'keyword self', doc: '方法接收者参数，代表当前类型实例。' }],
  ['todo', { sig: 'builtin fn todo() // 别名 ??? / …', doc: '尚未实现的占位表达式，运行时会报告未实现位置。' }],
]);

const KEYWORDS = [
  'module', 'use', 'private', 'struct', 'unique', 'enum',
  'interface', 'impl', 'type', 'registry', 'form', 'stage', 'define', 'generate',
  'const', 'fn', 'task', 'action', 'extend', 'patch', 'extern',
  'let', 'var', 'alias', 'if', 'else', 'guard', 'match', 'for', 'in', 'while',
  'loop', 'break', 'continue', 'return', 'defer', 'start', 'yield',
  'with', 'and', 'or', 'not', 'move', 'as', 'was', 'linear', 'escaping',
  'when', 'on', 'at', 'before', 'after', 'optional', 'around', 'replace',
  'case', 'map', 'add', 'scale', 'at_least', 'at_most', 'order',
  'own', 'ref', 'inout', 'pure', 'nosuspend', 'touches',
  'sim', 'view', 'gpu', 'any', 'true', 'false', 'none', 'default', 'self', 'Self',
];

const IGNORED_DIRS = new Set(['.git', 'target', 'node_modules', 'out', 'dist', '.vscode']);

function isIdentStart(ch) {
  return IDENT_START_RE.test(ch);
}

function isIdentContinue(ch) {
  return IDENT_CONT_RE.test(ch);
}

function isAsciiDigit(ch) {
  return ch >= '0' && ch <= '9';
}

function isWhitespace(ch) {
  return ch === ' ' || ch === '\t' || ch === '\r' || ch === '\f' || ch === '\v' || /\s/.test(ch);
}

/**
 * 容错词法分析器：对齐 compiler/src/lexer.rs 规则，记录 0-based line 与 UTF-16 col。
 */
function tokenize(text) {
  const tokens = [];
  const docComments = new Map(); // line -> doc text (without leading ///)
  const len = text.length;
  let i = 0;
  let line = 0;
  let col = 0; // UTF-16 code units on current line
  const nest = [];

  function peekChar(offset = 0) {
    const idx = i + offset;
    if (idx >= len) return null;
    const cp = text.codePointAt(idx);
    return { ch: String.fromCodePoint(cp), size: cp > 0xFFFF ? 2 : 1 };
  }

  function advance() {
    const info = peekChar(0);
    if (!info) return null;
    i += info.size;
    if (info.ch === '\n') {
      line += 1;
      col = 0;
    } else {
      col += info.size;
    }
    return info;
  }

  function newlinesMatter() {
    const top = nest[nest.length - 1];
    return top !== '(' && top !== '[';
  }

  while (i < len) {
    const cur = peekChar(0);
    if (!cur) break;
    const ch = cur.ch;

    // Newline
    if (ch === '\n') {
      const startLine = line;
      const startCol = col;
      const startOffset = i;
      advance();
      if (newlinesMatter() && tokens.length > 0 && tokens[tokens.length - 1].kind !== 'newline') {
        tokens.push({
          kind: 'newline',
          value: '\n',
          raw: '\n',
          line: startLine,
          col: startCol,
          endLine: startLine,
          endCol: startCol,
          offset: startOffset,
          endOffset: i,
        });
      }
      continue;
    }

    // CRLF
    if (ch === '\r') {
      advance();
      continue;
    }

    // Horizontal whitespace
    if (isWhitespace(ch)) {
      advance();
      continue;
    }

    // Line comment // or doc comment ///
    if (ch === '/' && i + 1 < len && text[i + 1] === '/') {
      const commentLine = line;
      const isDoc = i + 2 < len && text[i + 2] === '/' && (i + 3 >= len || text[i + 3] !== '/');
      const start = i;
      while (i < len && text[i] !== '\n' && text[i] !== '\r') {
        advance();
      }
      if (isDoc) {
        const rawDoc = text.slice(start + 3, i);
        docComments.set(commentLine, rawDoc.startsWith(' ') ? rawDoc.slice(1) : rawDoc);
      }
      continue;
    }

    const startLine = line;
    const startCol = col;
    const startOffset = i;

    // Number
    if (isAsciiDigit(ch)) {
      while (i < len && (isAsciiDigit(text[i]) || text[i] === '_')) {
        advance();
      }
      let isDecimal = false;
      if (i < len && text[i] === '.' && i + 1 < len && isAsciiDigit(text[i + 1])) {
        isDecimal = true;
        advance();
        while (i < len && (isAsciiDigit(text[i]) || text[i] === '_')) {
          advance();
        }
      }
      while (i < len) {
        const p = peekChar(0);
        if (!p || !isIdentContinue(p.ch)) break;
        advance();
      }
      const raw = text.slice(startOffset, i);
      tokens.push({
        kind: isDecimal ? 'decimal' : 'int',
        value: raw,
        raw,
        line: startLine,
        col: startCol,
        endLine: line,
        endCol: col,
        offset: startOffset,
        endOffset: i,
      });
      continue;
    }

    // String (fault-tolerant)
    if (ch === '"') {
      advance();
      let strVal = '';
      while (i < len) {
        const p = peekChar(0);
        if (!p || p.ch === '\n' || p.ch === '\r') break;
        if (p.ch === '"') {
          advance();
          break;
        }
        if (p.ch === '\\') {
          advance();
          const esc = peekChar(0);
          if (!esc || esc.ch === '\n' || esc.ch === '\r') break;
          if (esc.ch === 'n') strVal += '\n';
          else if (esc.ch === 't') strVal += '\t';
          else strVal += esc.ch;
          advance();
          continue;
        }
        strVal += p.ch;
        advance();
      }
      tokens.push({
        kind: 'str',
        value: strVal,
        raw: text.slice(startOffset, i),
        line: startLine,
        col: startCol,
        endLine: line,
        endCol: col,
        offset: startOffset,
        endOffset: i,
      });
      continue;
    }

    // Identifier
    if (isIdentStart(ch)) {
      advance();
      while (i < len) {
        const p = peekChar(0);
        if (!p || !isIdentContinue(p.ch)) break;
        advance();
      }
      const raw = text.slice(startOffset, i);
      const canonical = WORD_ALIASES.get(raw) || raw;
      tokens.push({
        kind: 'ident',
        value: canonical,
        raw,
        line: startLine,
        col: startCol,
        endLine: line,
        endCol: col,
        offset: startOffset,
        endOffset: i,
      });
      continue;
    }

    // Single-codepoint word alias (e.g. 🩹, ∅, …)
    if (WORD_ALIASES.has(ch)) {
      advance();
      tokens.push({
        kind: 'ident',
        value: WORD_ALIASES.get(ch),
        raw: ch,
        line: startLine,
        col: startCol,
        endLine: line,
        endCol: col,
        offset: startOffset,
        endOffset: i,
      });
      continue;
    }

    // Symbol alias (e.g. →, ⇒, ≠, ≤, ≥)
    if (SYMBOL_ALIASES.has(ch)) {
      advance();
      tokens.push({
        kind: 'sym',
        value: SYMBOL_ALIASES.get(ch),
        raw: ch,
        line: startLine,
        col: startCol,
        endLine: line,
        endCol: col,
        offset: startOffset,
        endOffset: i,
      });
      continue;
    }

    // Symbols (longest match)
    let matchedSym = null;
    for (const sym of SYMBOLS) {
      if (text.startsWith(sym, i)) {
        matchedSym = sym;
        break;
      }
    }
    if (matchedSym) {
      for (let k = 0; k < matchedSym.length; k++) {
        advance();
      }
      if (matchedSym === '(' || matchedSym === '[' || matchedSym === '{') {
        nest.push(matchedSym);
      } else if (matchedSym === ')' || matchedSym === ']' || matchedSym === '}') {
        nest.pop();
      }
      if (matchedSym === '???') {
        tokens.push({
          kind: 'ident',
          value: 'todo',
          raw: matchedSym,
          line: startLine,
          col: startCol,
          endLine: line,
          endCol: col,
          offset: startOffset,
          endOffset: i,
        });
      } else {
        tokens.push({
          kind: 'sym',
          value: matchedSym,
          raw: matchedSym,
          line: startLine,
          col: startCol,
          endLine: line,
          endCol: col,
          offset: startOffset,
          endOffset: i,
        });
      }
      continue;
    }

    // Unknown char: skip gracefully for fault tolerance
    advance();
  }

  tokens.push({
    kind: 'eof',
    value: '',
    raw: '',
    line,
    col,
    endLine: line,
    endCol: col,
    offset: len,
    endOffset: len,
  });

  return { tokens, docComments };
}

function makeRange(startTok, endTok) {
  const s = startTok || { line: 0, col: 0 };
  const e = endTok || s;
  return {
    start: { line: s.line, character: s.col },
    end: { line: e.endLine ?? e.line, character: e.endCol ?? e.col },
  };
}

function extractDoc(docComments, declLine) {
  const lines = [];
  let l = declLine - 1;
  while (l >= 0 && docComments.has(l)) {
    lines.push(docComments.get(l));
    l -= 1;
  }
  if (!lines.length) return '';
  lines.reverse();
  return lines.join('\n').trim();
}

function compactSlice(text, startOffset, endOffset) {
  return text
    .slice(startOffset, endOffset)
    .replace(/\r?\n\s*/g, ' ')
    .replace(/\s+/g, ' ')
    .replace(/\(\s+/g, '(')
    .replace(/\s+\)/g, ')')
    .replace(/\s+,/g, ',')
    .trim();
}

const TOP_LEVEL_STARTERS = new Set([
  'private', 'was', 'extern', 'struct', 'unique', 'enum', 'interface', 'impl', 'registry',
  'form', 'stage', 'define', 'generate', 'var', 'const', 'fn', 'task', 'action',
  'extend', 'patch',
]);

/** 标准库里标明组件和事件的接口。 */
const GAME_ROLES = new Map([['Component', 'component'], ['Event', 'event']]);

/** 点名引入优先于本地声明，其次按书写顺序查通配引入，最后是基础库。 */
function bindings(doc, modules) {
  const names = new Map();
  const aliases = new Map();
  const fallback = !modules.has(RUNNER);
  const bind = (name, owner) => {
    aliases.delete(name);
    names.set(name, owner);
  };
  const include = owner => {
    if (fallback && owner === RUNNER) {
      for (const name of [...GAME_ROLES.keys(), ...RUNNER_FALLBACK.keys()]) bind(name, owner);
    }
    for (const d of modules.get(owner) || []) {
      for (const decl of d.decls) {
        if (decl.kind !== 'extend' && (!decl.private || owner === doc.moduleName)) bind(decl.name, owner);
      }
    }
  };
  include('std.core');
  for (let i = doc.uses.length - 1; i >= 0; i--) {
    if (doc.uses[i].kind === 'all') include(doc.uses[i].path);
  }
  include(doc.moduleName);
  for (const u of doc.uses) {
    if (u.kind === 'some') {
      for (const name of u.names) bind(name, u.path);
    } else if (u.kind === 'itself') {
      const name = u.parts[u.parts.length - 1];
      if (modules.has(u.path) || u.path === RUNNER) {
        names.delete(name);
        aliases.set(name, u.path);
      } else {
        bind(name, u.parts.slice(0, -1).join('.'));
      }
    }
  }
  return { names, aliases, fallback };
}

function runnerRole(name, modules) {
  const role = GAME_ROLES.get(name);
  if (!modules.has(RUNNER)) return role;
  const runner = modules.get(RUNNER)[0];
  const scope = bindings(runner, modules);
  if (scope.names.get(name) !== RUNNER ||
      !runner.decls.some(d => d.kind === 'interface' && d.name === name && !d.children.length)) return;
  if (role === 'component') {
    if (scope.names.get('Entity') === RUNNER &&
        runner.decls.some(d => d.external && d.kind === 'struct' && d.name === 'Entity')) return role;
  } else if (runner.decls.some(d => {
    if (!d.external || d.kind !== 'fn') return false;
    const signature = d.signature.replace(/(?:\bnosuspend\s*)+$/u, '').replace(/\s+/g, '');
    return /^externfnemit<([^:<>]+):Event>\([^():]+:\1\)$/u.test(signature) ||
      /^externfnevents<([^:<>]+):Event>\(\)->\[\1\]$/u.test(signature);
  })) return role;
}

function classifyRecords(doc, scope, modules) {
  for (const record of doc.decls) {
    if (record.kind === 'struct') delete record.role;
  }
  for (const impl of doc.decls) {
    if (impl.kind !== 'impl') continue;
    const parts = impl.iface.split('.');
    const name = parts.pop();
    if (!GAME_ROLES.has(name)) continue;
    const owner = parts.length === 0 ? scope.names.get(name)
      : parts.length === 1 ? scope.aliases.get(parts[0]) : parts.join('.');
    if (owner !== RUNNER || scope.names.get(impl.forType) !== doc.moduleName) continue;
    const record = doc.decls.find(d => d.kind === 'struct' && d.name === impl.forType);
    if (record) record.role = runnerRole(name, modules);
  }
}

/**
 * 容错解析单个 .fox 文档，提取模块、导入、全部顶层声明、子符号与 #anchor 锚点。
 */
function parseDocument(filePath, text, standalone = true) {
  const normalizedPath = filePath ? path.resolve(filePath) : '';
  const { tokens, docComments } = tokenize(text);
  const lines = text.split(/\r?\n/);
  let at = 0;

  function tok(offset = 0) {
    const idx = Math.min(at + offset, tokens.length - 1);
    return tokens[idx];
  }

  function prevTok() {
    return tokens[Math.max(0, at - 1)];
  }

  function is(val) {
    const t = tok();
    return (t.kind === 'ident' || t.kind === 'sym') && t.value === val;
  }

  function isAt(offset, val) {
    const t = tok(offset);
    return (t.kind === 'ident' || t.kind === 'sym') && t.value === val;
  }

  function bump() {
    const t = tok();
    if (at < tokens.length - 1) at += 1;
    return t;
  }

  function eat(val) {
    if (is(val)) {
      bump();
      return true;
    }
    return false;
  }

  function skipNewlines() {
    while (tok().kind === 'newline') bump();
  }

  function parsePath() {
    if (tok().kind !== 'ident') return null;
    const first = bump();
    const parts = [first.value];
    let last = first;
    while (is('.') && tok(1).kind === 'ident') {
      bump();
      last = bump();
      parts.push(last.value);
    }
    return {
      parts,
      text: parts.join('.'),
      startTok: first,
      endTok: last,
      range: makeRange(first, last),
    };
  }

  function skipBalanced(openSym, closeSym) {
    if (!is(openSym)) return null;
    const startTok = bump();
    let depth = 1;
    while (tok().kind !== 'eof' && depth > 0) {
      if (is(openSym)) depth += 1;
      else if (is(closeSym)) depth -= 1;
      bump();
    }
    return { startTok, endTok: prevTok() };
  }

  function skipToStatementEnd() {
    let paren = 0;
    let bracket = 0;
    let brace = 0;
    while (tok().kind !== 'eof') {
      const t = tok();
      if (brace === 0 && paren === 0 && bracket === 0) {
        if (t.kind === 'newline' || is(';')) {
          const end = prevTok();
          bump();
          return end;
        }
        if (is('}')) return prevTok();
      }
      if (is('(')) paren += 1;
      else if (is(')')) paren = Math.max(0, paren - 1);
      else if (is('[')) bracket += 1;
      else if (is(']')) bracket = Math.max(0, bracket - 1);
      else if (is('{')) brace += 1;
      else if (is('}')) {
        if (brace > 0) brace -= 1;
        else return prevTok();
      }
      bump();
    }
    return prevTok();
  }

  function collectAnchor(parentName, anchorsOut, allAnchors) {
    if (!is('#') || tok(1).kind !== 'ident') return false;
    const hashTok = bump();
    const nameTok = bump();
    const isStmtLabel = is(':');
    const anchorRange = makeRange(hashTok, nameTok);
    const anchorSym = {
      name: `#${nameTok.value}`,
      anchorName: nameTok.value,
      kind: 'anchor',
      signature: isStmtLabel ? `#${nameTok.value}:` : `#${nameTok.value}`,
      doc: extractDoc(docComments, hashTok.line),
      parentName,
      moduleName,
      domain,
      range: anchorRange,
      selectionRange: makeRange(nameTok, nameTok),
      children: [],
    };
    anchorsOut.push(anchorSym);
    allAnchors.push(anchorSym);
    return true;
  }

  /**
   * 跳过代码块 `{ ... }` 并同时收集其中的 `#anchor` 定义。
   */
  function parseBlockAndCollectAnchors(parentName, anchorsOut, allAnchors) {
    if (!is('{')) return null;
    const openTok = bump();
    let depth = 1;
    while (tok().kind !== 'eof' && depth > 0) {
      if (is('{')) {
        depth += 1;
        bump();
        continue;
      }
      if (is('}')) {
        depth -= 1;
        const closeTok = bump();
        if (depth === 0) return { startTok: openTok, endTok: closeTok };
        continue;
      }
      if (collectAnchor(parentName, anchorsOut, allAnchors)) continue;
      bump();
    }
    return { startTok: openTok, endTok: prevTok() };
  }

  function parseRecordFields(parentName) {
    const children = [];
    if (!is('{')) return { children, endTok: prevTok() };
    bump(); // {
    skipNewlines();
    while (tok().kind !== 'eof' && !is('}')) {
      const startTok = tok();
      if (startTok.kind !== 'ident') {
        bump();
        skipNewlines();
        continue;
      }
      const nameTok = bump();
      let wasPath = null;
      if (eat('was')) {
        const wp = parsePath();
        if (wp) wasPath = wp.text;
      }
      if (!eat(':')) {
        // Not a valid field; skip to comma/newline/}
        while (tok().kind !== 'eof' && tok().kind !== 'newline' && !is(',') && !is('}')) bump();
        eat(',');
        skipNewlines();
        continue;
      }
      const typeStart = tok();
      let paren = 0, bracket = 0, angle = 0, brace = 0;
      let typeEnd = typeStart;
      let hasDefault = false;
      while (tok().kind !== 'eof') {
        if (paren === 0 && bracket === 0 && angle === 0 && brace === 0) {
          if (is('=')) {
            hasDefault = true;
            break;
          }
          if (is(',') || is('}') || tok().kind === 'newline') break;
        }
        if (is('(')) paren += 1;
        else if (is(')')) paren = Math.max(0, paren - 1);
        else if (is('[')) bracket += 1;
        else if (is(']')) bracket = Math.max(0, bracket - 1);
        else if (is('<')) angle += 1;
        else if (is('>')) angle = Math.max(0, angle - 1);
        else if (is('>>')) angle = Math.max(0, angle - 2);
        else if (is('{')) brace += 1;
        else if (is('}')) brace = Math.max(0, brace - 1);
        typeEnd = bump();
      }
      const typeStr = compactSlice(text, typeStart.offset, typeEnd.endOffset);
      let fieldEnd = typeEnd;
      if (hasDefault) {
        bump(); // =
        let p = 0, b = 0, br = 0;
        while (tok().kind !== 'eof') {
          if (p === 0 && b === 0 && br === 0 && (is(',') || is('}') || tok().kind === 'newline')) break;
          if (is('(')) p += 1;
          else if (is(')')) p = Math.max(0, p - 1);
          else if (is('[')) b += 1;
          else if (is(']')) b = Math.max(0, b - 1);
          else if (is('{')) br += 1;
          else if (is('}')) br = Math.max(0, br - 1);
          fieldEnd = bump();
        }
      }
      const sig = compactSlice(text, startTok.offset, fieldEnd.endOffset);
      children.push({
        name: nameTok.value,
        kind: 'field',
        type: typeStr,
        was: wasPath,
        signature: sig,
        doc: extractDoc(docComments, startTok.line),
        parentName,
        moduleName,
        domain,
        range: makeRange(startTok, fieldEnd),
        selectionRange: makeRange(nameTok, nameTok),
        children: [],
      });
      eat(',');
      skipNewlines();
    }
    const endTok = eat('}') ? prevTok() : prevTok();
    return { children, endTok };
  }

  function parseEnumVariants(parentName) {
    const children = [];
    if (!is('{')) return { children, endTok: prevTok() };
    bump(); // {
    skipNewlines();
    while (tok().kind !== 'eof' && !is('}')) {
      const startTok = tok();
      if (startTok.kind !== 'ident') {
        bump();
        skipNewlines();
        continue;
      }
      const nameTok = bump();
      let endTok = nameTok;
      if (is('(')) {
        const balanced = skipBalanced('(', ')');
        if (balanced) endTok = balanced.endTok;
      }
      // Optional `else Fallback`
      let look = 0;
      while (tok(look).kind === 'newline') look += 1;
      if (isAt(look, 'else')) {
        skipNewlines();
        bump(); // else
        let p = 0, b = 0, br = 0;
        while (tok().kind !== 'eof') {
          if (p === 0 && b === 0 && br === 0 && (is(',') || is('}') || tok().kind === 'newline')) break;
          if (is('(')) p += 1;
          else if (is(')')) p = Math.max(0, p - 1);
          else if (is('[')) b += 1;
          else if (is(']')) b = Math.max(0, b - 1);
          else if (is('{')) br += 1;
          else if (is('}')) br = Math.max(0, br - 1);
          endTok = bump();
        }
      }
      const sig = compactSlice(text, startTok.offset, endTok.endOffset);
      children.push({
        name: nameTok.value,
        kind: 'variant',
        signature: `${parentName}.${sig}`,
        doc: extractDoc(docComments, startTok.line),
        parentName,
        moduleName,
        domain,
        range: makeRange(startTok, endTok),
        selectionRange: makeRange(nameTok, nameTok),
        children: [],
      });
      eat(',');
      skipNewlines();
    }
    const endTok = eat('}') ? prevTok() : prevTok();
    return { children, endTok };
  }

  function parseExtendMembers(parentName) {
    const children = [];
    if (!is('{')) return { children, endTok: prevTok() };
    bump(); // {
    skipNewlines();
    while (tok().kind !== 'eof' && !is('}')) {
      const startTok = tok();
      if (startTok.kind !== 'ident') {
        bump();
        skipNewlines();
        continue;
      }
      // Look ahead to determine field (has `:` or `was ... :`) vs variant
      const isField = isAt(1, ':') || isAt(1, 'was');
      if (isField) {
        const nameTok = bump();
        let wasPath = null;
        if (eat('was')) {
          const wp = parsePath();
          if (wp) wasPath = wp.text;
        }
        eat(':');
        const typeStart = tok();
        let p = 0, b = 0, a = 0, br = 0;
        let typeEnd = typeStart;
        let hasDefault = false;
        while (tok().kind !== 'eof') {
          if (p === 0 && b === 0 && a === 0 && br === 0) {
            if (is('=')) { hasDefault = true; break; }
            if (is(',') || is('}') || tok().kind === 'newline') break;
          }
          if (is('(')) p += 1;
          else if (is(')')) p = Math.max(0, p - 1);
          else if (is('[')) b += 1;
          else if (is(']')) b = Math.max(0, b - 1);
          else if (is('<')) a += 1;
          else if (is('>')) a = Math.max(0, a - 1);
          else if (is('>>')) a = Math.max(0, a - 2);
          else if (is('{')) br += 1;
          else if (is('}')) br = Math.max(0, br - 1);
          typeEnd = bump();
        }
        const typeStr = compactSlice(text, typeStart.offset, typeEnd.endOffset);
        let endTok = typeEnd;
        if (hasDefault) {
          bump();
          let dp = 0, db = 0, dbr = 0;
          while (tok().kind !== 'eof') {
            if (dp === 0 && db === 0 && dbr === 0 && (is(',') || is('}') || tok().kind === 'newline')) break;
            if (is('(')) dp += 1;
            else if (is(')')) dp = Math.max(0, dp - 1);
            else if (is('[')) db += 1;
            else if (is(']')) db = Math.max(0, db - 1);
            else if (is('{')) dbr += 1;
            else if (is('}')) dbr = Math.max(0, dbr - 1);
            endTok = bump();
          }
        }
        children.push({
          name: nameTok.value,
          kind: 'field',
          type: typeStr,
          was: wasPath,
          signature: compactSlice(text, startTok.offset, endTok.endOffset),
          doc: extractDoc(docComments, startTok.line),
          parentName,
          moduleName,
          domain,
          range: makeRange(startTok, endTok),
          selectionRange: makeRange(nameTok, nameTok),
          children: [],
        });
      } else {
        const nameTok = bump();
        let endTok = nameTok;
        if (is('(')) {
          const balanced = skipBalanced('(', ')');
          if (balanced) endTok = balanced.endTok;
        }
        let look = 0;
        while (tok(look).kind === 'newline') look += 1;
        if (isAt(look, 'else')) {
          skipNewlines();
          bump();
          let p = 0, b = 0, br = 0;
          while (tok().kind !== 'eof') {
            if (p === 0 && b === 0 && br === 0 && (is(',') || is('}') || tok().kind === 'newline')) break;
            if (is('(')) p += 1;
            else if (is(')')) p = Math.max(0, p - 1);
            else if (is('[')) b += 1;
            else if (is(']')) b = Math.max(0, b - 1);
            else if (is('{')) br += 1;
            else if (is('}')) br = Math.max(0, br - 1);
            endTok = bump();
          }
        }
        children.push({
          name: nameTok.value,
          kind: 'variant',
          signature: `${parentName}.${compactSlice(text, startTok.offset, endTok.endOffset)}`,
          doc: extractDoc(docComments, startTok.line),
          parentName,
          moduleName,
          domain,
          range: makeRange(startTok, endTok),
          selectionRange: makeRange(nameTok, nameTok),
          children: [],
        });
      }
      eat(',');
      skipNewlines();
    }
    const endTok = eat('}') ? prevTok() : prevTok();
    return { children, endTok };
  }

  function parseInterfaceOrImplBody(parentName, isImpl, allAnchors) {
    const children = [];
    if (!is('{')) return { children, endTok: prevTok() };
    bump(); // {
    skipNewlines();
    while (tok().kind !== 'eof' && !is('}')) {
      const startTok = tok();
      const doc = extractDoc(docComments, startTok.line);
      if (eat('type')) {
        const nameTok = tok().kind === 'ident' ? bump() : null;
        const endTok = skipToStatementEnd();
        if (nameTok) {
          children.push({
            name: nameTok.value,
            kind: 'assoc_type',
            signature: compactSlice(text, startTok.offset, endTok.endOffset),
            doc,
            parentName,
            moduleName,
            domain,
            range: makeRange(startTok, endTok),
            selectionRange: makeRange(nameTok, nameTok),
            children: [],
          });
        }
        skipNewlines();
        continue;
      }
      if (eat('alias')) {
        const nameTok = tok().kind === 'ident' ? bump() : null;
        const endTok = skipToStatementEnd();
        if (nameTok) {
          children.push({
            name: nameTok.value,
            kind: 'assoc_place',
            signature: compactSlice(text, startTok.offset, endTok.endOffset),
            doc,
            parentName,
            moduleName,
            domain,
            range: makeRange(startTok, endTok),
            selectionRange: makeRange(nameTok, nameTok),
            children: [],
          });
        }
        skipNewlines();
        continue;
      }
      if (eat('fn')) {
        const nameTok = tok().kind === 'ident' ? bump() : null;
        let headerEnd = nameTok || startTok;
        while (tok().kind !== 'eof' && tok().kind !== 'newline' && !is('{') && !is('}')) {
          if (is('(')) {
            const b = skipBalanced('(', ')');
            if (b) headerEnd = b.endTok;
          } else if (is('<')) {
            const b = skipBalanced('<', '>');
            if (b) headerEnd = b.endTok;
          } else {
            headerEnd = bump();
          }
        }
        const sig = compactSlice(text, startTok.offset, headerEnd.endOffset);
        const methodAnchors = [];
        let endTok = headerEnd;
        if (isImpl && is('{')) {
          const blockInfo = parseBlockAndCollectAnchors(
            nameTok ? `${parentName}.${nameTok.value}` : parentName,
            methodAnchors,
            allAnchors
          );
          if (blockInfo) endTok = blockInfo.endTok;
        }
        if (nameTok) {
          children.push({
            name: nameTok.value,
            kind: 'method',
            signature: sig,
            doc,
            parentName,
            moduleName,
            domain,
            range: makeRange(startTok, endTok),
            selectionRange: makeRange(nameTok, nameTok),
            children: methodAnchors,
          });
        }
        eat(';');
        skipNewlines();
        continue;
      }
      bump();
      skipNewlines();
    }
    const endTok = eat('}') ? prevTok() : prevTok();
    return { children, endTok };
  }

  // ---- File header ----
  let moduleName = '';
  let domain = '';
  const uses = [];
  const decls = [];
  const anchors = [];

  skipNewlines();
  if (eat('module')) {
    const modPath = parsePath();
    if (modPath) moduleName = modPath.text;
    if (eat(':')) {
      if (tok().kind === 'ident') {
        domain = bump().value;
      }
    }
    skipToStatementEnd();
  }

  skipNewlines();
  while (is('use')) {
    const useStart = bump();
    const basePath = parsePath();
    if (!basePath) {
      skipToStatementEnd();
      skipNewlines();
      continue;
    }
    let kind = 'itself';
    let names = [];
    let endTok = basePath.endTok;
    if (eat('.')) {
      if (eat('*')) {
        kind = 'all';
        endTok = prevTok();
      } else if (eat('{')) {
        kind = 'some';
        skipNewlines();
        while (tok().kind !== 'eof' && !is('}')) {
          if (tok().kind === 'ident') {
            names.push(bump().value);
          } else {
            bump();
          }
          eat(',');
          skipNewlines();
        }
        endTok = eat('}') ? prevTok() : prevTok();
      }
    }
    uses.push({
      path: basePath.text,
      parts: basePath.parts,
      kind,
      names,
      line: useStart.line,
      range: makeRange(useStart, endTok),
    });
    skipToStatementEnd();
    skipNewlines();
  }

  // ---- Top-level declarations ----
  while (tok().kind !== 'eof') {
    skipNewlines();
    if (tok().kind === 'eof') break;

    const declStart = tok();
    const doc = extractDoc(docComments, declStart.line);

    const isPrivate = eat('private');
    // Optional `was old.Path`
    let wasPath = null;
    if (eat('was')) {
      const wp = parsePath();
      if (wp) wasPath = wp.text;
    }

    // Optional `extern`
    const external = eat('extern');

    if (tok().kind !== 'ident') {
      bump();
      continue;
    }

    const kwTok = bump();
    const kw = kwTok.value;

    // 1. impl<...> Iface for Type [as alias] { ... }
    if (kw === 'impl') {
      if (is('<')) skipBalanced('<', '>');
      const ifacePath = parsePath();
      let ifaceName = ifacePath ? ifacePath.text : '';
      if (ifacePath && is('<')) {
        const args = skipBalanced('<', '>');
        ifaceName += compactSlice(text, args.startTok.offset, args.endTok.endOffset);
      }
      eat('for');
      const forStart = tok();
      let forEnd = forStart;
      let p = 0, b = 0, a = 0;
      while (tok().kind !== 'eof' && tok().kind !== 'newline') {
        if (p === 0 && b === 0 && a === 0 && (is('as') || is('{'))) break;
        if (is('(')) p += 1;
        else if (is(')')) p = Math.max(0, p - 1);
        else if (is('[')) b += 1;
        else if (is(']')) b = Math.max(0, b - 1);
        else if (is('<')) a += 1;
        else if (is('>')) a = Math.max(0, a - 1);
        else if (is('>>')) a = Math.max(0, a - 2);
        forEnd = bump();
      }
      const forType = forEnd.endOffset > forStart.offset ? compactSlice(text, forStart.offset, forEnd.endOffset) : '';
      let aliasTok = null;
      if (eat('as') && tok().kind === 'ident') {
        aliasTok = bump();
      }
      const headerEnd = prevTok();
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      const displayName = aliasTok ? aliasTok.value : `impl ${ifaceName} for ${forType}`.trim();
      const selTok = aliasTok || (ifacePath ? ifacePath.endTok : kwTok);
      const { children, endTok } = parseInterfaceOrImplBody(displayName, true, anchors);
      decls.push({
        name: displayName,
        shortName: displayName,
        ownerType: null,
        kind: 'impl',
        iface: ifaceName,
        forType,
        target: forType,
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        range: makeRange(declStart, endTok),
        selectionRange: aliasTok ? makeRange(aliasTok, aliasTok) : (ifacePath ? ifacePath.range : makeRange(selTok, selTok)),
        children,
      });
      eat(';');
      continue;
    }

    // 2. unique struct / struct
    if (kw === 'unique' || kw === 'struct') {
      let flavor = kw;
      if (kw === 'unique') {
        eat('struct');
        flavor = 'unique struct';
      }
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<anonymous>';
      const headerEnd = nameTok || kwTok;
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      let children = [];
      let endTok = headerEnd;
      if (!external && is('{')) {
        const parsed = parseRecordFields(name);
        children = parsed.children;
        endTok = parsed.endTok;
      } else {
        endTok = skipToStatementEnd();
      }
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: flavor,
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children,
      });
      continue;
    }

    // 3. enum
    if (kw === 'enum') {
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<anonymous>';
      const headerEnd = nameTok || kwTok;
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      let children = [];
      let endTok = headerEnd;
      if (is('{')) {
        const parsed = parseEnumVariants(name);
        children = parsed.children;
        endTok = parsed.endTok;
      } else {
        endTok = skipToStatementEnd();
      }
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: 'enum',
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children,
      });
      continue;
    }

    // 4. interface
    if (kw === 'interface') {
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<anonymous>';
      let headerEnd = nameTok || kwTok;
      if (is('<')) headerEnd = skipBalanced('<', '>').endTok;
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      const { children, endTok } = parseInterfaceOrImplBody(name, false, anchors);
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: 'interface',
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children,
      });
      continue;
    }

    // 5. registry / stage / const / 模块级 var
    if (kw === 'registry' || kw === 'stage' || kw === 'const' || kw === 'var') {
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<anonymous>';
      let type = null;
      if (kw === 'const' || kw === 'var') {
        if (is('<')) skipBalanced('<', '>');
        if (eat(':')) {
          const typeStart = tok();
          while (!['eof', 'newline'].includes(tok().kind) && !is('=') && !is(';')) bump();
          if (tok() !== typeStart) type = compactSlice(text, typeStart.offset, prevTok().endOffset);
        }
      }
      const endTok = skipToStatementEnd();
      const signature = compactSlice(text, declStart.offset, endTok.endOffset);
      let entryType = null;
      if (kw === 'registry') {
        const colonIdx = signature.indexOf(':');
        if (colonIdx >= 0) entryType = signature.slice(colonIdx + 1).trim();
      }
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: kw,
        entryType,
        type,
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children: [],
      });
      continue;
    }

    // 6. define
    if (kw === 'define') {
      const namePath = parsePath();
      const name = namePath ? namePath.text : '<define>';
      const endTok = skipToStatementEnd();
      const signature = compactSlice(text, declStart.offset, endTok.endOffset);
      decls.push({
        name,
        shortName: namePath ? namePath.parts[namePath.parts.length - 1] : name,
        ownerType: namePath && namePath.parts.length >= 2 ? namePath.parts.slice(0, -1).join('.') : null,
        kind: 'define',
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: namePath ? namePath.range : makeRange(kwTok, kwTok),
        children: [],
      });
      continue;
    }

    // 7. generate
    if (kw === 'generate') {
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<generate>';
      let headerEnd = nameTok || kwTok;
      while (tok().kind !== 'eof' && tok().kind !== 'newline' && !is('{')) {
        headerEnd = bump();
      }
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      const bodyAnchors = [];
      let endTok = headerEnd;
      if (is('{')) {
        const blockInfo = parseBlockAndCollectAnchors(name, bodyAnchors, anchors);
        if (blockInfo) endTok = blockInfo.endTok;
      }
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: 'generate',
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children: bodyAnchors,
      });
      continue;
    }

    // 8. fn / task / action
    if (kw === 'fn' || kw === 'task' || kw === 'action') {
      const namePath = parsePath();
      const name = namePath ? namePath.text : '<anonymous>';
      let headerEnd = namePath ? namePath.endTok : kwTok;
      // Scan signature until `{` or newline (for extern fn)
      while (tok().kind !== 'eof' && !is('{')) {
        if (tok().kind === 'newline') {
          if (external) break;
          // Look ahead: if next non-newline is top-level starter or eof, stop (incomplete decl)
          let la = 1;
          while (tok(la).kind === 'newline') la += 1;
          if (tok(la).kind === 'eof' || (tok(la).kind === 'ident' && (TOP_LEVEL_STARTERS.has(tok(la).value) || tok(la + 1).kind === 'ident'))) {
            break;
          }
          bump();
          continue;
        }
        if (is('(')) {
          const b = skipBalanced('(', ')');
          if (b) headerEnd = b.endTok;
        } else if (is('<')) {
          const b = skipBalanced('<', '>');
          if (b) headerEnd = b.endTok;
        } else {
          headerEnd = bump();
        }
      }
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      const bodyAnchors = [];
      let endTok = headerEnd;
      if (!external && is('{')) {
        const blockInfo = parseBlockAndCollectAnchors(name, bodyAnchors, anchors);
        if (blockInfo) endTok = blockInfo.endTok;
      } else {
        eat(';');
      }
      decls.push({
        name,
        shortName: namePath ? namePath.parts[namePath.parts.length - 1] : name,
        ownerType: namePath && namePath.parts.length >= 2 ? namePath.parts.slice(0, -1).join('.') : null,
        kind: kw,
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, endTok),
        selectionRange: namePath ? namePath.range : makeRange(kwTok, kwTok),
        children: bodyAnchors,
      });
      continue;
    }

    // 9. extend Target { ... }
    if (kw === 'extend') {
      const targetPath = parsePath();
      const targetName = targetPath ? targetPath.text : '<extend>';
      const headerEnd = targetPath ? targetPath.endTok : kwTok;
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      let children = [];
      let endTok = headerEnd;
      if (is('{')) {
        const parsed = parseExtendMembers(targetName);
        children = parsed.children;
        endTok = parsed.endTok;
      } else {
        endTok = skipToStatementEnd();
      }
      decls.push({
        name: targetName,
        shortName: targetPath ? targetPath.parts[targetPath.parts.length - 1] : targetName,
        ownerType: null,
        kind: 'extend',
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: targetName,
        range: makeRange(declStart, endTok),
        selectionRange: targetPath ? targetPath.range : makeRange(kwTok, kwTok),
        children,
      });
      continue;
    }

    // 10. patch name [when ...] on target [at ...] { ... }
    if (kw === 'patch') {
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<patch>';
      let targetName = null;
      let targetRange = null;
      const bodyAnchors = [];
      let selectorStart = null;
      let headerEnd = nameTok || kwTok;
      while (tok().kind !== 'eof' && tok().kind !== 'newline' && !is('{')) {
        // when 的锚点归补丁所有，at 后的锚点引用属于目标声明。
        if (!targetName && collectAnchor(name, bodyAnchors, anchors)) {
          headerEnd = prevTok();
          continue;
        }
        if (!targetName && eat('on')) {
          const tp = parsePath();
          if (tp) {
            targetName = tp.text;
            targetRange = tp.range;
            headerEnd = tp.endTok;
            continue;
          }
        }
        if (targetName && !selectorStart && is('at')) selectorStart = tok();
        headerEnd = bump();
      }
      const selectorRange = selectorStart ? {
        start: { line: selectorStart.line, character: selectorStart.col },
        end: { line: tok().line, character: tok().col },
      } : null;
      const signature = compactSlice(text, declStart.offset, headerEnd.endOffset);
      let endTok = headerEnd;
      if (is('{')) {
        const blockInfo = parseBlockAndCollectAnchors(name, bodyAnchors, anchors);
        if (blockInfo) endTok = blockInfo.endTok;
      }
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: 'patch',
        signature,
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: targetName,
        targetRange,
        selectorRange,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children: bodyAnchors,
      });
      continue;
    }

    // 11. form name for Registry { clause: field }
    if (kw === 'form') {
      const nameTok = tok().kind === 'ident' ? bump() : null;
      const name = nameTok ? nameTok.value : '<form>';
      eat('for');
      const registry = parsePath();
      const children = [];
      if (eat('{')) {
        while (tok().kind !== 'eof' && !is('}')) {
          const clauseTok = bump();
          if (clauseTok.kind !== 'ident' || !eat(':') || tok().kind !== 'ident') continue;
          const fieldTok = bump();
          children.push({
            name: clauseTok.value,
            kind: 'clause',
            type: fieldTok.value,
            signature: `${clauseTok.value}: ${fieldTok.value}`,
            doc: extractDoc(docComments, clauseTok.line),
            parentName: name,
            moduleName,
            domain,
            range: makeRange(clauseTok, fieldTok),
            selectionRange: makeRange(clauseTok, clauseTok),
            children: [],
          });
        }
        eat('}');
      }
      const endTok = prevTok();
      decls.push({
        name,
        shortName: name,
        ownerType: null,
        kind: 'form',
        signature: compactSlice(text, declStart.offset, endTok.endOffset),
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: registry ? registry.text : null,
        range: makeRange(declStart, endTok),
        selectionRange: nameTok ? makeRange(nameTok, nameTok) : makeRange(kwTok, kwTok),
        children,
      });
      continue;
    }

    // 12. 用库的声明形式写的条目：`形式名 名字 ...`，可以带函数体
    if (tok().kind === 'ident') {
      const nameTok = bump();
      let headerEnd = nameTok;
      while (!['eof', 'newline'].includes(tok().kind) && !is('{') && !is('}') && !is(';')) {
        headerEnd = bump();
      }
      const bodyAnchors = [];
      const block = parseBlockAndCollectAnchors(nameTok.value, bodyAnchors, anchors);
      decls.push({
        name: nameTok.value,
        shortName: nameTok.value,
        ownerType: null,
        kind: 'entry',
        form: kw,
        hasBody: block !== null,
        signature: compactSlice(text, declStart.offset, headerEnd.endOffset),
        moduleName,
        domain,
        doc,
        was: wasPath,
        external,
        private: isPrivate,
        target: null,
        range: makeRange(declStart, block ? block.endTok : headerEnd),
        selectionRange: makeRange(nameTok, nameTok),
        children: bodyAnchors,
      });
      continue;
    }

    // Unknown top-level token: recover to next line
    skipToStatementEnd();
  }

  const parsed = {
    filePath: normalizedPath,
    text,
    lines,
    moduleName,
    domain,
    uses,
    decls,
    anchors,
    tokens,
  };
  if (standalone) {
    const modules = new Map([[moduleName, [parsed]]]);
    classifyRecords(parsed, bindings(parsed, modules), modules);
  }
  return parsed;
}

function positionInRange(line, character, range) {
  if (!range) return false;
  if (line < range.start.line || line > range.end.line) return false;
  if (line === range.start.line && character < range.start.character) return false;
  if (line === range.end.line && character > range.end.character) return false;
  return true;
}

/**
 * 在行文本中根据 UTF-16 光标列号提取所在标识符、完整点分路径以及是否以 `#` 开头。
 */
function getCursorContext(doc, line, character) {
  const lineText = doc.lines[line] ?? '';
  const col = Math.max(0, Math.min(character, lineText.length));

  // Check if cursor is on or right after `#anchor`
  // Scan identifier around col
  function isIdentAt(pos) {
    if (pos < 0 || pos >= lineText.length) return false;
    const ch = lineText[pos];
    return IDENT_CONT_RE.test(ch);
  }

  // Handle `#` cursor directly on `#`
  if (col < lineText.length && lineText[col] === '#') {
    let p = col + 1;
    while (p < lineText.length && (lineText[p] === ' ' || lineText[p] === '\t')) p += 1;
    let end = p;
    while (end < lineText.length && isIdentAt(end)) end += 1;
    if (end > p) {
      return {
        isAnchor: true,
        anchorName: lineText.slice(p, end),
        word: `#${lineText.slice(p, end)}`,
        chain: [],
        segmentIndex: -1,
        range: { start: { line, character: col }, end: { line, character: end } },
        lineText,
        col,
      };
    }
  }

  let start = col;
  while (start > 0 && isIdentAt(start - 1)) start -= 1;
  let end = col;
  while (end < lineText.length && isIdentAt(end)) end += 1;

  // If cursor was right after an ident (e.g. end of word), still allow start < end
  const word = lineText.slice(start, end);
  if (!word) {
    return { isAnchor: false, anchorName: null, word: '', chain: [], segmentIndex: -1, range: null, lineText, col };
  }

  // Check if preceded by `#` (possibly with spaces/tabs)
  let before = start - 1;
  while (before >= 0 && (lineText[before] === ' ' || lineText[before] === '\t')) before -= 1;
  if (before >= 0 && lineText[before] === '#') {
    return {
      isAnchor: true,
      anchorName: word,
      word: `#${word}`,
      chain: [],
      segmentIndex: -1,
      range: { start: { line, character: before }, end: { line, character: end } },
      lineText,
      col,
    };
  }

  // Expand dotted chain left & right
  let chainStart = start;
  while (chainStart > 0) {
    let p = chainStart - 1;
    while (p >= 0 && lineText[p] === ' ') p -= 1;
    if (p >= 0 && lineText[p] === '.') {
      p -= 1;
      while (p >= 0 && lineText[p] === ' ') p -= 1;
      const segEnd = p + 1;
      while (p >= 0 && isIdentAt(p)) p -= 1;
      if (p + 1 < segEnd) {
        chainStart = p + 1;
        continue;
      }
    }
    break;
  }

  let chainEnd = end;
  while (chainEnd < lineText.length) {
    let p = chainEnd;
    while (p < lineText.length && lineText[p] === ' ') p += 1;
    if (p < lineText.length && lineText[p] === '.') {
      p += 1;
      while (p < lineText.length && lineText[p] === ' ') p += 1;
      const segStart = p;
      while (p < lineText.length && isIdentAt(p)) p += 1;
      if (p > segStart) {
        chainEnd = p;
        continue;
      }
    }
    break;
  }

  const chainSlice = lineText.slice(chainStart, chainEnd);
  const rawSegments = [];
  const segRegex = /[\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*/gu;
  let m;
  let segmentIndex = -1;
  while ((m = segRegex.exec(chainSlice)) !== null) {
    const absStart = chainStart + m.index;
    const absEnd = absStart + m[0].length;
    if (absStart === start && absEnd === end) {
      segmentIndex = rawSegments.length;
    }
    rawSegments.push({ text: m[0], start: absStart, end: absEnd });
  }

  return {
    isAnchor: false,
    anchorName: null,
    word,
    chain: rawSegments.map(s => s.text),
    segments: rawSegments,
    segmentIndex,
    range: { start: { line, character: start }, end: { line, character: end } },
    lineText,
    col,
  };
}

function stripTypeName(typeStr) {
  if (!typeStr) return null;
  let s = typeStr.trim();
  s = s.replace(/^(?:inout|ref|own)\s+/, '');
  s = s.replace(/\?+$/, '').trim();
  if (s.startsWith('[') && s.endsWith(']')) return 'Array';
  const lt = s.indexOf('<');
  if (lt >= 0) s = s.slice(0, lt).trim();
  const parts = s.split('.');
  return parts[parts.length - 1] || null;
}

class WorkspaceIndex {
  constructor() {
    this.documents = new Map(); // absPath -> ParsedDoc
    this.modules = new Map();
    this.scopes = new Map();
  }

  updateDocument(filePath, text) {
    const abs = path.resolve(filePath);
    const parsed = parseDocument(abs, text, false);
    this.removeDocument(abs);
    this.documents.set(abs, parsed);
    if (!this.modules.has(parsed.moduleName)) this.modules.set(parsed.moduleName, []);
    this.modules.get(parsed.moduleName).push(parsed);
    this.scopes.clear();
    this._scope(parsed);
    return parsed;
  }

  removeDocument(filePath) {
    const abs = path.resolve(filePath);
    const previous = this.documents.get(abs);
    if (!previous) return false;
    const files = this.modules.get(previous.moduleName);
    files.splice(files.indexOf(previous), 1);
    if (!files.length) this.modules.delete(previous.moduleName);
    this.scopes.clear();
    return this.documents.delete(abs);
  }

  getDocument(filePath) {
    const doc = this.documents.get(path.resolve(filePath));
    if (doc) this._scope(doc);
    return doc || null;
  }

  _scope(doc) {
    if (!this.scopes.has(doc)) {
      const scope = bindings(doc, this.modules);
      classifyRecords(doc, scope, this.modules);
      this.scopes.set(doc, scope);
    }
    return this.scopes.get(doc);
  }

  scanDirectory(rootDir) {
    const root = path.resolve(rootDir);
    let count = 0;
    const walk = dir => {
      let entries;
      try {
        entries = fs.readdirSync(dir, { withFileTypes: true });
      } catch {
        return;
      }
      for (const entry of entries) {
        if (entry.isDirectory()) {
          if (IGNORED_DIRS.has(entry.name)) continue;
          walk(path.join(dir, entry.name));
        } else if (entry.isFile() && entry.name.endsWith('.fox')) {
          const full = path.join(dir, entry.name);
          try {
            const text = fs.readFileSync(full, 'utf8');
            this.updateDocument(full, text);
            count += 1;
          } catch {
            // Skip unreadable files
          }
        }
      }
    };
    walk(root);
    return count;
  }

  getDocumentSymbols(filePath) {
    const doc = this.getDocument(filePath);
    if (!doc) return [];
    const mapNode = sym => ({
      name: sym.name,
      detail: sym.kind === 'field' || sym.kind === 'clause' ? (sym.type || '') : (sym.was ? `was ${sym.was}` : sym.form || sym.role || sym.kind),
      kind: sym.kind,
      form: sym.form,
      hasBody: sym.hasBody,
      role: sym.role,
      signature: sym.signature,
      doc: sym.doc,
      range: sym.range,
      selectionRange: sym.selectionRange,
      children: (sym.children || []).map(mapNode),
    });
    return doc.decls.map(mapNode);
  }

  _docsInModule(moduleName) {
    return this.modules.get(moduleName) || [];
  }

  _visibleModuleNames(doc) {
    const ordered = [];
    const seen = new Set();
    const add = m => {
      if (m && !seen.has(m)) {
        seen.add(m);
        ordered.push(m);
      }
    };
    add(doc.moduleName);
    for (const u of doc.uses) {
      if (u.kind === 'all' || u.kind === 'some') {
        add(u.path);
      } else if (u.kind === 'itself') {
        add(u.path);
        if (u.parts.length >= 2) {
          add(u.parts.slice(0, -1).join('.'));
        }
      }
    }
    add('std.core');
    return ordered;
  }

  _collectLocalTypes(doc, line) {
    const env = new Map();
    // Find enclosing declaration
    const enclosing = doc.decls.find(d => line >= d.range.start.line && line <= d.range.end.line);
    if (!enclosing) return env;

    // 1. Parse parameters from signature (e.g. `fn attach(key: i32, encoding: Id<Encodings>)`)
    const sigMatch = /\(([^)]*)\)/.exec(enclosing.signature || '');
    if (sigMatch) {
      for (const rawParam of sigMatch[1].split(',')) {
        const pm = /^\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*:\s*([^=]+)/u.exec(rawParam);
        if (pm) {
          const t = stripTypeName(pm[2]);
          if (t) env.set(pm[1], t);
        }
      }
    }

    // 2. Scan lines from enclosing start up to current line for simple bindings
    const startLine = enclosing.range.start.line;
    const endLine = Math.min(line, enclosing.range.end.line);
    for (let l = startLine; l <= endLine; l++) {
      const text = doc.lines[l] || '';

      // `let x: Type = ...` or `var x: Type = ...`
      let m = /\b(?:let|var)\s+([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*:\s*([^=\n]+)/u.exec(text);
      if (m) {
        const t = stripTypeName(m[2]);
        if (t) env.set(m[1], t);
      }

      // `let x = Type { ... }`
      m = /\b(?:let|var)\s+([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*=\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*\{/u.exec(text);
      if (m) env.set(m[1], m[2]);

      // `let x = Registry[k]`
      m = /\b(?:let|var)\s+([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*=\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*\[/u.exec(text);
      if (m) {
        const regDefs = this._findDeclByName(doc, m[2]);
        const reg = regDefs.find(r => r.symbol.kind === 'registry' && r.symbol.entryType);
        if (reg) {
          const t = stripTypeName(reg.symbol.entryType);
          if (t) env.set(m[1], t);
        } else {
          // `let channel = id[Channel]?` or `alias store = id[Store]?`
          const comp = this._findDeclByName(doc, text.slice(m.index).match(/\[\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*\]/u)?.[1] || '');
          if (comp.length) env.set(m[1], comp[0].symbol.name);
        }
      }

      // `alias x = id[Comp]?` or `let x = id[Comp]?`
      m = /\b(?:let|var|alias)\s+([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*=\s*[\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*\s*\[\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*\]/u.exec(text);
      if (m) {
        const comp = this._findDeclByName(doc, m[2]).find(r => ['struct', 'unique struct'].includes(r.symbol.kind));
        if (comp) env.set(m[1], comp.symbol.name);
      }

      // `alias x = 模块状态` 或其字段
      m = /\balias\s+([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*=\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_.]*)\s*(?:\/\/.*)?$/u.exec(text);
      if (m) {
        const t = this._typeOfChain(doc, env, m[2].split('.'));
        if (t) env.set(m[1], t);
      }

      // `for (a, b, c) in query2::<CompA, &CompB>()`；`not C` 只筛选，不产生元组项
      m = /\bfor\s*\(([^()]+)\)\s+in\s+query[1-4]\s*::\s*<([^>]+)>/u.exec(text);
      if (m) {
        const vars = m[1].split(',').map(s => s.trim());
        const comps = m[2]
          .split(',')
          .map(s => s.trim())
          .filter(s => s && !/^not\s/.test(s))
          .map(s => stripTypeName(s.replace(/^&\s*/, '')));
        if (vars[0] && vars[0] !== '_') env.set(vars[0], 'Entity');
        for (let k = 0; k < comps.length; k++) {
          const v = vars[k + 1];
          if (v && v !== '_') env.set(v, comps[k]);
        }
      }

      // `for cmd in inputs::<Command>()` / `for ev in events::<MyEvent>()`
      m = /\bfor\s+([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s+in\s+(?:inputs|events)\s*::\s*<\s*([\p{Alphabetic}_][\p{Alphabetic}\p{N}_.]*)\s*>/u.exec(text);
      if (m) {
        env.set(m[1], stripTypeName(m[2]));
      }
    }

    return env;
  }

  /** 点分路径开头的局部变量或模块状态：它的类型，以及用掉了几段路径。 */
  _chainHead(doc, localTypes, parts) {
    if (localTypes.has(parts[0])) return { type: localTypes.get(parts[0]), used: 1 };
    const state = this._findDeclByName(doc, parts[0]).find(r => r.symbol.kind === 'var');
    if (state) return { type: stripTypeName(state.symbol.type), used: 1 };
    for (let split = parts.length - 1; split >= 1; split--) {
      const docs = this._docsInModule(parts.slice(0, split).join('.'));
      const hit = this._findDeclInDocs(doc, docs, parts[split]).find(r => r.symbol.kind === 'var');
      if (hit) return { type: stripTypeName(hit.symbol.type), used: split + 1 };
    }
    return { type: null, used: 0 };
  }

  /** 沿字段走完整条路径后的类型。 */
  _typeOfChain(doc, localTypes, parts) {
    let { type, used } = this._chainHead(doc, localTypes, parts);
    for (let idx = used; type && idx < parts.length; idx++) {
      const mems = this._findMembersOfType(doc, type, parts[idx]);
      type = mems[0]?.symbol?.type ? stripTypeName(mems[0].symbol.type) : null;
    }
    return type;
  }

  _findDeclInDocs(doc, docs, name, edit = false) {
    const results = [];
    for (const d of docs) {
      for (const decl of d.decls) {
        if (!edit && decl.private && decl.moduleName !== doc.moduleName) continue;
        if (decl.kind === 'extend') continue;
        if (decl.name === name) {
          results.push({ filePath: d.filePath, range: decl.range, selectionRange: decl.selectionRange, symbol: decl });
        }
      }
    }
    return results;
  }

  _findDeclByName(doc, name) {
    const scope = this._scope(doc);
    if (scope.names.has(name)) return this._findDeclInDocs(doc, this._docsInModule(scope.names.get(name)), name);
    if (scope.aliases.has(name)) return [];
    // 不完整文件仍可全工作区搜索，未引入的调度库不充当内建声明。
    const other = Array.from(this.documents.values()).filter(d => d.moduleName !== RUNNER);
    return this._findDeclInDocs(doc, other, name);
  }

  _findMembersOfType(doc, typeName, memberName = null) {
    const results = [];
    const seen = new Set();
    const push = item => {
      const key = `${item.filePath}:${item.selectionRange.start.line}:${item.selectionRange.start.character}:${item.symbol.name}`;
      if (!seen.has(key)) {
        seen.add(key);
        results.push(item);
      }
    };

    const allDocs = Array.from(this.documents.values());
    const visibleMods = new Set(this._visibleModuleNames(doc));
    const orderedDocs = [
      ...allDocs.filter(d => d.filePath === doc.filePath),
      ...allDocs.filter(d => d.filePath !== doc.filePath && visibleMods.has(d.moduleName)),
      ...allDocs.filter(d => d.filePath !== doc.filePath && !visibleMods.has(d.moduleName)),
    ];

    for (const d of orderedDocs) {
      for (const decl of d.decls) {
        if (decl.private && decl.moduleName !== doc.moduleName) continue;
        // Record fields / Enum variants / Interface methods & assoc types
        if (decl.name === typeName && ['struct', 'unique struct', 'enum', 'interface', 'extend'].includes(decl.kind)) {
          for (const child of decl.children || []) {
            if (!memberName || child.name === memberName) {
              push({ filePath: d.filePath, range: child.range, selectionRange: child.selectionRange, symbol: child });
            }
          }
        }
        // Top-level dotted function `Type.method` (e.g. `Color.rgb`, `Array.first`)
        if ((decl.kind === 'fn' || decl.kind === 'task' || decl.kind === 'action') && decl.ownerType === typeName) {
          if (!memberName || decl.shortName === memberName) {
            push({ filePath: d.filePath, range: decl.range, selectionRange: decl.selectionRange, symbol: decl });
          }
        }
        // `impl Iface for Type { ... }`
        if (decl.kind === 'impl' && stripTypeName(decl.forType) === typeName) {
          for (const child of decl.children || []) {
            if (!memberName || child.name === memberName) {
              push({ filePath: d.filePath, range: child.range, selectionRange: child.selectionRange, symbol: child });
            }
          }
        }
      }
    }
    return results;
  }

  _resolveQualifiedPath(doc, parts, edit = false) {
    if (!parts || parts.length === 0) return [];
    const full = parts.join('.');
    const alias = this._scope(doc).aliases.get(parts[0]);
    if (alias && parts.length > 1) {
      // 内部声明可用完整地址修改，导入短名不能代替完整模块名。
      return this._findDeclInDocs(doc, this._docsInModule(alias), parts.slice(1).join('.'), edit && alias === parts[0]);
    }

    // 1. Direct dotted declaration in visible/all docs (e.g. `Color.rgb`, `Array.first`, `Items.key`)
    const direct = this._findDeclByName(doc, full);
    if (direct.length) return direct;

    // 2. Module-qualified: split into modulePrefix + symbolName (e.g. `stream.commands.attach` or `std.shell.SaveSlot` or `wgpu.gfx.Color.rgb`)
    for (let split = parts.length - 1; split >= 1; split--) {
      const modPrefix = parts.slice(0, split).join('.');
      const symRest = parts.slice(split).join('.');
      const modDocs = this._docsInModule(modPrefix);
      if (modDocs.length) {
        const hits = this._findDeclInDocs(doc, modDocs, symRest, edit);
        if (hits.length) return hits;
        // Could also be `mod.Type.member`
        if (parts.length - split === 2) {
          const typeName = parts[split];
          const memberName = parts[split + 1];
          const memberHits = [];
          for (const d of modDocs) {
            for (const decl of d.decls) {
              if (decl.private && decl.moduleName !== doc.moduleName) continue;
              if (decl.name === typeName) {
                for (const c of decl.children || []) {
                  if (c.name === memberName) {
                    memberHits.push({ filePath: d.filePath, range: c.range, selectionRange: c.selectionRange, symbol: c });
                  }
                }
              }
            }
          }
          if (memberHits.length) return memberHits;
        }
      }
    }

    // 3. `Type.member` (Enum.Variant, Struct.field, Interface.method, impl method)
    if (parts.length === 2) {
      const memberHits = this._findMembersOfType(doc, parts[0], parts[1]);
      if (memberHits.length) return memberHits;
    }

    return [];
  }

  _selectorAt(doc, line, character) {
    const patch = doc.decls.find(d => positionInRange(line, character, d.selectorRange));
    if (!patch) return null;
    const prefix = doc.lines[line].slice(patch.selectorRange.start.character, character);
    const named = /(?:^at|>)\s*(call|match)\s+(?:[\p{Alphabetic}\p{N}_]+\s*\.\s*)*[\p{Alphabetic}\p{N}_]*$/u.exec(prefix);
    return {
      targets: this._resolveQualifiedPath(doc, patch.target.split('.'), true),
      kind: named?.[1],
    };
  }

  _anchors(doc, selector) {
    if (!selector) return doc.anchors.map(symbol => ({ filePath: doc.filePath, symbol }));
    return selector.targets.flatMap(({ filePath, symbol }) =>
      (symbol.children || []).filter(c => c.kind === 'anchor').map(symbol => ({ filePath, symbol })));
  }

  findDefinitions(filePath, line, character) {
    const doc = this.getDocument(filePath);
    if (!doc) return [];

    const ctx = getCursorContext(doc, line, character);
    if (!ctx.word) return [];
    const selector = this._selectorAt(doc, line, character);

    // 选择器中的锚点只属于目标声明。通知体里的锚点是本层的新定义。
    if (ctx.isAnchor && ctx.anchorName) {
      return this._anchors(doc, selector)
        .filter(({ symbol }) => symbol.anchorName === ctx.anchorName &&
          (selector || positionInRange(line, character, symbol.range)))
        .map(({ filePath, symbol }) => ({ filePath, symbol, range: symbol.range, selectionRange: symbol.selectionRange }));
    }

    // call 和 match 从被选中的定义解析，通知体仍使用补丁模块。
    if (selector?.kind) {
      return selector.targets.flatMap(({ filePath }) => {
        const host = this.getDocument(filePath);
        if (ctx.chain.length === 1 && !this._scope(host).names.has(ctx.word)) return [];
        return this._resolveQualifiedPath(host, ctx.chain);
      }).filter(({ symbol }) => selector.kind === 'match' ? symbol.kind === 'enum'
        : ['fn', 'task', 'action', 'method'].includes(symbol.kind));
    }

    // 2. Dotted chain up to cursor segment
    const prefixChain = ctx.segmentIndex >= 0 ? ctx.chain.slice(0, ctx.segmentIndex + 1) : [ctx.word];

    // If inside `patch ... on <target>` header and cursor is on target path
    const patchDecl = doc.decls.find(
      d => d.kind === 'patch' && d.targetRange && positionInRange(line, character, d.targetRange)
    );
    if (patchDecl && patchDecl.target) {
      const targetHits = this._resolveQualifiedPath(doc, patchDecl.target.split('.'), true);
      if (targetHits.length) return targetHits;
    }

    // If chain has multiple parts (e.g. `a.b.Sym`, `Type.method`, `Enum.Variant`, `var.field`, `metrics.credit`)
    if (prefixChain.length >= 2) {
      const qualified = this._resolveQualifiedPath(doc, prefixChain);
      if (qualified.length) return qualified;
      const prefix = prefixChain.slice(0, -1).join('.');
      if (this._scope(doc).aliases.has(prefix) || prefix === RUNNER) return [];

      // Try local variable type inference for receiver `prefixChain[0]` or chained fields
      const localTypes = this._collectLocalTypes(doc, line);
      const owner = this._typeOfChain(doc, localTypes, prefixChain.slice(0, -1));
      if (owner) {
        const mems = this._findMembersOfType(doc, owner, prefixChain[prefixChain.length - 1]);
        if (mems.length) return mems;
      }

      // Fallback: find any field or method named `ctx.word` in visible modules
      const memberFallback = [];
      const visibleMods = new Set(this._visibleModuleNames(doc));
      for (const d of this.documents.values()) {
        if (!visibleMods.has(d.moduleName) && d.filePath !== doc.filePath) continue;
        for (const decl of d.decls) {
          if (decl.private && decl.moduleName !== doc.moduleName) continue;
          if (decl.shortName === ctx.word && decl.ownerType) {
            memberFallback.push({ filePath: d.filePath, range: decl.range, selectionRange: decl.selectionRange, symbol: decl });
          }
          for (const c of decl.children || []) {
            if (c.name === ctx.word && (c.kind === 'field' || c.kind === 'method' || c.kind === 'variant')) {
              memberFallback.push({ filePath: d.filePath, range: c.range, selectionRange: c.selectionRange, symbol: c });
            }
          }
        }
      }
      if (memberFallback.length) return memberFallback;
    }

    // 3. Single identifier: check if cursor is on a record literal field name (`Type { field: ... }`)
    const afterWord = ctx.lineText.slice(ctx.range.end.character);
    if (/^\s*:/.test(afterWord)) {
      const beforeWord = ctx.lineText.slice(0, ctx.range.start.character);
      const recMatch = /([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)\s*\{[^{}]*$/u.exec(beforeWord);
      if (recMatch) {
        const fieldHits = this._findMembersOfType(doc, recMatch[1], ctx.word);
        if (fieldHits.length) return fieldHits;
      }
    }

    // 4. Single identifier: direct declaration lookup
    const declHits = this._findDeclByName(doc, ctx.word);
    if (declHits.length) return declHits;

    // 5. Check if cursor is directly on a child symbol declaration in current file
    for (const decl of doc.decls) {
      for (const child of decl.children || []) {
        if (child.name === ctx.word && positionInRange(line, character, child.selectionRange)) {
          return [{ filePath: doc.filePath, range: child.range, selectionRange: child.selectionRange, symbol: child }];
        }
      }
    }

    return [];
  }

  getHover(filePath, line, character) {
    const doc = this.getDocument(filePath);
    if (!doc) return null;

    const ctx = getCursorContext(doc, line, character);
    if (!ctx.word) return null;

    // 1. Check built-ins when cursor is on standalone built-in type or value (not after a dot unless Self)
    const isMemberAccess = ctx.segmentIndex > 0;
    const defs = this.findDefinitions(filePath, line, character);

    if (defs.length > 0) {
      const target = defs[0];
      const sym = target.symbol;
      const parts = [];
      parts.push('```fx\n' + (sym.signature || sym.name) + '\n```');

      const meta = [];
      if (sym.parentName) meta.push(`所属 \`${sym.parentName}\``);
      if (sym.moduleName) meta.push(`模块 \`${sym.moduleName}\``);
      if (sym.domain) meta.push(`域 \`${sym.domain}\``);
      if (sym.was) meta.push(`旧名 \`${sym.was}\``);
      if (meta.length) parts.push(meta.join(' · '));

      if (sym.doc) {
        parts.push(sym.doc);
      }
      return { contents: parts.join('\n\n'), range: ctx.range };
    }

    const scope = this._scope(doc);
    const qualifier = ctx.chain.slice(0, ctx.segmentIndex);
    const owner = !isMemberAccess ? scope.names.get(ctx.word)
      : qualifier.length === 1 ? scope.aliases.get(qualifier[0]) : qualifier.join('.');
    if (scope.fallback && owner === RUNNER && RUNNER_FALLBACK.has(ctx.word)) {
      const info = RUNNER_FALLBACK.get(ctx.word);
      return { contents: `\`\`\`fx\n${info.sig}\n\`\`\`\n\n${info.doc}`, range: ctx.range };
    }
    if (!isMemberAccess) {
      if (BUILTIN_TYPES.has(ctx.word)) {
        const info = BUILTIN_TYPES.get(ctx.word);
        return {
          contents: `\`\`\`fx\n${info.sig}\n\`\`\`\n\n${info.doc}`,
          range: ctx.range,
        };
      }
      if (BUILTIN_VALUES.has(ctx.word)) {
        const info = BUILTIN_VALUES.get(ctx.word);
        return {
          contents: `\`\`\`fx\n${info.sig}\n\`\`\`\n\n${info.doc}`,
          range: ctx.range,
        };
      }
    }

    return null;
  }

  getCompletions(filePath, line, character) {
    let doc = this.getDocument(filePath);
    if (!doc) return [];

    const lineText = doc.lines[line] ?? '';
    const before = lineText.slice(0, Math.max(0, Math.min(character, lineText.length)));
    const selector = this._selectorAt(doc, line, character);
    if (selector?.kind) {
      if (selector.targets.length !== 1) return [];
      doc = this.getDocument(selector.targets[0].filePath);
    }

    const items = [];
    const seen = new Set();
    const scope = this._scope(doc);
    const push = item => {
      if (selector?.kind && item.kind !== 'module') {
        if (selector.kind === 'match' ? item.kind !== 'enum' : !['function', 'method'].includes(item.kind)) return;
      }
      const key = `${item.kind}:${item.label}`;
      if (!seen.has(key)) {
        seen.add(key);
        items.push(item);
      }
    };
    const suggestRunner = (prefix, qualified) => {
      if (!scope.fallback) return;
      for (const [name, info] of RUNNER_FALLBACK) {
        if (!name.startsWith(prefix) || (!qualified && scope.names.get(name) !== RUNNER)) continue;
        push({ label: name, kind: name === 'Entity' ? 'type' : 'function',
          detail: info.sig, documentation: info.doc, insertText: name });
      }
    };

    // Context 1: After `#` -> anchors
    const hashMatch = /#[ \t]*([\p{Alphabetic}\p{N}_]*)$/u.exec(before);
    if (hashMatch) {
      const prefix = hashMatch[1];
      for (const { filePath, symbol: a } of this._anchors(doc, selector)) {
        if (!prefix || a.anchorName.startsWith(prefix)) {
          push({
            label: a.anchorName,
            kind: 'anchor',
            detail: `锚点 (${a.parentName || a.moduleName})`,
            documentation: a.doc || `位于 ${path.basename(filePath)}:${a.range.start.line + 1}`,
            insertText: a.anchorName,
          });
        }
      }
      return items;
    }

    // Context 2: After `at ` or `at ... > ` -> structure selector steps
    if (/\bat\s+[\p{Alphabetic}_]*$/u.test(before) || /\bat\b[^{]*>\s*[\p{Alphabetic}_]*$/u.test(before)) {
      const prefixMatch = /([\p{Alphabetic}_]*)$/u.exec(before);
      const prefix = prefixMatch ? prefixMatch[1] : '';
      for (const step of SELECTOR_STEPS) {
        if (!prefix || step.label.startsWith(prefix)) {
          push({
            label: step.label,
            kind: 'selector',
            detail: step.detail,
            documentation: step.doc,
            insertText: step.label,
          });
        }
      }
      return items;
    }

    // Context 3: After `.` -> struct fields / type methods / enum variants / module exports
    const dotMatch = /((?:[\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*\.)+)([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)?$/u.exec(before);
    if (dotMatch) {
      const qualifierParts = dotMatch[1].slice(0, -1).split('.');
      const qualifierStr = qualifierParts.join('.');
      const prefix = dotMatch[2] || '';

      const matchesPrefix = name => !prefix || name.startsWith(prefix);

      // 3a. Module prefix or imported module alias (e.g. `shell.` or `stream.data.`)
      const targetModName = scope.aliases.get(qualifierStr) ||
        (this._docsInModule(qualifierStr).length || qualifierStr === RUNNER ? qualifierStr : null);
      if (targetModName) {
        if (targetModName === RUNNER) suggestRunner(prefix, true);
        const editing = targetModName === qualifierStr && /\bon\s+$/.test(before.slice(0, dotMatch.index));
        for (const md of this._docsInModule(targetModName)) {
          this._scope(md);
          for (const decl of md.decls) {
            if (!editing && decl.private && md.moduleName !== doc.moduleName) continue;
            if (decl.kind === 'extend' || decl.kind === 'impl' || decl.ownerType) continue;
            if (matchesPrefix(decl.name)) {
              push({
                label: decl.name,
                kind: declKindToCompletionKind(decl),
                detail: decl.signature,
                documentation: decl.doc,
                insertText: decl.name,
              });
            }
          }
        }
      }
      // Also suggest sub-module segments for partial module paths (e.g. `std.` -> `core`, `shell`)
      const modPrefixDot = `${qualifierStr}.`;
      for (const d of this.documents.values()) {
        if (d.moduleName && d.moduleName.startsWith(modPrefixDot)) {
          const nextSeg = d.moduleName.slice(modPrefixDot.length).split('.')[0];
          if (nextSeg && matchesPrefix(nextSeg)) {
            push({
              label: nextSeg,
              kind: 'module',
              detail: `module ${qualifierStr}.${nextSeg}`,
              documentation: '',
              insertText: nextSeg,
            });
          }
        }
      }

      // 3b. Type name directly (e.g. `Command.`, `Color.`, `Array.`, `Channel.`)
      const lastQual = qualifierParts[qualifierParts.length - 1];
      for (const mem of this._findMembersOfType(doc, lastQual)) {
        const label = mem.symbol.shortName || mem.symbol.name;
        if (matchesPrefix(label)) {
          push({
            label,
            kind: declKindToCompletionKind(mem.symbol),
            detail: mem.symbol.signature,
            documentation: mem.symbol.doc,
            insertText: label,
          });
        }
      }

      // 3c. Local variable or module state receiver (e.g. `channel.`, `metrics.`)
      if (selector?.kind) return items;
      const localTypes = this._collectLocalTypes(doc, line);
      const curType = this._typeOfChain(doc, localTypes, qualifierParts);
      if (curType) {
        for (const mem of this._findMembersOfType(doc, curType)) {
          const label = mem.symbol.shortName || mem.symbol.name;
          if (matchesPrefix(label)) {
            push({
              label,
              kind: declKindToCompletionKind(mem.symbol),
              detail: mem.symbol.signature,
              documentation: mem.symbol.doc,
              insertText: label,
            });
          }
        }
      }

      return items;
    }

    // Context 4: General position -> keywords + built-in types/values + same-module & imported symbols
    const wordMatch = /([\p{Alphabetic}_][\p{Alphabetic}\p{N}_]*)$/u.exec(before);
    const prefix = wordMatch ? wordMatch[1] : '';
    const matchesPrefix = name => !prefix || name.startsWith(prefix);

    // Same-module & imported declarations
    const visibleMods = this._visibleModuleNames(doc);
    for (const modName of visibleMods) {
      for (const d of this._docsInModule(modName)) {
        this._scope(d);
        for (const decl of d.decls) {
          if (scope.names.get(decl.name) !== modName) continue;
          if (decl.private && d.moduleName !== doc.moduleName) continue;
          if (decl.kind === 'extend' || decl.kind === 'impl' || decl.ownerType) continue;
          if (matchesPrefix(decl.name)) {
            push({
              label: decl.name,
              kind: declKindToCompletionKind(decl),
              detail: decl.signature,
              documentation: decl.doc || (decl.moduleName ? `模块 ${decl.moduleName}` : ''),
              insertText: decl.name,
            });
          }
        }
      }
    }

    // Also include current doc decls even if moduleName is empty
    if (!doc.moduleName) {
      for (const decl of doc.decls) {
        if (decl.kind === 'extend' || decl.kind === 'impl' || decl.ownerType) continue;
        if (matchesPrefix(decl.name)) {
          push({
            label: decl.name,
            kind: declKindToCompletionKind(decl),
            detail: decl.signature,
            documentation: decl.doc,
            insertText: decl.name,
          });
        }
      }
    }

    // Imported module aliases (`use std.shell` -> `shell`)
    for (const [alias, moduleName] of scope.aliases) {
      if (matchesPrefix(alias)) {
        push({
          label: alias,
          kind: 'module',
          detail: `use ${moduleName}`,
          documentation: `导入模块 ${moduleName}`,
          insertText: alias,
        });
      }
    }
    suggestRunner(prefix, false);
    if (selector?.kind) return items;

    // Local variables in scope
    for (const [varName, varType] of this._collectLocalTypes(doc, line)) {
      if (matchesPrefix(varName)) {
        push({
          label: varName,
          kind: 'variable',
          detail: varType,
          documentation: `局部变量 \`${varName}: ${varType}\``,
          insertText: varName,
        });
      }
    }

    // Built-in types
    for (const [name, info] of BUILTIN_TYPES) {
      if (matchesPrefix(name)) {
        push({
          label: name,
          kind: 'type',
          detail: info.sig,
          documentation: info.doc,
          insertText: name,
        });
      }
    }

    // Built-in values/functions
    for (const [name, info] of BUILTIN_VALUES) {
      if (matchesPrefix(name)) {
        push({
          label: name,
          kind: name === 'host' || name === 'self' ? 'variable' : 'function',
          detail: info.sig,
          documentation: info.doc,
          insertText: name,
        });
      }
    }

    // Keywords
    for (const kw of KEYWORDS) {
      if (matchesPrefix(kw)) {
        push({
          label: kw,
          kind: 'keyword',
          detail: 'Faux 关键字',
          documentation: '',
          insertText: kw,
        });
      }
    }

    return items;
  }
}

function declKindToCompletionKind(symbol) {
  switch (symbol.kind) {
    case 'struct':
    case 'unique struct':
      return symbol.role === 'event' ? 'event' : 'struct';
    case 'enum':
      return 'enum';
    case 'interface':
      return 'interface';
    case 'fn':
    case 'task':
    case 'action':
    case 'generate':
      return 'function';
    case 'entry':
      return symbol.hasBody ? 'function' : 'constant';
    case 'form':
      return 'keyword';
    case 'method':
      return 'method';
    case 'field':
    case 'clause':
    case 'assoc_place':
      return 'field';
    case 'variant':
      return 'enumMember';
    case 'assoc_type':
      return 'type';
    case 'const':
    case 'define':
    case 'registry':
    case 'stage':
      return 'constant';
    case 'anchor':
      return 'anchor';
    default:
      return 'variable';
  }
}

module.exports = {
  tokenize,
  parseDocument,
  WorkspaceIndex,
  BUILTIN_TYPES,
  BUILTIN_VALUES,
  SELECTOR_STEPS,
  KEYWORDS,
};
