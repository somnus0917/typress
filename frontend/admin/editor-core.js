import { toast } from './utils.js';
import { uploadImageFile, extractImageFilesFromDataTransfer } from './api.js';

function withTimeout(promise, ms) {
  return new Promise((resolve, reject) => {
    const t = window.setTimeout(() => reject(new Error('timeout')), ms);
    promise.then(
      (v) => { window.clearTimeout(t); resolve(v); },
      (e) => { window.clearTimeout(t); reject(e); }
    );
  });
}

let cmModulesPromise = null;
let cmLoadFailed = false;

async function tryLoadCodeMirror() {
  if (cmLoadFailed) return null;
  if (cmModulesPromise) return cmModulesPromise;
  cmModulesPromise = (async () => {
    const ver = new URL(import.meta.url).searchParams.get('v');
    const cmBase = '/static/admin/vendor/cm6-typst.js';
    const mod = await import(ver ? `${cmBase}?v=${encodeURIComponent(ver)}` : cmBase);
    return {
      cmState: mod.cmState,
      cmView: mod.cmView,
      cmCommands: mod.cmCommands,
      bracketMatching: mod.bracketMatching,
      typstLanguageExtension: mod.typstLanguageExtension,
    };
  })();
  try {
    return await cmModulesPromise;
  } catch {
    cmLoadFailed = true;
    cmModulesPromise = null;
    return null;
  }
}

function attachImageDropAndPaste(host, editorApi, onUploadStatus) {
  const handleFiles = async (files) => {
    if (!files.length) return;
    for (const file of files) {
      onUploadStatus?.(`正在上传 ${file.name || '图片'}…`);
      try {
        const res = await uploadImageFile(file);
        const snippet = res.snippet || `#pic("${res.url}", alt: "${file.name || 'image'}")`;
        editorApi.insertAtCursor(snippet + '\n');
        toast('图片已上传并插入', 'success');
      } catch (err) {
        toast(`图片上传失败：${err.message}`, 'error');
      } finally {
        onUploadStatus?.('');
      }
    }
  };

  host.addEventListener('paste', (e) => {
    const files = extractImageFilesFromDataTransfer(e.clipboardData);
    if (files.length) {
      e.preventDefault();
      handleFiles(files);
    }
  });

  host.addEventListener('dragover', (e) => {
    if (e.dataTransfer && Array.from(e.dataTransfer.types || []).includes('Files')) {
      e.preventDefault();
      host.classList.add('is-drop-target');
    }
  });

  host.addEventListener('dragleave', (e) => {
    if (e.target === host) host.classList.remove('is-drop-target');
  });

  host.addEventListener('drop', (e) => {
    host.classList.remove('is-drop-target');
    const files = extractImageFilesFromDataTransfer(e.dataTransfer);
    if (files.length) {
      e.preventDefault();
      handleFiles(files);
    }
  });

  return handleFiles;
}

function createTextareaEditor(host, { value, placeholder, onChange, onSave }) {
  const ta = document.createElement('textarea');
  ta.className = 'textarea textarea-mono';
  ta.value = value || '';
  ta.spellcheck = false;
  if (placeholder) ta.placeholder = placeholder;
  host.innerHTML = '';
  host.appendChild(ta);

  let composing = false;
  ta.addEventListener('compositionstart', () => { composing = true; });
  ta.addEventListener('compositionend', () => { composing = false; });

  ta.addEventListener('input', () => {
    onChange?.(ta.value);
  });

  ta.addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      e.stopPropagation();
      onSave?.();
      return;
    }
    if (e.key === 'Tab') {
      e.preventDefault();
      const start = ta.selectionStart;
      const end = ta.selectionEnd;
      const val = ta.value;
      if (e.shiftKey) {
        const lineStart = val.lastIndexOf('\n', start - 1) + 1;
        if (val.slice(lineStart, lineStart + 2) === '  ') {
          ta.value = val.slice(0, lineStart) + val.slice(lineStart + 2);
          ta.selectionStart = Math.max(lineStart, start - 2);
          ta.selectionEnd = Math.max(lineStart, end - 2);
          onChange?.(ta.value);
        }
      } else {
        ta.value = val.slice(0, start) + '  ' + val.slice(end);
        ta.selectionStart = ta.selectionEnd = start + 2;
        onChange?.(ta.value);
      }
    }
  });

  return {
    kind: 'textarea',
    getValue: () => ta.value,
    setValue: (v) => { ta.value = v || ''; },
    getSelection: () => ({
      start: ta.selectionStart ?? 0,
      end: ta.selectionEnd ?? 0,
    }),
    isFocused: () => document.activeElement === ta,
    getScrollTop: () => ta.scrollTop,
    isComposing: () => composing,
    onCompositionEnd: (cb) => ta.addEventListener('compositionend', cb, { once: true }),
    insertAtCursor: (text) => {
      const start = ta.selectionStart ?? ta.value.length;
      const end = ta.selectionEnd ?? ta.value.length;
      ta.value = ta.value.slice(0, start) + text + ta.value.slice(end);
      const nextPos = start + text.length;
      ta.selectionStart = ta.selectionEnd = nextPos;
      ta.focus();
      onChange?.(ta.value);
    },
    jumpTo: (line, column = 1) => {
      const targetLine = Math.max(1, Number(line) || 1);
      const targetCol = Math.max(1, Number(column) || 1);
      const lines = ta.value.split('\n');
      const clampedLine = Math.min(targetLine, lines.length);
      let offset = 0;
      for (let i = 0; i < clampedLine - 1; i++) {
        offset += lines[i].length + 1;
      }
      const lineText = lines[clampedLine - 1] || '';
      const colOffset = Math.min(targetCol - 1, lineText.length);
      const pos = offset + colOffset;
      ta.focus();
      ta.setSelectionRange(pos, pos);
      const cs = window.getComputedStyle(ta);
      const lh = parseFloat(cs.lineHeight) || 20;
      ta.scrollTop = Math.max(0, (clampedLine - 1) * lh - ta.clientHeight * 0.35);
    },
    destroy: () => { ta.remove(); },
  };
}

function createCodeEditor(host, { value, placeholder, onChange, onSave, enableUpload, onUploadStatus, onEngineReady }) {
  // Render fallback textarea immediately and return synchronously so initial preview never blocks on CDN
  let destroyed = false;
  let active = createTextareaEditor(host, { value, placeholder, onChange, onSave });

  const proxy = {
    getValue: () => active.getValue(),
    setValue: (v) => active.setValue(v),
    insertAtCursor: (text) => active.insertAtCursor(text),
    jumpTo: (line, column) => active.jumpTo?.(line, column),
    destroy: () => {
      destroyed = true;
      active.destroy();
    },
    get kind() { return active.kind; },
  };

  let handleUploadFiles = null;
  if (enableUpload) {
    handleUploadFiles = attachImageDropAndPaste(host, proxy, onUploadStatus);
  }
  proxy.uploadFiles = (files) => handleUploadFiles?.(files);

  // Attempt dynamic ESM import of CodeMirror 6 in background
  tryLoadCodeMirror().then((cm) => {
    if (!cm || destroyed || !host.isConnected) return;

    const upgradeToCm = () => {
      if (destroyed || !host.isConnected) return;
      try {
        const currentValue = active.getValue();
        const wasFocused = typeof active.isFocused === 'function' ? active.isFocused() : false;
        const sel = typeof active.getSelection === 'function'
          ? active.getSelection()
          : { start: 0, end: 0 };
        const scrollTop = typeof active.getScrollTop === 'function' ? active.getScrollTop() : 0;

        const clamp = (n) => Math.max(0, Math.min(n, currentValue.length));
        const anchor = clamp(sel.start);
        const head = clamp(sel.end);

        const { cmState, cmView, cmCommands, bracketMatching, typstLanguageExtension } = cm;
        const langExts = typstLanguageExtension ? typstLanguageExtension() : [];
        const extensions = [
          cmView.lineNumbers(),
          cmView.highlightActiveLine(),
          cmView.highlightActiveLineGutter?.(),
          bracketMatching?.(),
          ...langExts,
          cmView.EditorView.lineWrapping,
          cmCommands.history(),
          cmView.EditorView.domEventHandlers({
            keydown(e) {
              if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
                e.preventDefault();
                e.stopPropagation();
                onSave?.();
                return true;
              }
              return false;
            },
          }),
          cmView.keymap.of([
            cmCommands.indentWithTab,
            ...cmCommands.defaultKeymap,
            ...cmCommands.historyKeymap,
          ]),
          cmView.EditorView.updateListener.of((update) => {
            if (update.docChanged) {
              onChange?.(update.state.doc.toString());
            }
          }),
          cmView.EditorView.theme({
            '&': { height: '100%', backgroundColor: 'transparent' },
            '.cm-gutters': {
              backgroundColor: 'var(--admin-surface-alt)',
              borderRight: '1px solid var(--admin-border)',
              color: 'var(--admin-text-muted)',
            },
            '.cm-content': { padding: '12px 0' },
          }),
        ].filter(Boolean);

        const docState = cmState.EditorState.create({
          doc: currentValue,
          selection: { anchor, head },
          extensions,
        });

        active.destroy();
        const view = new cmView.EditorView({ state: docState, parent: host });

        if (scrollTop > 0 && view.scrollDOM) {
          view.scrollDOM.scrollTop = scrollTop;
        }
        if (wasFocused) {
          view.focus();
        }

        active = {
          kind: 'codemirror6',
          getValue: () => view.state.doc.toString(),
          setValue: (v) => {
            view.dispatch({
              changes: { from: 0, to: view.state.doc.length, insert: v || '' },
            });
          },
          insertAtCursor: (text) => {
            const range = view.state.selection.main;
            view.dispatch({
              changes: { from: range.from, to: range.to, insert: text },
              selection: { anchor: range.from + text.length },
            });
            view.focus();
          },
          jumpTo: (line, column = 1) => {
            const doc = view.state.doc;
            const clampedLine = Math.max(1, Math.min(Number(line) || 1, doc.lines));
            const lineInfo = doc.line(clampedLine);
            const colOffset = Math.max(0, Math.min((Number(column) || 1) - 1, lineInfo.length));
            const pos = lineInfo.from + colOffset;
            view.dispatch({
              selection: { anchor: pos },
              effects: cmView.EditorView.scrollIntoView(pos, { y: 'center' }),
            });
            view.focus();
          },
          destroy: () => view.destroy(),
        };

        onEngineReady?.('codemirror6');
      } catch {
        cmLoadFailed = true;
      }
    };

    if (typeof active.isComposing === 'function' && active.isComposing()) {
      active.onCompositionEnd?.(upgradeToCm);
    } else {
      upgradeToCm();
    }
  });

  return proxy;
}

export { withTimeout, tryLoadCodeMirror, attachImageDropAndPaste, createTextareaEditor, createCodeEditor };
