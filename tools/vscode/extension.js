const vscode = require('vscode');
const path = require('node:path');
const fs = require('node:fs/promises');
const {execFile} = require('node:child_process');
const {promisify} = require('node:util');
const {inputs, messages, columns} = require('./check');
const run = promisify(execFile);

function activate(context) {
  const states = new Map();
  async function check(folder) {
    const root = folder.uri.fsPath;
    let state = states.get(root);
    if (!state) {
      state = {collection: vscode.languages.createDiagnosticCollection('Faux')};
      states.set(root, state);
      context.subscriptions.push(state.collection);
    }
    state.controller?.abort();
    const controller = new AbortController();
    state.controller = controller;
    const manifest = vscode.Uri.file(path.join(root, 'faux.json'));
    const entries = [];
    try {
      const text = await fs.readFile(manifest.fsPath, 'utf8').catch(error => {
        if (error.code === 'ENOENT') return null;
        throw error;
      });
      if (text !== null) {
        const {files, args} = inputs(root, text);
        const compiler = vscode.workspace.getConfiguration('faux', folder.uri).get('compilerPath');
        try {
          await run(compiler, args, {cwd: root, signal: controller.signal, maxBuffer: 8 * 1024 * 1024});
        } catch (error) {
          const groups = messages(error.stderr || '', files);
          if (!groups.size) throw Error(`无法完成检查：${error.stderr?.trim() || error.code || error.message}`);
          for (const [file, issues] of groups) {
            const lines = (await fs.readFile(file, 'utf8')).split('\n');
            entries.push([vscode.Uri.file(file), issues.map(({row, col, message}) => {
              const [start, end] = columns(lines[row] || '', col);
              return new vscode.Diagnostic(new vscode.Range(row, start, row, end), message);
            })]);
          }
        }
      }
    } catch (error) {
      entries.push([manifest, [new vscode.Diagnostic(new vscode.Range(0, 0, 0, 1), `Faux：${error.message}`)]]);
    }
    if (!controller.signal.aborted) {
      state.collection.clear();
      state.collection.set(entries);
    }
  }
  context.subscriptions.push(vscode.workspace.onDidSaveTextDocument(doc => {
    const folder = vscode.workspace.getWorkspaceFolder(doc.uri);
    if (folder?.uri.scheme === 'file' && (doc.languageId === 'faux' || doc.uri.fsPath === path.join(folder.uri.fsPath, 'faux.json'))) check(folder);
  }), vscode.workspace.onDidChangeWorkspaceFolders(event => {
    for (const folder of event.removed) {
      const state = states.get(folder.uri.fsPath);
      state?.controller.abort();
      state?.collection.dispose();
      states.delete(folder.uri.fsPath);
    }
  }), {dispose() { for (const state of states.values()) state.controller.abort(); }});
}
module.exports = {activate};
