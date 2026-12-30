const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {inputs, messages, columns} = require('./check');
const libs = process.env.FAUX_TEST_MODULES;
const load = name => require(libs ? path.join(libs, name) : name);
const tm = load('vscode-textmate'), onig = load('vscode-oniguruma');
const wasm = require.resolve(libs ? path.join(libs, 'vscode-oniguruma/release/onig.wasm') : 'vscode-oniguruma/release/onig.wasm');
const source = require('./syntaxes/faux.tmLanguage.json');

async function main() {
  await onig.loadWASM(fs.readFileSync(wasm));
  const registry = new tm.Registry({onigLib: Promise.resolve({createOnigScanner: patterns => new onig.OnigScanner(patterns),
    createOnigString: text => new onig.OnigString(text)}), loadGrammar: async () => source});
  const grammar = await registry.loadGrammar('source.faux');
  const samples = [
    ['/// let #net', 'let', 'comment.line.documentation'], ['// ///', '///', 'comment.line.double-slash'],
    ['private fn adjust()', 'private', 'keyword.control'], ['private fn adjust()', 'adjust', 'entity.name.function'],
    ['extern fn Array.first<T>', 'Array.first', 'entity.name.function'], ['let x = "///"', '///', 'string.quoted.double'],
    ['at expr #strength', 'expr', 'keyword.control.selector'], ['at call f[1]', 'call', 'keyword.control.selector'],
    ['at match Mood', 'match', 'keyword.control.selector'], ['at init local', 'init', 'keyword.control.selector'],
    ['at expr #strength', '#strength', 'entity.name.label'], ['next(kind) + host.reef', 'next', 'support.function'],
    ['next(kind) + host.reef', 'host', 'variable.language'], ['id.add(x)', 'add', 'source.faux'], ['at: Position', 'at', 'source.faux'],
    ['0..32', '..', 'keyword.operator'], ['0.25fix', '0.25fix', 'constant.numeric'], ['🩹 改 on f', '🩹', 'keyword.declaration'],
    ['zzz #pause', 'zzz', 'keyword.control'], ['vrai', 'vrai', 'constant.language'], ['faux', 'faux', 'constant.language'],
    ['∅', '∅', 'constant.language'], ['…', '…', 'support.function'], ['???', '???', 'support.function'],
    ['var step: i32 = 1', 'var', 'keyword.declaration'], ['var step: i32 = 1', 'step', 'variable.other'],
    ['var values<T: Item>: Map<i32, T> = Map()', 'values', 'variable.other'], ['var a: B = default', 'default', 'constant.language'],
    ['    var total = 0', 'var', 'keyword.control'],
    ['form command for Commands {', 'form', 'keyword.declaration'], ['form command for Commands {', 'command', 'entity.name.section'],
    ['phase hud after render', 'phase', 'keyword.declaration'], ['phase hud after render', 'hud', 'entity.name.section'],
    ['phase hud after render', 'after', 'keyword.control'], ['phase input', 'input', 'entity.name.section'],
    ['system batter in hazards after storm_cycle {', 'system', 'keyword.declaration'],
    ['system batter in hazards after storm_cycle {', 'batter', 'entity.name.function'],
    ['system batter in hazards after storm_cycle {', 'in', 'keyword.control'],
    ['system batter in hazards after storm_cycle {', 'hazards', 'source.faux'],
    ['system batter in hazards after storm_cycle {', 'after', 'keyword.control'],
    ['command inc(x: i32) -> Out in edit needs optional missing, first pure {', 'command', 'keyword.declaration'],
    ['command inc(x: i32) -> Out in edit needs optional missing, first pure {', 'inc', 'entity.name.function'],
    ['command inc(x: i32) -> Out in edit needs optional missing, first pure {', 'Out', 'entity.name.type'],
    ['command inc(x: i32) -> Out in edit needs optional missing, first pure {', 'needs', 'keyword.control'],
    ['command inc(x: i32) -> Out in edit needs optional missing, first pure {', 'optional', 'keyword.control'],
    ['command inc(x: i32) -> Out in edit needs optional missing, first pure {', 'pure', 'keyword.control'],
    ['key double times 2 plus 0', 'times', 'keyword.control'], ['key double times 2 plus 0', '2', 'constant.numeric'],
    ['key double times 2 plus 0', 'plus', 'keyword.control'],
    ['}; system s in p { out.n = 1 }', 'system', 'keyword.declaration'],
    ['    add x', 'add', 'keyword.control'], ['    emit(Hit { n: 1 })', 'emit', 'support.function'],
    ['let emit = world', 'emit', 'source.faux'], ['let emit = world', 'world', 'source.faux'],
    ['component: i32', 'component', 'source.faux'], ['    alias store: Store', 'alias', 'keyword.control'],
    ['    type Store: Index<Self>', 'Store', 'entity.name.type'],
    ['in query2::<Reef, &Store>() {', 'query2', 'support.function'], ['in query2::<Reef, &Store>() {', 'Reef', 'entity.name.type'],
    ['in query2::<Reef, &Store>() {', 'Store', 'entity.name.type'], ['in query2::<H, not Tag>() {', 'not', 'keyword.control'],
    ['id[Health]?', 'Health', 'entity.name.type'], ['Commands.inc?', '?', 'keyword.operator'],
    ['uses<Score> * 100', 'Score', 'entity.name.type'], ['if a < b {', '<', 'keyword.operator'],
  ];
  for (const [line, word, scope] of samples) {
    const start = line.indexOf(word);
    const token = grammar.tokenizeLine(line, null).tokens.find(token => token.startIndex <= start && token.endIndex >= start + word.length);
    assert.equal(token?.scopes.at(-1), scope === 'source.faux' ? scope : `${scope}.faux`, `${line}：${word}`);
  }
  let files = 0, lines = 0;
  function visit(dir) {
    for (const item of fs.readdirSync(dir, {withFileTypes: true})) {
      const file = path.join(dir, item.name);
      if (item.isDirectory()) visit(file);
      else if (file.endsWith('.fox')) {
        let stack = null;
        for (const line of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
          const result = grammar.tokenizeLine(line, stack);
          stack = result.ruleStack;
          assert(!result.stoppedEarly && result.tokens.every(token => !token.scopes.some(scope => scope.startsWith('invalid.'))), file);
          if (line.trimStart().startsWith('//')) assert(result.tokens.at(-1).scopes.at(-1).startsWith('comment.'), file);
          lines++;
        }
        files++;
      }
    }
  }
  for (const dir of ['std', 'bench/stream', 'conformance', 'shell/wgpu/api', 'shell/wgpu/examples']) visit(path.join(__dirname, '../..', dir));
  const project = inputs(__dirname, '{"base":["a.fox"],"mods":["b.fox"]}');
  assert.equal(project.args[1], '--mod');
  assert.deepEqual(messages(`${project.args[2]}:2:7: 错误\n1 处错误`, project.files).get(project.args[2]), [{row:1, col:6, message:'错误'}]);
  assert.deepEqual(columns('🩹 中文', 2), [3, 4]);
  console.log(`通过 ${samples.length} 项高亮断言，扫描 ${files} 个文件、${lines} 行；诊断格式和列号正确。`);
}
main().catch(error => { console.error(error); process.exitCode = 1; });
