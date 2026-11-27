const path = require('node:path');

function inputs(root, text) {
  const manifest = JSON.parse(text);
  const args = [], files = new Set();
  for (const key of ['base', 'mods']) {
    if (!Array.isArray(manifest?.[key])) throw Error(`清单缺少数组 ${key}`);
    for (const entry of manifest[key]) {
      if (typeof entry !== 'string' || !entry.endsWith('.fx')) throw Error(`${key} 中需要 .fx 文件路径`);
      const file = path.resolve(root, entry);
      if (files.has(file)) throw Error(`重复的文件：${entry}`);
      files.add(file);
      if (key === 'mods') args.push('--mod');
      args.push(file);
    }
  }
  if (!files.size) throw Error('清单中没有源文件');
  return {files, args};
}

function messages(stderr, files) {
  const groups = new Map();
  for (const line of stderr.split(/\r?\n/)) {
    const match = /^(.+?):(\d+):(\d+): (.*)$/.exec(line);
    if (!match || !files.has(match[1])) continue;
    const [, file, row, col, message] = match;
    if (!groups.has(file)) groups.set(file, []);
    groups.get(file).push({row: Number(row) - 1, col: Number(col) - 1, message});
  }
  return groups;
}

function columns(line, col) {
  const chars = Array.from(line);
  const start = chars.slice(0, col).join('').length;
  return [start, start + (chars[col]?.length || 0)];
}

module.exports = {inputs, messages, columns};
