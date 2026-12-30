'use strict';

const vscode = require('vscode');
const path = require('node:path');
const fs = require('node:fs/promises');
const { checkProjectWithOverrides } = require('./check');
const { WorkspaceIndex } = require('./indexer');
const { registerProviders } = require('./providers');

function activate(context) {
  const index = new WorkspaceIndex();
  const states = new Map(); // folderRoot -> { collection, controller, timer }

  // 启动时扫描工作区全部 .fox 文件，并同步当前已打开的缓冲区
  for (const folder of vscode.workspace.workspaceFolders || []) {
    if (folder.uri.scheme === 'file') {
      index.scanDirectory(folder.uri.fsPath);
    }
  }
  for (const doc of vscode.workspace.textDocuments) {
    if (doc.uri.scheme === 'file' && doc.languageId === 'faux') {
      index.updateDocument(doc.uri.fsPath, doc.getText());
    }
  }

  // 注册轻量实时语言服务：大纲、跳转定义、悬停文档、上下文补全
  registerProviders(context, index, vscode);

  function getOrCreateState(root) {
    let state = states.get(root);
    if (!state) {
      state = {
        collection: vscode.languages.createDiagnosticCollection(`Faux:${path.basename(root)}`),
        controller: null,
        timer: null,
      };
      states.set(root, state);
      context.subscriptions.push(state.collection);
    }
    return state;
  }

  function collectDirtyFiles() {
    const dirty = new Map();
    for (const doc of vscode.workspace.textDocuments) {
      if (doc.uri.scheme !== 'file' || !doc.isDirty) continue;
      const fsPath = doc.uri.fsPath;
      if (doc.languageId === 'faux' || path.basename(fsPath) === 'faux.json') {
        dirty.set(fsPath, doc.getText());
      }
    }
    return dirty;
  }

  async function runCheck(folder) {
    if (!folder || folder.uri.scheme !== 'file') return;
    const root = folder.uri.fsPath;
    const state = getOrCreateState(root);

    if (state.timer) {
      clearTimeout(state.timer);
      state.timer = null;
    }
    state.controller?.abort();
    const controller = new AbortController();
    state.controller = controller;

    const configPath = path.join(root, 'faux.json');
    const config = vscode.workspace.getConfiguration('faux', folder.uri);
    const compilerPath = config.get('compilerPath', 'fauxc');
    const dirtyFiles = collectDirtyFiles();

    const entries = [];
    try {
      const result = await checkProjectWithOverrides({
        configPath,
        compilerPath,
        dirtyFiles,
        signal: controller.signal,
      });

      if (result.aborted || controller.signal.aborted) return;

      if (result.skipped) {
        // 工作区没有 faux.json 时静默跳过外部编译检查，不污染诊断
        state.collection.clear();
        return;
      }

      for (const [file, issues] of result.diagnostics) {
        entries.push([
          vscode.Uri.file(file),
          issues.map(({ row, startCol, endCol, message }) => {
            const safeEnd = endCol > startCol ? endCol : startCol + 1;
            return new vscode.Diagnostic(new vscode.Range(row, startCol, row, safeEnd), message);
          }),
        ]);
      }
    } catch (error) {
      if (controller.signal.aborted) return;
      entries.push([
        vscode.Uri.file(configPath),
        [new vscode.Diagnostic(new vscode.Range(0, 0, 0, 1), `Faux：${error.message}`)],
      ]);
    }

    if (!controller.signal.aborted) {
      state.collection.clear();
      state.collection.set(entries);
    }
  }

  function scheduleCheck(folder) {
    if (!folder || folder.uri.scheme !== 'file') return;
    const config = vscode.workspace.getConfiguration('faux', folder.uri);
    if (!config.get('checkOnType', true)) return;

    const debounceMs = Math.max(50, Number(config.get('checkDebounceMs', 350)) || 350);
    const root = folder.uri.fsPath;
    const state = getOrCreateState(root);

    if (state.timer) clearTimeout(state.timer);
    state.controller?.abort();
    state.timer = setTimeout(() => {
      state.timer = null;
      runCheck(folder);
    }, debounceMs);
  }

  function isRelevantDoc(doc, folder) {
    if (!folder || folder.uri.scheme !== 'file' || doc.uri.scheme !== 'file') return false;
    return doc.languageId === 'faux' || doc.uri.fsPath === path.join(folder.uri.fsPath, 'faux.json');
  }

  const watcher = vscode.workspace.createFileSystemWatcher('**/*.fox');
  const syncFromDiskIfNotDirty = async uri => {
    if (uri.scheme !== 'file') return;
    const openDoc = vscode.workspace.textDocuments.find(d => d.uri.scheme === 'file' && d.uri.fsPath === uri.fsPath);
    if (openDoc && openDoc.isDirty) return;
    try {
      const text = await fs.readFile(uri.fsPath, 'utf8');
      index.updateDocument(uri.fsPath, text);
    } catch {
      index.removeDocument(uri.fsPath);
    }
  };
  watcher.onDidCreate(syncFromDiskIfNotDirty);
  watcher.onDidChange(syncFromDiskIfNotDirty);
  watcher.onDidDelete(uri => {
    if (uri.scheme === 'file') index.removeDocument(uri.fsPath);
  });

  context.subscriptions.push(
    watcher,
    vscode.workspace.onDidOpenTextDocument(doc => {
      if (doc.uri.scheme === 'file' && doc.languageId === 'faux') {
        index.updateDocument(doc.uri.fsPath, doc.getText());
      }
    }),
    vscode.workspace.onDidChangeTextDocument(event => {
      const doc = event.document;
      if (doc.uri.scheme !== 'file') return;
      if (doc.languageId === 'faux') {
        index.updateDocument(doc.uri.fsPath, doc.getText());
      }
      const folder = vscode.workspace.getWorkspaceFolder(doc.uri);
      if (isRelevantDoc(doc, folder)) {
        scheduleCheck(folder);
      }
    }),
    vscode.workspace.onDidSaveTextDocument(doc => {
      if (doc.uri.scheme === 'file' && doc.languageId === 'faux') {
        index.updateDocument(doc.uri.fsPath, doc.getText());
      }
      const folder = vscode.workspace.getWorkspaceFolder(doc.uri);
      if (isRelevantDoc(doc, folder)) {
        runCheck(folder);
      }
    }),
    vscode.workspace.onDidCloseTextDocument(async doc => {
      if (doc.uri.scheme !== 'file' || doc.languageId !== 'faux') return;
      try {
        const diskText = await fs.readFile(doc.uri.fsPath, 'utf8');
        index.updateDocument(doc.uri.fsPath, diskText);
      } catch {
        index.removeDocument(doc.uri.fsPath);
      }
      const folder = vscode.workspace.getWorkspaceFolder(doc.uri);
      if (folder && doc.isDirty) {
        scheduleCheck(folder);
      }
    }),
    vscode.workspace.onDidChangeWorkspaceFolders(event => {
      for (const folder of event.added) {
        if (folder.uri.scheme === 'file') {
          index.scanDirectory(folder.uri.fsPath);
        }
      }
      for (const folder of event.removed) {
        const state = states.get(folder.uri.fsPath);
        if (state) {
          if (state.timer) clearTimeout(state.timer);
          state.controller?.abort();
          state.collection.dispose();
          states.delete(folder.uri.fsPath);
        }
      }
    }),
    {
      dispose() {
        for (const state of states.values()) {
          if (state.timer) clearTimeout(state.timer);
          state.controller?.abort();
        }
      },
    }
  );
}

module.exports = { activate };
