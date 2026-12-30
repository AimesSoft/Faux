'use strict';

const fsSync = require('node:fs');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');

const SUMMARY_LINE_RE = /^\d+\s*处错误$/;
const WIN_DIAG_RE = /^([A-Za-z]:[\\/][^:\r\n]+):(\d+):(\d+):\s*(.*)$/;
const GENERIC_DIAG_RE = /^(.+?):(\d+):(\d+):\s*(.*)$/;

function inputs(root, text) {
  const manifest = JSON.parse(text);
  const args = [];
  const files = new Set();
  for (const key of ['base', 'mods']) {
    if (!Array.isArray(manifest?.[key])) throw Error(`清单缺少数组 ${key}`);
    for (const entry of manifest[key]) {
      if (typeof entry !== 'string' || !entry.endsWith('.fox')) throw Error(`${key} 中需要 .fox 文件路径`);
      const file = path.resolve(root, entry);
      if (files.has(file)) throw Error(`重复的文件：${entry}`);
      files.add(file);
      if (key === 'mods') args.push('--mod');
      args.push(file);
    }
  }
  if (!files.size) throw Error('清单中没有源文件');
  return { files, args };
}

function normalizeForLookup(p) {
  const slashed = p.replace(/\\/g, '/');
  if (process.platform === 'win32' || /^[A-Za-z]:\//.test(slashed)) {
    return slashed.toLowerCase();
  }
  return slashed;
}

function pathLookupKey(p) {
  const resolved = path.resolve(p);
  return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
}

function buildLookupMap(files, pathMap) {
  const exact = new Map();
  const norm = new Map();
  const add = (key, target) => {
    exact.set(key, target);
    norm.set(normalizeForLookup(key), target);
  };
  if (files) {
    for (const f of files) add(f, f);
  }
  if (pathMap) {
    for (const [tempPath, realPath] of pathMap) add(tempPath, realPath);
  }
  return {
    resolve(rawPath) {
      if (exact.has(rawPath)) return exact.get(rawPath);
      const n = normalizeForLookup(rawPath);
      if (norm.has(n)) return norm.get(n);
      return null;
    },
  };
}

function parseDiagnosticLine(line) {
  let match = WIN_DIAG_RE.exec(line);
  if (!match) match = GENERIC_DIAG_RE.exec(line);
  if (!match) return null;
  return {
    file: match[1],
    row: Math.max(0, Number(match[2]) - 1),
    col: Math.max(0, Number(match[3]) - 1),
    message: match[4],
  };
}

function messages(stderr, files, options = {}) {
  const groups = new Map();
  const lookup = buildLookupMap(files, options.pathMap);
  const fallbackFile =
    options.fallbackFile !== undefined
      ? options.fallbackFile
      : files && typeof files[Symbol.iterator] === 'function'
        ? files[Symbol.iterator]().next().value || null
        : null;

  const pushIssue = (file, issue) => {
    if (!groups.has(file)) groups.set(file, []);
    groups.get(file).push(issue);
  };

  for (const rawLine of String(stderr || '').split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    if (!trimmed || SUMMARY_LINE_RE.test(trimmed)) continue;

    const parsed = parseDiagnosticLine(rawLine);
    if (parsed) {
      const target = lookup.resolve(parsed.file);
      if (!target) continue;
      pushIssue(target, { row: parsed.row, col: parsed.col, message: parsed.message });
      continue;
    }

    // 无行列号的全局错误行回退到入口文件第 0 行
    if (fallbackFile) {
      pushIssue(fallbackFile, { row: 0, col: 0, message: trimmed });
    }
  }
  return groups;
}

function columns(line, col) {
  const chars = Array.from(line || '');
  const clamped = Math.max(0, Math.min(col, chars.length));
  const start = chars.slice(0, clamped).join('').length;
  return [start, start + (chars[clamped]?.length || 0)];
}

function resolveCompiler(root, compilerPath) {
  const cmd = (compilerPath || 'fauxc').trim() || 'fauxc';
  if (cmd.startsWith('.') || cmd.includes('/') || cmd.includes('\\')) {
    const resolved = path.resolve(root, cmd);
    if (process.platform === 'win32' && !resolved.toLowerCase().endsWith('.exe')) {
      const withExe = `${resolved}.exe`;
      if (fsSync.existsSync(withExe)) return withExe;
    }
    return resolved;
  }
  return cmd;
}

function spawnCompiler(cmd, args, cwd, signal) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      resolve({ aborted: true, code: null, stdout: '', stderr: '' });
      return;
    }

    const child = spawn(cmd, args, {
      cwd,
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });

    let stdout = '';
    let stderr = '';
    let settled = false;
    const MAX_BYTES = 8 * 1024 * 1024;

    const finish = fn => {
      if (settled) return;
      settled = true;
      if (signal) signal.removeEventListener('abort', onAbort);
      fn();
    };

    const onAbort = () => {
      try {
        child.kill();
      } catch {
        // ignore
      }
      finish(() => resolve({ aborted: true, code: null, stdout, stderr }));
    };

    if (signal) signal.addEventListener('abort', onAbort, { once: true });

    child.stdout.on('data', chunk => {
      if (stdout.length < MAX_BYTES) stdout += chunk.toString('utf8');
    });
    child.stderr.on('data', chunk => {
      if (stderr.length < MAX_BYTES) stderr += chunk.toString('utf8');
    });

    child.on('error', err => {
      finish(() => reject(err));
    });

    child.on('close', code => {
      finish(() => resolve({ aborted: false, code, stdout, stderr }));
    });
  });
}

/**
 * 支持未保存缓冲区实时诊断：仅对属于当前项目的脏文件在 os.tmpdir() 创建隔离副本，
 * 通过 spawn + AbortSignal 调用 fauxc，把诊断路径映射回真实文件并在 finally 清理临时目录。
 */
async function checkProjectWithOverrides({ configPath, compilerPath = 'fauxc', dirtyFiles = null, signal = null }) {
  const absConfig = path.resolve(configPath);
  const root = path.dirname(absConfig);

  const normalizedDirty = new Map();
  if (dirtyFiles instanceof Map) {
    for (const [k, v] of dirtyFiles) {
      normalizedDirty.set(pathLookupKey(k), v);
    }
  } else if (dirtyFiles && typeof dirtyFiles === 'object') {
    for (const [k, v] of Object.entries(dirtyFiles)) {
      normalizedDirty.set(pathLookupKey(k), v);
    }
  }

  let manifestText;
  if (normalizedDirty.has(pathLookupKey(absConfig))) {
    manifestText = normalizedDirty.get(pathLookupKey(absConfig));
  } else {
    try {
      manifestText = await fs.readFile(absConfig, 'utf8');
    } catch (err) {
      if (err && err.code === 'ENOENT') {
        return { skipped: true, aborted: false, diagnostics: new Map(), stderr: '' };
      }
      throw err;
    }
  }

  const { files, args } = inputs(root, manifestText);
  const entryFile = files.values().next().value || absConfig;

  const projectDirtyFiles = [];
  for (const file of files) {
    if (normalizedDirty.has(pathLookupKey(file))) {
      projectDirtyFiles.push(file);
    }
  }

  let tempDir = null;
  const realToTemp = new Map();
  const tempToReal = new Map();

  try {
    if (projectDirtyFiles.length > 0) {
      tempDir = await fs.mkdtemp(path.join(os.tmpdir(), 'faux-check-'));
      for (let idx = 0; idx < projectDirtyFiles.length; idx++) {
        const realFile = projectDirtyFiles[idx];
        const base = path.basename(realFile);
        const safeName = base.endsWith('.fox') ? `${idx}_${base}` : `${idx}_${base}.fox`;
        const tempFile = path.join(tempDir, safeName);
        await fs.writeFile(tempFile, normalizedDirty.get(pathLookupKey(realFile)), 'utf8');
        realToTemp.set(realFile, tempFile);
        tempToReal.set(tempFile, realFile);
      }
    }

    const spawnArgs = args.map(arg => (arg === '--mod' ? arg : realToTemp.get(arg) || arg));
    const compiler = resolveCompiler(root, compilerPath);
    const result = await spawnCompiler(compiler, spawnArgs, root, signal);

    if (result.aborted) {
      return { skipped: false, aborted: true, diagnostics: new Map(), stderr: result.stderr };
    }

    if (result.code === 0) {
      return { skipped: false, aborted: false, diagnostics: new Map(), stderr: result.stderr };
    }

    const rawGroups = messages(result.stderr, files, {
      pathMap: tempToReal,
      fallbackFile: entryFile,
    });

    if (!rawGroups.size) {
      const detail = result.stderr.trim() || `退出码 ${result.code}`;
      throw Error(`无法完成检查：${detail}`);
    }

    const diagnostics = new Map();
    for (const [realFile, issues] of rawGroups) {
      let text = normalizedDirty.get(pathLookupKey(realFile));
      if (text === undefined) {
        text = await fs.readFile(realFile, 'utf8').catch(() => '');
      }
      const fileLines = text.split(/\r?\n/);
      diagnostics.set(
        realFile,
        issues.map(({ row, col, message }) => {
          const safeRow = Math.max(0, Math.min(row, Math.max(0, fileLines.length - 1)));
          const [startCol, endCol] = columns(fileLines[safeRow] || '', col);
          return { row: safeRow, col, startCol, endCol, message };
        })
      );
    }

    return { skipped: false, aborted: false, diagnostics, stderr: result.stderr };
  } finally {
    if (tempDir) {
      await fs.rm(tempDir, { recursive: true, force: true }).catch(() => {});
    }
  }
}

module.exports = {
  inputs,
  messages,
  columns,
  parseDiagnosticLine,
  checkProjectWithOverrides,
};
