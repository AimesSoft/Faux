'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const { tokenize, parseDocument, WorkspaceIndex } = require('./indexer');
const { inputs, messages, columns, checkProjectWithOverrides } = require('./check');
const { createProviders } = require('./providers');

const VSCODE_DIR = __dirname;
const REPO_ROOT = path.resolve(VSCODE_DIR, '../..');

function resolveFauxcPath() {
  const exe = process.platform === 'win32' ? '.exe' : '';
  const roots = [path.join(REPO_ROOT, 'compiler/target')];
  if (process.env.CARGO_TARGET_DIR) roots.unshift(path.resolve(process.env.CARGO_TARGET_DIR));
  const candidates = roots.flatMap(root => ['release', 'debug'].map(profile =>
    path.join(root, profile, `fauxc${exe}`)));
  if (exe) {
    candidates.push(path.join(REPO_ROOT, 'compiler/target/release/fauxc'));
  }
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return candidate;
  }
  return candidates[0];
}

function resolvePythonCommand() {
  const candidates =
    process.platform === 'win32'
      ? [
          ['py', ['-3']],
          ['python3', []],
          ['python', []],
        ]
      : [
          ['python3', []],
          ['python', []],
        ];

  if (process.platform === 'win32') {
    const localPrograms = path.join(
      process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local'),
      'Programs',
      'Python'
    );
    for (const baseDir of [localPrograms, 'C:\\']) {
      try {
        const entries = fs
          .readdirSync(baseDir, { withFileTypes: true })
          .filter(d => d.isDirectory() && /^Python3\d+$/i.test(d.name))
          .map(d => path.join(baseDir, d.name, 'python.exe'))
          .sort()
          .reverse();
        for (const exe of entries) {
          if (fs.existsSync(exe)) candidates.push([exe, []]);
        }
      } catch {
        // ignore missing directory
      }
    }
  }

  for (const [cmd, prefixArgs] of candidates) {
    try {
      const out = execFileSync(cmd, [...prefixArgs, '-c', 'import sys, zipfile; print(sys.version_info[0])'], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'ignore'],
        windowsHide: true,
      }).trim();
      if (out === '3') return { cmd, prefixArgs };
    } catch {
      // try next candidate
    }
  }
  throw new Error('未找到可用的 Python 3 解释器以运行 package.py 测试');
}

const FAUXC_PATH = resolveFauxcPath();

function assertIncludes(list, predicate, msg) {
  assert.ok(list.some(predicate), msg);
}

async function testStaticAssets() {
  // 1. package.json
  const pkg = JSON.parse(fs.readFileSync(path.join(VSCODE_DIR, 'package.json'), 'utf8'));
  const props = pkg.contributes.configuration.properties;
  assert.equal(props['faux.compilerPath'].default, 'fauxc');
  assert.equal(props['faux.checkOnType'].type, 'boolean');
  assert.equal(props['faux.checkOnType'].default, true);
  assert.equal(props['faux.checkDebounceMs'].type, 'integer');
  assert.equal(props['faux.checkDebounceMs'].default, 350);
  assert.ok(pkg.activationEvents.includes('onLanguage:faux'));
  assert.ok(pkg.activationEvents.includes('workspaceContains:**/*.fox'));
  const faux = pkg.contributes.languages.find(lang => lang.id === 'faux');
  assert.deepEqual(faux.extensions, ['.fox']);

  // 2. syntaxes/faux.tmLanguage.json
  const grammarText = fs.readFileSync(path.join(VSCODE_DIR, 'syntaxes/faux.tmLanguage.json'), 'utf8');
  const grammar = JSON.parse(grammarText);
  assert.equal(grammar.scopeName, 'source.faux');
  assert.ok(Array.isArray(grammar.patterns) && grammar.patterns.length > 10);
  for (const token of [
    'interface', 'impl', 'type', 'as', 'was', 'linear', 'escaping', 'self', 'Self',
    'spawn', 'destroy', 'emit', 'query', 'pairs', 'inputs', 'events', 'schedule', 'host', 'next',
    '::', '@', 'binary', 'lit', '🩹', 'zzz', 'vrai', 'faux', '∅',
  ]) {
    assert.ok(grammarText.includes(token), `语法高亮缺少词法/关键字：${token}`);
  }

  // 3. snippets/faux.json
  const snippets = JSON.parse(fs.readFileSync(path.join(VSCODE_DIR, 'snippets/faux.json'), 'utf8'));
  const prefixes = new Set(Object.values(snippets).map(s => s.prefix));
  const patchesAndBodies = [
    'patch-anchor', 'system', 'task', 'extend', 'extend-case', 'define', 'generate',
    'patch-around', 'patch-before', 'patch-after', 'patch-map', 'patch-replace',
    'patch-case', 'patch-init', 'patch-add', 'patch-scale', 'patch-at_least', 'patch-at_most',
  ];
  const others = [
    'interface', 'impl', 'struct', 'component', 'var', 'event', 'enum', 'phase', 'form',
    'fn', 'patch-linear', 'lambda',
  ];
  for (const p of [...patchesAndBodies, ...others]) {
    assert.ok(prefixes.has(p), `缺少代码片段前缀：${p}`);
  }
  const lambdaSnippet = Object.values(snippets).find(s => s.prefix === 'lambda');
  assert.ok(lambdaSnippet.body.join('\n').includes('fn(') && lambdaSnippet.body.join('\n').includes('->'));
}

async function testIndexerRealFiles() {
  // UTF-16 column check on emoji + CJK
  const { tokens } = tokenize('🩹 改 on foo\nlet x = 0.25fix');
  assert.equal(tokens[0].value, 'patch');
  assert.equal(tokens[0].col, 0);
  assert.equal(tokens[0].endCol, 2); // surrogate pair UTF-16 width = 2
  assert.equal(tokens[1].value, '改');
  assert.equal(tokens[1].col, 3);

  const index = new WorkspaceIndex();

  const corePath = path.join(REPO_ROOT, 'std/core.fox');
  const gfxPath = path.join(REPO_ROOT, 'shell/wgpu/api/gfx.fox');
  const modelPath = path.join(REPO_ROOT, 'bench/stream/base/model.fox');
  const dataPath = path.join(REPO_ROOT, 'bench/stream/base/data.fox');
  const commandsPath = path.join(REPO_ROOT, 'bench/stream/base/commands.fox');
  const shellPath = path.join(REPO_ROOT, 'std/shell.fox');

  for (const p of [corePath, gfxPath, modelPath, dataPath, commandsPath, shellPath]) {
    index.updateDocument(p, fs.readFileSync(p, 'utf8'));
  }

  // std/core.fox
  const coreDoc = index.getDocument(corePath);
  assert.equal(coreDoc.moduleName, 'std.core');
  assert.equal(coreDoc.domain, 'any');
  const sinDecl = coreDoc.decls.find(d => d.name === 'sin_turns');
  assert.ok(sinDecl, '应解析 sin_turns');
  assert.ok(sinDecl.doc.includes('正弦和余弦'), '应提取 sin_turns 文档注释');
  const arrFirst = coreDoc.decls.find(d => d.name === 'Array.first');
  assert.ok(arrFirst && arrFirst.ownerType === 'Array' && arrFirst.shortName === 'first');

  // shell/wgpu/api/gfx.fox
  const gfxDoc = index.getDocument(gfxPath);
  assert.equal(gfxDoc.moduleName, 'wgpu.gfx');
  assert.equal(gfxDoc.domain, 'view');
  assert.ok(gfxDoc.decls.some(d => d.kind === 'entry' && d.form === 'phase' && !d.hasBody && d.name === 'render'));
  assert.ok(gfxDoc.decls.some(d => d.kind === 'struct' && d.name === 'Color' && d.external));
  const drawBox = gfxDoc.decls.find(d => d.name === 'draw_box');
  assert.ok(drawBox && drawBox.signature.includes('face_mask: i32 = 63'));
  assert.ok(drawBox.doc.includes('3D 立方体'));

  // bench/stream/base/commands.fox
  const cmdDoc = index.getDocument(commandsPath);
  assert.equal(cmdDoc.moduleName, 'stream.commands');
  assert.equal(cmdDoc.domain, 'sim');
  assert.ok(cmdDoc.uses.some(u => u.path === 'std.shell' && u.kind === 'some' && u.names.includes('SaveSlot')));
  const cmdSymbols = index.getDocumentSymbols(commandsPath);
  const cmdEnum = cmdSymbols.find(s => s.name === 'Command');
  assert.ok(cmdEnum && cmdEnum.children.length === 4, 'Command 枚举应含 4 个变体');
  assert.ok(cmdSymbols.some(s => s.name === 'CommandRejected' && s.kind === 'struct' && s.role === 'event'));
  assert.ok(cmdSymbols.some(s => s.name === 'run_commands' && s.form === 'system' && s.hasBody));
  assert.ok(cmdSymbols.some(s => s.name === 'reserve' && s.kind === 'const'));

  // Go to definition on real demo file:
  // 1) `Command.Attach`
  const cmdLines = cmdDoc.lines;
  const attachArmLine = cmdLines.findIndex(l => l.includes('Command.Attach'));
  const attachCol = cmdLines[attachArmLine].indexOf('Attach') + 1;
  const variantDefs = index.findDefinitions(commandsPath, attachArmLine, attachCol);
  assertIncludes(variantDefs, d => d.filePath === commandsPath && d.symbol.name === 'Attach' && d.symbol.kind === 'variant', 'Enum.Variant 跳转失败');

  // 2) Cross-module `SaveSlot` imported via `use std.shell.{SaveSlot, SaveTicket}`
  const saveLine = cmdLines.findIndex(l => l.includes('Save(SaveSlot)'));
  const saveSlotCol = cmdLines[saveLine].indexOf('SaveSlot') + 2;
  const saveSlotDefs = index.findDefinitions(commandsPath, saveLine, saveSlotCol);
  assertIncludes(saveSlotDefs, d => d.filePath === shellPath && d.symbol.name === 'SaveSlot', 'use {SaveSlot} 跨模块跳转失败');

  // 3) Struct field `channel.key`
  const channelKeyLine = cmdLines.findIndex(l => l.includes('channel.key == key'));
  const keyFieldCol = cmdLines[channelKeyLine].indexOf('key') + 1;
  const fieldDefs = index.findDefinitions(commandsPath, channelKeyLine, keyFieldCol);
  assertIncludes(fieldDefs, d => d.filePath === modelPath && d.symbol.name === 'key' && d.symbol.kind === 'field', '结构体字段跳转失败');

  // 4) 模块状态的字段 `metrics.credit`
  const metricsLine = cmdLines.findIndex(l => l.includes('metrics.credit -= cost'));
  const creditCol = cmdLines[metricsLine].indexOf('credit') + 2;
  const creditDefs = index.findDefinitions(commandsPath, metricsLine, creditCol);
  assertIncludes(creditDefs, d => d.filePath === modelPath && d.symbol.name === 'credit' && d.symbol.kind === 'field', 'metrics.credit 跳转失败');

  // 5) Hover on module state, `query1`, `i32`, `fix`, `Entity`, `Array`, `Map`
  const queryLine = cmdLines.findIndex(l => l.includes('query1::<Channel>()'));
  const queryHover = index.getHover(commandsPath, queryLine, cmdLines[queryLine].indexOf('query') + 1);
  assert.ok(queryHover && queryHover.contents.includes('```fx') && queryHover.contents.includes('组件'), 'query 悬停文档缺失');

  const stateHover = index.getHover(commandsPath, metricsLine, cmdLines[metricsLine].indexOf('metrics') + 1);
  assert.ok(stateHover && stateHover.contents.includes('var metrics: Metrics = default'), '模块状态悬停文档缺失');

  const i32Line = cmdLines.findIndex(l => l.includes('const reserve: i32 = 4'));
  const i32Hover = index.getHover(commandsPath, i32Line, cmdLines[i32Line].indexOf('i32') + 1);
  assert.ok(i32Hover && i32Hover.contents.includes('32 位有符号整数'), 'i32 悬停文档缺失');
}

function testPrivateNames() {
  const idx = new WorkspaceIndex();
  const a = '/quote.fox', b = '/client.fox';
  idx.updateDocument(a, [
    'module quote : sim',
    'private fn adjust(n:i32)->i32 { n+1 }',
    'fn total(n:i32)->i32 { adjust(n) }',
  ].join('\n'));
  const lines = [
    'module client : sim',
    'use quote.*',
    'fn bad()->i32 { quote.adjust(1) }',
    'fn bad2()->i32 { adjust(1) }',
    'patch edit on quote.adjust { map(x) { x+1 } }',
  ];
  idx.updateDocument(b, lines.join('\n'));
  assert.ok(idx.findDefinitions(a, 2, 25)[0].symbol.private);
  for (const line of [2, 3, 4]) {
    const pos = lines[line].indexOf('adjust') + 2;
    assert.equal(idx.findDefinitions(b, line, pos).length, line === 4 ? 1 : 0);
    assert.equal(idx.getCompletions(b, line, pos).some(i => i.label === 'adjust'), line === 4);
  }
}

function testPatchSelectors() {
  const idx = new WorkspaceIndex();
  const quote = '/quote.fox', client = '/client.fox', extra = '/extra.fox';
  const adjust = 'private fn adjust(n:i32)->i32 { #base (n+1) }';
  idx.updateDocument(quote, [
    'module quote : sim',
    adjust,
    'fn total(n:i32)->i32 { #base adjust(n) }',
    'fn more(n:i32)->i32 { #other total(n) }',
  ].join('\n'));
  const edit = 'patch edit on quote.adjust at expr #base { map(x) { #base weight(x) } }';
  const premium = 'patch premium on client.edit at call weight { map(v) { weight(v) } }';
  const local = 'fn weight(n:i32)->i32 { #base n+3 }';
  const bad = 'fn bad()->i32 { quote.adjust(1) }';
  const lookup = (file, line, col) => idx.findDefinitions(file, line, col)
    .map(hit => [hit.symbol.moduleName, hit.symbol.parentName, hit.symbol.name]);
  for (const imported of ['', 'use quote', 'use quote.*']) {
    idx.updateDocument(client, [
      'module client : sim',
      imported,
      'private fn weight(n:i32)->i32 { #base n*2 }',
      edit,
      bad,
    ].join('\n'));
    assert.deepEqual(lookup(client, 3, edit.indexOf('adjust')), [['quote', undefined, 'adjust']]);
    assert.deepEqual(lookup(client, 4, bad.indexOf('adjust')), []);
    assert.deepEqual(lookup(client, 3, edit.indexOf('#base')), [['quote', 'adjust', '#base']]);
    assert.deepEqual(lookup(client, 3, edit.lastIndexOf('#base')), [['client', 'edit', '#base']]);
    assert.deepEqual(idx.getCompletions(client, 3, edit.indexOf('#') + 1).map(i => i.label), ['base']);
  }
  const cross = line => idx.updateDocument(extra, ['module extra : sim', 'use client', local, line].join('\n'));
  cross(premium);
  assert.deepEqual(lookup(extra, 3, premium.indexOf('weight')), [['client', undefined, 'weight']]);
  assert.deepEqual(lookup(extra, 3, premium.lastIndexOf('weight')), [['extra', undefined, 'weight']]);
  assert.ok(idx.getHover(extra, 3, premium.indexOf('weight')).contents.includes('private fn weight'));
  const weights = idx.getCompletions(extra, 3, premium.indexOf('weight') + 1).filter(i => i.label === 'weight');
  assert.equal(weights.length, 1);
  assert.ok(weights[0].detail.includes('private fn weight'));
  const nested = 'patch tax on client.edit at expr #base { map(x) { x+3 } }';
  cross(nested);
  assert.deepEqual(lookup(extra, 3, nested.indexOf('#base')), [['client', 'edit', '#base']]);
  cross(nested.replace('#base', '#absent'));
  assert.deepEqual(lookup(extra, 3, nested.indexOf('#base')), []);
  idx.updateDocument('/settings.fox', [
    'module settings : sim',
    'private fn ready(n:i32)->bool { n>0 }',
    'patch activate when #status ready(1) on quote.total { map(x) { x+3 } }',
  ].join('\n'));
  const guard = 'patch test on settings.activate at when > call ready { replace(n){false} }';
  const byAnchor = guard.replace('when > call ready', '#status');
  for (const line of [guard, byAnchor]) {
    idx.updateDocument(extra, ['module toggle : sim', 'fn ready(n:i32)->bool { n<0 }', line].join('\n'));
    if (line === guard) assert.deepEqual(lookup(extra, 2, line.indexOf('ready')), [['settings', undefined, 'ready']]);
    else assert.deepEqual(lookup(extra, 2, line.indexOf('#status')), [['settings', 'activate', '#status']]);
  }
  const alias = 'patch alias_edit on helpers.adjust { map(x) { x+1 } }';
  idx.updateDocument(quote, 'module store.helpers : sim\n' + adjust);
  idx.updateDocument(client, 'module client : sim\nuse store.helpers\n' + alias);
  assert.deepEqual(lookup(client, 2, alias.indexOf('adjust')), []);
  const full = alias.replace('helpers', 'store.helpers');
  idx.updateDocument(client, 'module client : sim\nuse store.helpers\n' + full);
  assert.deepEqual(lookup(client, 2, full.indexOf('adjust')), [['store.helpers', undefined, 'adjust']]);

  // 调用选择器和匹配选择器按目标声明的模块与导入查找。
  idx.updateDocument('/support.fox', 'module store.helpers : sim\nfn factor(n:i32)->i32 { n+1 }');
  idx.updateDocument('/alternate.fox', 'module elsewhere.helpers : sim\nfn factor(n:i32)->i32 { n+2 }');
  idx.updateDocument('/host.fox', [
    'module hostproof : sim',
    'use store.helpers',
    'private enum State { Cold, Hot }',
    'fn choose()->i32 { match State.Hot { State.Cold=>1, State.Hot=>2 } }',
    'fn adjust_input(n:i32)->i32 { helpers.factor(n) }',
  ].join('\n'));
  const match = 'patch change on hostproof.choose at match State { map(x) { x+1 } }';
  const call = 'patch twice on hostproof.adjust_input at call helpers.factor { map(x) { x*2 } }';
  idx.updateDocument(extra, ['module local : sim', 'use elsewhere.helpers', 'enum State { Normal }', match, call].join('\n'));
  assert.deepEqual(lookup(extra, 3, match.indexOf('State')), [['hostproof', undefined, 'State']]);
  assert.deepEqual(lookup(extra, 4, call.indexOf('factor')), [['store.helpers', undefined, 'factor']]);
}

function testOptionalFramework() {
  const index = new WorkspaceIndex();
  const app = '/client.fox', protocol = '/runner.fox', other = '/other.fox';
  const runner = [
    'module std.game : sim',
    'extern struct Entity',
    'interface Component {}',
    'interface Event {}',
    'extern fn emit<T:Event>(value:T)',
    'extern fn spawn()->Entity',
  ].join('\n');
  const load = (imports, body = '', call = 'spawn') => {
    const text = ['module client : sim', ...imports, body, `fn run() { ${call}() }`].join('\n');
    const doc = index.updateDocument(app, text);
    const line = doc.lines.length - 1;
    const col = doc.lines[line].lastIndexOf('spawn');
    return {
      labels: index.getCompletions(app, line, col).map(i => i.label),
      hover: index.getHover(app, line, col + 1)?.contents,
    };
  };
  for (const supplied of [false, true]) {
    if (supplied) index.updateDocument(protocol, runner);
    const plain = load([]);
    for (const name of ['spawn', 'Entity', 'query1', 'emit', 'inputs', 'events']) {
      assert.ok(!plain.labels.includes(name), name);
    }
    assert.equal(plain.hover, undefined);
    const one = load(['use std.game.{Entity}']);
    assert.ok(one.labels.includes('Entity') && !one.labels.includes('spawn'));
    assert.equal(one.hover, undefined);
    const named = load(['use std.game.spawn']);
    assert.ok(named.labels.includes('spawn') && !named.labels.includes('Entity'));
    assert.ok(named.hover.includes('extern fn spawn'));
    const local = 'fn spawn()->i32 { 7 }';
    const own = load(['use std.game.*'], local);
    assert.ok(own.hover.includes('fn spawn()->i32'));
    assert.equal(own.labels.filter(n => n === 'spawn').length, 1);
    const alias = load(['use std.game'], local, 'game.spawn');
    assert.ok(alias.hover.includes('extern fn spawn'));
    assert.ok(alias.labels.includes('spawn'));
    assert.equal(load(['use std.game']).hover, undefined);
  }

  const roles = () => index.getDocumentSymbols(app).filter(s => s.kind === 'struct').map(s => s.role);
  const data = 'struct Sample {}\nimpl Event for Sample {}\nstruct Cell {}\nimpl Component for Cell {}';
  load(['use std.game.*'], data);
  assert.deepEqual(roles(), ['event', 'component']);
  index.updateDocument(protocol, runner.replace('Event {}', 'Event { type Key }')
    .replace('Component {}', 'Component { fn cost(self)->i32 }'));
  assert.deepEqual(roles(), [undefined, undefined]);
  index.updateDocument(protocol, runner.replace('T:Event', 'T:Event + Tagged'));
  assert.deepEqual(roles(), [undefined, 'component']);
  for (const [effect, expected] of [['nosuspend', 'event'], ['pure', undefined], ['touches last', undefined]]) {
    index.updateDocument(protocol, runner.replace('(value:T)', '(value:T) ' + effect));
    assert.deepEqual(roles(), [expected, 'component']);
  }
  index.updateDocument(protocol, 'module std.game : sim\nfn events()->i32 { 5 }');
  assert.deepEqual(roles(), [undefined, undefined]);
  assert.equal(load(['use std.game.*'], data).hover, undefined);
  index.removeDocument(protocol);
  assert.deepEqual(roles(), ['event', 'component']);
  index.updateDocument(other, 'module api.game : sim\ninterface Event {}\ninterface Component {}');
  load(['use std.game.*', 'use api.game.Event'], data);
  assert.deepEqual(roles(), [undefined, 'component']);
  load(['use api.game.*', 'use std.game.*'], data);
  assert.deepEqual(roles(), [undefined, undefined]);
  load(['use std.game.{Event,Component}'], 'interface Event {}\ninterface Component {}\n' + data);
  assert.deepEqual(roles(), ['event', 'component']);
  load(['use std.game', 'use api.game'], data.replaceAll('impl ', 'impl game.'));
  assert.deepEqual(roles(), [undefined, undefined]);
}

async function testIndexerFullFeatures() {
  const index = new WorkspaceIndex();
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'faux-idx-'));
  try {
    const modA = path.join(tmpRoot, 'traits.fox');
    const modB = path.join(tmpRoot, 'consumer.fox');

    const srcA = [
      'module demo.traits : sim',
      'use std.game.*',
      '',
      '/// 可展示接口。',
      'was legacy.Show interface Show {',
      '    type Output',
      '    /// 渲染文本。',
      '    fn show(self) -> Self.Output',
      '}',
      '',
      'unique struct Token { id: i32 }',
      'struct Counter { value: i32 = 0 }',
      'struct Health { hp: i32 }',
      'impl Component for Health {}',
      'struct Config { limit: i32 }',
      'var config: Config = default',
      'var tables<T: Component>: Map<i32, T> = Map()',
      'struct Hit { dmg: i32 }',
      'impl Event for Hit {}',
      'impl<T: Component> TypeIndex<T> for i32 {',
      '    type Store = Map<i32, T>',
      '    alias store = tables<T>',
      '}',
      'form item for Items { value: value }',
      'enum Mode { Fast, Slow(i32) }',
      'registry Items: Counter',
      'stage content',
      'phase tick after early',
      'item second value 2',
      'define Items.starter = Counter { value: 1 }',
      'generate fill in content {',
      '    #seed: let n = 1',
      '}',
      'const max_hp: i32 = 100',
      '',
      'impl<T: Show, const N: i32> Show for Counter as show_counter {',
      '    type Output = Text',
      '    /// 返回计数器说明。',
      '    fn show(self) -> Text {',
      '        #fmt: return "counter"',
      '    }',
      '}',
      '',
      '/// 计算伤害值。',
      'fn calc_damage(base: i32) -> i32 {',
      '    #base_val: let v = base + 1',
      '    return #boost (v * 2)',
      '}',
      '',
      'task patrol() {',
      '    yield #pause',
      '}',
      '',
      'action heal(n: i32) {}',
      'system tick_sys in tick {}',
      'extend Counter { bonus: i32 = 5 }',
    ].join('\n');

    const srcB = [
      'module demo.app : sim',
      'use std.game.*',
      'use demo.traits.Show',
      'use demo.traits.{Counter, Mode, calc_damage, config}',
      '',
      'fn run(c: Counter, m: Mode) -> Text {',
      '    let x: fix = 1.0',
      '    let e: Entity',
      '    let a: [i32] = []',
      '    let mp: Map<i32, i32>',
      '    let v = Counter.show(c)',
      '    let k = Mode.Fast',
      '    let q = demo.traits.max_hp',
      '    let f = c.bonus',
      '    let d = calc_damage(3)',
      '    spawn()',
      '    destroy(e)',
      '    pairs(query1::<Health>())',
      '    inputs::<Mode>()',
      '    events::<Hit>()',
      '    let lim = config.limit',
      '    alias cfg = demo.traits.config',
      '    let lim2 = cfg.limit',
      '    for (id, hp) in query2::<&Health, not Hit>() { hp.hp = 1 }',
      '    schedule(heal(1), frames: 10)',
      '    #local_mark: return v',
      '}',
      '',
      'patch boost_dmg on calc_damage at #boost {',
      '    linear around(v) -> i32 {',
      '        next(v)',
      '    }',
      '}',
      '',
      'patch local_patch on run at #local_mark {',
      '    before {}',
      '}',
      '',
      'patch struct_sel on calc_damage at ',
      'patch dot_type on run {',
      '    before {',
      '        let c: Counter = Counter { value: 0 }',
      '        let a = Mode.',
      '        let b = c.',
      '        let s = demo.traits.',
      '        let h = #',
      '        let g = calc_',
      '    }',
      '}',
    ].join('\n');

    fs.writeFileSync(modA, srcA, 'utf8');
    fs.writeFileSync(modB, srcB, 'utf8');

    // Also create ignored directory to confirm scanDirectory ignores it
    fs.mkdirSync(path.join(tmpRoot, 'target'), { recursive: true });
    fs.writeFileSync(path.join(tmpRoot, 'target', 'ignored.fox'), 'module ignored : sim\nfn nope() {}', 'utf8');

    const scanned = index.scanDirectory(tmpRoot);
    assert.equal(scanned, 2, 'scanDirectory 应扫描 2 个文件并忽略 target/');

    // Outline check on modA: all declaration kinds + children
    const symsA = index.getDocumentSymbols(modA);
    const kindsA = new Set(symsA.map(s => s.kind));
    for (const k of [
      'interface', 'unique struct', 'struct', 'var', 'enum', 'registry', 'form', 'entry',
      'stage', 'define', 'generate', 'const', 'impl', 'fn', 'task', 'action', 'extend',
    ]) {
      assert.ok(kindsA.has(k), `大纲缺少声明种类：${k}`);
    }
    const bySymbol = name => symsA.find(s => s.name === name);
    assert.equal(bySymbol('Health').role, 'component');
    assert.equal(bySymbol('Hit').role, 'event');
    assert.equal(bySymbol('Config').role, undefined);
    assert.deepEqual([bySymbol('tick').form, bySymbol('tick').hasBody], ['phase', false]);
    assert.deepEqual([bySymbol('second').form, bySymbol('second').hasBody], ['item', false]);
    assert.deepEqual([bySymbol('tick_sys').form, bySymbol('tick_sys').hasBody], ['system', true]);
    assert.ok(bySymbol('item').children.some(c => c.name === 'value' && c.kind === 'clause'));
    const typeIndex = bySymbol('impl TypeIndex<T> for i32');
    assert.ok(typeIndex && typeIndex.children.some(c => c.name === 'store' && c.kind === 'assoc_place'));
    const showIface = symsA.find(s => s.name === 'Show');
    assert.ok(showIface.children.some(c => c.name === 'Output' && c.kind === 'assoc_type'));
    assert.ok(showIface.children.some(c => c.name === 'show' && c.kind === 'method'));

    const implSym = symsA.find(s => s.name === 'show_counter');
    assert.ok(implSym && implSym.kind === 'impl');
    assert.ok(implSym.children.some(c => c.name === 'Output' && c.kind === 'assoc_type'));
    const implMethod = implSym.children.find(c => c.name === 'show' && c.kind === 'method');
    assert.ok(implMethod && implMethod.children.some(a => a.name === '#fmt' && a.kind === 'anchor'));

    const calcSym = symsA.find(s => s.name === 'calc_damage');
    assert.ok(calcSym.children.some(a => a.name === '#base_val'));
    assert.ok(calcSym.children.some(a => a.name === '#boost'));

    const patrolSym = symsA.find(s => s.name === 'patrol');
    assert.ok(patrolSym.children.some(a => a.name === '#pause'));

    const linesB = srcB.split('\n');

    // Definition: `use demo.traits.Show` + `Counter.show` (impl method!)
    const showCallLine = linesB.findIndex(l => l.includes('Counter.show(c)'));
    const implMethodDefs = index.findDefinitions(modB, showCallLine, linesB[showCallLine].indexOf('show') + 1);
    assertIncludes(implMethodDefs, d => d.filePath === modA && d.symbol.name === 'show' && d.symbol.kind === 'method', 'Type.method (impl) 跳转失败');

    // Definition: `demo.traits.max_hp` (qualified path)
    const qualLine = linesB.findIndex(l => l.includes('demo.traits.max_hp'));
    const qualDefs = index.findDefinitions(modB, qualLine, linesB[qualLine].indexOf('max_hp') + 2);
    assertIncludes(qualDefs, d => d.filePath === modA && d.symbol.name === 'max_hp', '限定路径 a.b.Sym 跳转失败');

    // Definition: extended field `c.bonus`
    const extFieldLine = linesB.findIndex(l => l.includes('c.bonus'));
    const extFieldDefs = index.findDefinitions(modB, extFieldLine, linesB[extFieldLine].indexOf('bonus') + 1);
    assertIncludes(extFieldDefs, d => d.filePath === modA && d.symbol.name === 'bonus' && d.symbol.kind === 'field', 'extend 结构体字段跳转失败');

    // Definition: 模块状态、它的别名和查询绑定的字段
    for (const [text, field] of [['let lim = config.limit', 'limit'], ['let lim2 = cfg.limit', 'limit'], ['hp.hp = 1', 'hp = 1']]) {
      const ln = linesB.findIndex(l => l.includes(text));
      const hits = index.findDefinitions(modB, ln, linesB[ln].lastIndexOf(field) + 1);
      assertIncludes(hits, d => d.filePath === modA && d.symbol.kind === 'field' && d.symbol.name === field.split(' ')[0], `${text} 跳转失败`);
    }

    // Definition: `patch boost_dmg on calc_damage at #boost`
    const patchLine = linesB.findIndex(l => l.includes('patch boost_dmg on calc_damage'));
    const patchTargetDefs = index.findDefinitions(modB, patchLine, linesB[patchLine].indexOf('calc_damage') + 2);
    assertIncludes(patchTargetDefs, d => d.filePath === modA && d.symbol.name === 'calc_damage', 'patch on target 跳转失败');

    const patchAnchorDefs = index.findDefinitions(modB, patchLine, linesB[patchLine].indexOf('#boost') + 2);
    assertIncludes(patchAnchorDefs, d => d.filePath === modA && d.symbol.anchorName === 'boost', 'patch 跨文件 #anchor 跳转失败');

    // Definition: current-file `#local_mark`
    const localPatchLine = linesB.findIndex(l => l.includes('at #local_mark'));
    const localAnchorDefs = index.findDefinitions(modB, localPatchLine, linesB[localPatchLine].indexOf('#local_mark') + 2);
    assertIncludes(localAnchorDefs, d => d.filePath === modB && d.symbol.anchorName === 'local_mark', '当前文件 #anchor 跳转失败');

    // Hover: user symbol with `was` & doc comment
    const showUseLine = linesB.findIndex(l => l.includes('use demo.traits.Show'));
    const showHover = index.getHover(modB, showUseLine, linesB[showUseLine].indexOf('Show') + 1);
    assert.ok(showHover && showHover.contents.includes('legacy.Show') && showHover.contents.includes('可展示接口'), 'Show 悬停应包含 was 与文档注释');

    // Hover: built-in types & functions
    for (const [token, expected] of [
      ['fix', '定点数'],
      ['Entity', '实体句柄'],
      ['Map', '键值映射表'],
      ['spawn', '创建新实体'],
      ['destroy', '销毁指定实体'],
      ['pairs', '实体对'],
      ['inputs', '外部输入'],
      ['events', '事件'],
      ['schedule', '帧数后'],
    ]) {
      const ln = linesB.findIndex(l => l.includes(token));
      assert.ok(ln >= 0, `测试样例缺少 ${token}`);
      const h = index.getHover(modB, ln, linesB[ln].indexOf(token) + 1);
      assert.ok(h && h.contents.includes(expected), `内建 ${token} 悬停说明不匹配`);
    }

    // Completions:
    // 1) After `.` on enum `Mode.`
    const modeDotLine = linesB.findIndex(l => l.trim() === 'let a = Mode.');
    const modeDotItems = index.getCompletions(modB, modeDotLine, linesB[modeDotLine].length);
    assertIncludes(modeDotItems, i => i.label === 'Fast' && i.kind === 'enumMember', '枚举变体补全失败');
    assertIncludes(modeDotItems, i => i.label === 'Slow', '枚举带载荷变体补全失败');

    // 2) After `.` on struct variable `c.` (fields + extended fields + impl methods)
    const structDotLine = linesB.findIndex(l => l.trim() === 'let b = c.');
    const structDotItems = index.getCompletions(modB, structDotLine, linesB[structDotLine].length);
    assertIncludes(structDotItems, i => i.label === 'value' && i.kind === 'field', '结构体字段补全失败');
    assertIncludes(structDotItems, i => i.label === 'bonus' && i.kind === 'field', 'extend 结构体字段补全失败');
    assertIncludes(structDotItems, i => i.label === 'show' && i.kind === 'method', 'impl 方法补全失败');

    // 3) After `.` on module `demo.traits.`
    const modDotLine = linesB.findIndex(l => l.trim() === 'let s = demo.traits.');
    const modDotItems = index.getCompletions(modB, modDotLine, linesB[modDotLine].length);
    assertIncludes(modDotItems, i => i.label === 'calc_damage', '模块导出补全失败');
    assertIncludes(modDotItems, i => i.label === 'Show', '模块接口补全失败');

    // 3) After `#`
    const hashLine = linesB.findIndex(l => l.includes('let h = #'));
    const hashItems = index.getCompletions(modB, hashLine, linesB[hashLine].length);
    assertIncludes(hashItems, i => i.label === 'local_mark' && i.kind === 'anchor', '# 锚点补全失败');

    // 4) After `at `
    const selLine = linesB.findIndex(l => l.includes('patch struct_sel on calc_damage at '));
    const selItems = index.getCompletions(modB, selLine, linesB[selLine].length);
    assertIncludes(selItems, i => i.label === 'call' && i.kind === 'selector', 'at 后结构选择器补全失败');
    assertIncludes(selItems, i => i.label === 'binary' && i.kind === 'selector', 'at 后 binary 步骤补全失败');

    // 5) General position
    const genLine = linesB.findIndex(l => l.includes('let g = calc_'));
    const genItems = index.getCompletions(modB, genLine, linesB[genLine].length);
    assertIncludes(genItems, i => i.label === 'calc_damage', '普通位置导入符号补全失败');

    // Test providers.js bridge with lightweight VS Code API mock
    const mockVscode = {
      SymbolKind: {
        Struct: 22, Event: 23, Enum: 9, Interface: 10, Namespace: 2, Function: 11,
        Method: 5, Field: 7, EnumMember: 21, TypeParameter: 25, Constant: 13, Module: 1,
        Operator: 24, Key: 19, Variable: 12,
      },
      CompletionItemKind: {
        Keyword: 13, TypeParameter: 24, Struct: 21, Interface: 7, Enum: 12, EnumMember: 19,
        Event: 22, Function: 2, Method: 1, Field: 4, Module: 8, Constant: 20, Reference: 17,
        Snippet: 14, Variable: 5,
      },
      Position: class Position {
        constructor(line, character) { this.line = line; this.character = character; }
        isBeforeOrEqual(o) { return this.line < o.line || (this.line === o.line && this.character <= o.character); }
        isAfterOrEqual(o) { return this.line > o.line || (this.line === o.line && this.character >= o.character); }
      },
      Range: class Range {
        constructor(a, b, c, d) {
          if (typeof a === 'number') {
            this.start = new mockVscode.Position(a, b);
            this.end = new mockVscode.Position(c, d);
          } else {
            this.start = a;
            this.end = b;
          }
        }
      },
      Uri: { file: fsPath => ({ scheme: 'file', fsPath }) },
      Location: class Location { constructor(uri, range) { this.uri = uri; this.range = range; } },
      DocumentSymbol: class DocumentSymbol {
        constructor(name, detail, kind, range, selectionRange) {
          this.name = name; this.detail = detail; this.kind = kind;
          this.range = range; this.selectionRange = selectionRange; this.children = [];
        }
      },
      MarkdownString: class MarkdownString { constructor(value) { this.value = value; } },
      Hover: class Hover { constructor(contents, range) { this.contents = contents; this.range = range; } },
      CompletionItem: class CompletionItem { constructor(label, kind) { this.label = label; this.kind = kind; } },
    };

    const providers = createProviders(index, mockVscode);
    const mockDocB = {
      uri: mockVscode.Uri.file(modB),
      getText: () => srcB,
      lineAt: ln => ({ text: linesB[ln] || '' }),
    };
    const docSymbols = providers.documentSymbolProvider.provideDocumentSymbols(mockDocB);
    assert.ok(docSymbols.length >= 4);
    const defLocs = providers.definitionProvider.provideDefinition(mockDocB, { line: patchLine, character: linesB[patchLine].indexOf('calc_damage') + 1 });
    assert.ok(defLocs && defLocs[0].uri.fsPath === modA);
    const hoverRes = providers.hoverProvider.provideHover(mockDocB, { line: showUseLine, character: linesB[showUseLine].indexOf('Show') + 1 });
    assert.ok(hoverRes && hoverRes.contents.value.includes('可展示接口'));
    // Space trigger outside `at ` returns undefined
    assert.equal(
      providers.completionProvider.provideCompletionItems(mockDocB, { line: 0, character: 7 }, null, { triggerCharacter: ' ' }),
      undefined
    );
    // Space trigger right after `at ` returns selector steps
    const spaceSel = providers.completionProvider.provideCompletionItems(
      mockDocB,
      { line: selLine, character: linesB[selLine].length },
      null,
      { triggerCharacter: ' ' }
    );
    assert.ok(Array.isArray(spaceSel) && spaceSel.some(i => i.label === 'call'));
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

async function testCheckDiagnosticsAndE2E() {
  // 1. Unix & Windows path diagnostic parsing + global error fallback
  const unixFile = '/workspace/game/a.fox';
  const winFile = 'C:\\Users\\dev\\proj\\a.fox';
  const winFileSlash = 'D:/proj/b.fox';
  const files = new Set([unixFile, winFile, winFileSlash]);

  const stderrSample = [
    `${unixFile}:12:5: 类型不匹配`,
    `${winFile}:3:9: 未定义的名字`,
    `${winFileSlash}:7:2: 缺少字段`,
    '实例化校验失败：找不到接口实现',
    '4 处错误',
  ].join('\n');

  const parsed = messages(stderrSample, files, { fallbackFile: unixFile });
  assert.deepEqual(parsed.get(unixFile), [
    { row: 11, col: 4, message: '类型不匹配' },
    { row: 0, col: 0, message: '实例化校验失败：找不到接口实现' },
  ]);
  assert.deepEqual(parsed.get(winFile), [{ row: 2, col: 8, message: '未定义的名字' }]);
  assert.deepEqual(parsed.get(winFileSlash), [{ row: 6, col: 1, message: '缺少字段' }]);

  // 2. UTF-16 column conversion with Chinese & emoji
  assert.deepEqual(columns('🩹 中文测试', 2), [3, 4]);
  assert.deepEqual(columns('let 数量 = "好"', 4), [4, 5]);

  // 3. Missing faux.json -> silent skip
  const emptyDir = fs.mkdtempSync(path.join(os.tmpdir(), 'faux-nocfg-'));
  try {
    const res = await checkProjectWithOverrides({
      configPath: path.join(emptyDir, 'faux.json'),
      compilerPath: FAUXC_PATH,
    });
    assert.equal(res.skipped, true);
    assert.equal(res.diagnostics.size, 0);
  } finally {
    fs.rmSync(emptyDir, { recursive: true, force: true });
  }

  // 4. Real E2E with fauxc and an unsaved dirty buffer
  assert.ok(fs.existsSync(FAUXC_PATH), `找不到已编译的 fauxc：${FAUXC_PATH}`);

  const projDir = fs.mkdtempSync(path.join(os.tmpdir(), 'faux-e2e-'));
  try {
    const coreCopy = path.join(projDir, 'core.fox');
    fs.copyFileSync(path.join(REPO_ROOT, 'std/core.fox'), coreCopy);

    const mainFx = path.join(projDir, 'main.fox');
    const cleanSource = [
      'module sample.app : sim',
      '',
      'fn add_one(x: i32) -> i32 {',
      '    let result: i32 = x + 1',
      '    return result',
      '}',
    ].join('\n');
    fs.writeFileSync(mainFx, cleanSource, 'utf8');

    const configPath = path.join(projDir, 'faux.json');
    fs.writeFileSync(
      configPath,
      JSON.stringify({ base: ['core.fox', 'main.fox'], mods: [] }, null, 2),
      'utf8'
    );

    // 4a. Clean project passes
    const cleanRes = await checkProjectWithOverrides({
      configPath,
      compilerPath: FAUXC_PATH,
    });
    assert.equal(cleanRes.skipped, false);
    assert.equal(cleanRes.aborted, false);
    assert.equal(cleanRes.diagnostics.size, 0, `干净项目不应有错误：${cleanRes.stderr}`);

    // Snapshot existing faux-check-* temp dirs before dirty run
    const beforeTmp = new Set(fs.readdirSync(os.tmpdir()).filter(n => n.startsWith('faux-check-')));

    // 4b. Inject type error in memory ONLY (line 4, 0-based row 3: assign Text to i32)
    const dirtySource = [
      'module sample.app : sim',
      '',
      'fn add_one(x: i32) -> i32 {',
      '    let result: i32 = "不是整数"',
      '    return result',
      '}',
    ].join('\n');

    const dirtyRes = await checkProjectWithOverrides({
      configPath,
      compilerPath: FAUXC_PATH,
      dirtyFiles: new Map([[mainFx, dirtySource]]),
    });

    assert.equal(dirtyRes.skipped, false);
    assert.equal(dirtyRes.aborted, false);
    assert.ok(dirtyRes.diagnostics.has(mainFx), `诊断应映射回真实路径 ${mainFx}，实际键：${Array.from(dirtyRes.diagnostics.keys())}`);
    const issues = dirtyRes.diagnostics.get(mainFx);
    assert.ok(issues.length >= 1, '应至少报告 1 条类型错误');
    assert.equal(issues[0].row, 3, `类型错误行号应为 0-based 第 3 行，实际：${issues[0].row}`);
    assert.ok(issues[0].message.length > 0);

    // Confirm disk file was NOT modified
    assert.equal(fs.readFileSync(mainFx, 'utf8'), cleanSource, '原磁盘文件不得被修改');

    // Confirm temp directory was cleaned up
    const afterTmp = fs.readdirSync(os.tmpdir()).filter(n => n.startsWith('faux-check-') && !beforeTmp.has(n));
    assert.equal(afterTmp.length, 0, `临时目录未清理：${afterTmp.join(', ')}`);

    // 4c. Pre-aborted signal returns aborted: true cleanly
    const ac = new AbortController();
    ac.abort();
    const abortedRes = await checkProjectWithOverrides({
      configPath,
      compilerPath: FAUXC_PATH,
      dirtyFiles: new Map([[mainFx, dirtySource]]),
      signal: ac.signal,
    });
    assert.equal(abortedRes.aborted, true);
  } finally {
    fs.rmSync(projDir, { recursive: true, force: true });
  }
}

async function testPackageVsix() {
  const py = resolvePythonCommand();
  const outDir = fs.mkdtempSync(path.join(os.tmpdir(), 'faux-vsix-'));
  const vsixPath = path.join(outDir, 'test-faux.vsix');
  try {
    execFileSync(py.cmd, [...py.prefixArgs, path.join(VSCODE_DIR, 'package.py'), '-o', vsixPath], {
      encoding: 'utf8',
      windowsHide: true,
    });
    assert.ok(fs.existsSync(vsixPath), 'package.py 应生成 .vsix 文件');
    const listing = execFileSync(
      py.cmd,
      [...py.prefixArgs, '-c', 'import sys, zipfile; z = zipfile.ZipFile(sys.argv[1]); print("\\n".join(z.namelist()))', vsixPath],
      { encoding: 'utf8', windowsHide: true }
    ).split(/\r?\n/);

    for (const required of [
      'extension/package.json',
      'extension/extension.js',
      'extension/check.js',
      'extension/indexer.js',
      'extension/providers.js',
      'extension/syntaxes/faux.tmLanguage.json',
      'extension/snippets/faux.json',
      'extension/README.md',
    ]) {
      assert.ok(listing.includes(required), `VSIX 缺少文件：${required}`);
    }
  } finally {
    fs.rmSync(outDir, { recursive: true, force: true });
  }
}

async function main() {
  await testStaticAssets();
  console.log('✓ 静态资产（package.json / 语法高亮 / 片段）校验通过');
  await testIndexerRealFiles();
  console.log('✓ 真实仓库文件解析（std/core.fox / gfx.fox / commands.fox）与跳转/悬停校验通过');
  testPrivateNames();
  testPatchSelectors();
  testOptionalFramework();
  await testIndexerFullFeatures();
  console.log('✓ 全语法特性索引、大纲、跳转定义、悬停、上下文补全与 providers 桥接校验通过');
  await testCheckDiagnosticsAndE2E();
  console.log('✓ 诊断解析（Unix/Windows/UTF-16/全局回退）与 fauxc 真实未保存脏文件 E2E 校验通过');
  await testPackageVsix();
  console.log('✓ package.py 零依赖 VSIX 打包与包内容校验通过');
  console.log('全部测试通过！');
}

main().catch(err => {
  console.error(err);
  process.exitCode = 1;
});
