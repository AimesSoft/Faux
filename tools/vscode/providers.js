'use strict';

function toVscodeRange(vscode, range) {
  const startLine = Math.max(0, range?.start?.line ?? 0);
  const startChar = Math.max(0, range?.start?.character ?? 0);
  const endLine = Math.max(startLine, range?.end?.line ?? startLine);
  const endChar =
    endLine === startLine
      ? Math.max(startChar, range?.end?.character ?? startChar)
      : Math.max(0, range?.end?.character ?? 0);
  return new vscode.Range(startLine, startChar, endLine, endChar);
}

function encloseRange(vscode, outer, inner) {
  const start = outer.start.isBeforeOrEqual(inner.start) ? outer.start : inner.start;
  const end = outer.end.isAfterOrEqual(inner.end) ? outer.end : inner.end;
  return new vscode.Range(start, end);
}

function toSymbolKind(vscode, node) {
  const SK = vscode.SymbolKind;
  switch (node.kind) {
    case 'struct':
    case 'unique struct':
      return node.role === 'event' ? SK.Event : SK.Struct;
    case 'enum':
      return SK.Enum;
    case 'interface':
      return SK.Interface;
    case 'impl':
    case 'extend':
      return SK.Namespace;
    case 'fn':
    case 'task':
    case 'action':
    case 'generate':
      return SK.Function;
    case 'entry':
      return node.hasBody ? SK.Function : SK.Module;
    case 'method':
      return SK.Method;
    case 'field':
    case 'clause':
    case 'assoc_place':
      return SK.Field;
    case 'variant':
      return SK.EnumMember;
    case 'assoc_type':
      return SK.TypeParameter;
    case 'const':
    case 'define':
      return SK.Constant;
    case 'registry':
    case 'form':
    case 'stage':
      return SK.Module;
    case 'patch':
      return SK.Operator;
    case 'anchor':
      return SK.Key;
    default:
      return SK.Variable;
  }
}

function toCompletionKind(vscode, kind) {
  const CK = vscode.CompletionItemKind;
  switch (kind) {
    case 'keyword':
      return CK.Keyword;
    case 'type':
      return CK.TypeParameter;
    case 'struct':
      return CK.Struct;
    case 'interface':
      return CK.Interface;
    case 'enum':
      return CK.Enum;
    case 'enumMember':
      return CK.EnumMember;
    case 'event':
      return CK.Event;
    case 'function':
      return CK.Function;
    case 'method':
      return CK.Method;
    case 'field':
      return CK.Field;
    case 'module':
      return CK.Module;
    case 'constant':
      return CK.Constant;
    case 'anchor':
    case 'selector':
      return CK.Reference;
    case 'snippet':
      return CK.Snippet;
    default:
      return CK.Variable;
  }
}

function createProviders(index, vscodeLib) {
  const vscode = vscodeLib || require('vscode');

  function ensureSynced(document) {
    if (document.uri.scheme === 'file') {
      const existing = index.getDocument(document.uri.fsPath);
      const text = document.getText();
      if (!existing || existing.text !== text) {
        index.updateDocument(document.uri.fsPath, text);
      }
    }
  }

  const documentSymbolProvider = {
    provideDocumentSymbols(document) {
      ensureSynced(document);
      const nodes = index.getDocumentSymbols(document.uri.fsPath);
      const convert = node => {
        const sel = toVscodeRange(vscode, node.selectionRange || node.range);
        const full = encloseRange(vscode, toVscodeRange(vscode, node.range || node.selectionRange), sel);
        const sym = new vscode.DocumentSymbol(
          node.name || '<anonymous>',
          node.detail || '',
          toSymbolKind(vscode, node),
          full,
          sel
        );
        if (node.children && node.children.length > 0) {
          sym.children = node.children.map(convert);
        }
        return sym;
      };
      return nodes.map(convert);
    },
  };

  const definitionProvider = {
    provideDefinition(document, position) {
      ensureSynced(document);
      const hits = index.findDefinitions(document.uri.fsPath, position.line, position.character);
      if (!hits.length) return null;
      return hits.map(
        hit => new vscode.Location(vscode.Uri.file(hit.filePath), toVscodeRange(vscode, hit.selectionRange || hit.range))
      );
    },
  };

  const hoverProvider = {
    provideHover(document, position) {
      ensureSynced(document);
      const info = index.getHover(document.uri.fsPath, position.line, position.character);
      if (!info) return null;
      const md = new vscode.MarkdownString(info.contents);
      md.isTrusted = false;
      const range = info.range ? toVscodeRange(vscode, info.range) : undefined;
      return new vscode.Hover(md, range);
    },
  };

  const completionProvider = {
    provideCompletionItems(document, position, _token, context) {
      ensureSynced(document);
      // 仅在 `at ` 或 `at ... > ` 上下文响应空格触发，避免普通打字频繁弹窗
      if (context && context.triggerCharacter === ' ') {
        const linePrefix = document.lineAt(position.line).text.slice(0, position.character);
        if (!/\bat\s+$/.test(linePrefix) && !/\bat\b[^{]*>\s+$/.test(linePrefix)) {
          return undefined;
        }
      }
      const rawItems = index.getCompletions(document.uri.fsPath, position.line, position.character);
      return rawItems.map(entry => {
        const item = new vscode.CompletionItem(entry.label, toCompletionKind(vscode, entry.kind));
        if (entry.detail) item.detail = entry.detail;
        if (entry.documentation) {
          const md = new vscode.MarkdownString(entry.documentation);
          md.isTrusted = false;
          item.documentation = md;
        }
        if (entry.insertText && entry.insertText !== entry.label) {
          item.insertText = entry.insertText;
        }
        return item;
      });
    },
  };

  return {
    documentSymbolProvider,
    definitionProvider,
    hoverProvider,
    completionProvider,
  };
}

function registerProviders(context, index, vscodeLib) {
  const vscode = vscodeLib || require('vscode');
  const selector = { language: 'faux', scheme: 'file' };
  const providers = createProviders(index, vscode);
  context.subscriptions.push(
    vscode.languages.registerDocumentSymbolProvider(selector, providers.documentSymbolProvider),
    vscode.languages.registerDefinitionProvider(selector, providers.definitionProvider),
    vscode.languages.registerHoverProvider(selector, providers.hoverProvider),
    vscode.languages.registerCompletionItemProvider(selector, providers.completionProvider, '.', '#', ' ')
  );
  return providers;
}

module.exports = {
  createProviders,
  registerProviders,
};
