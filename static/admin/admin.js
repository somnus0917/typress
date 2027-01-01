// TyPress Zero-Node.js Admin SPA (Native ES Modules + CodeMirror 6 dynamic import w/ fallback)

const CSRF_HEADER = { 'X-Requested-With': 'typress' };
const MASKED_SECRET = '••••••••';

const PREVIEW_CUSTOM_CSS_ID = 'typress-preview-custom-css';

const state = {
  user: null,
  route: 'posts',
  editingPostId: null,
  postsQuery: { status: '', kind: '', tag: '', q: '', page: 1, per_page: 20 },
  editorInstance: null,
  previewTimer: null,
  draftSaveTimer: null,
  recompileTimer: null,
  dirty: false,
  lastHash: window.location.hash || '#/posts',
  keydownCleanup: null,
  shellCleanup: null,
};

const appEl = document.getElementById('app');
const toastEl = document.getElementById('toast-container');

// ---------------------------------------------------------------------------
// Utilities
// ---------------------------------------------------------------------------

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function toast(message, kind = 'info', duration = 3200) {
  const el = document.createElement('div');
  const kindClass = kind === 'error'
    ? ' is-error'
    : kind === 'success'
      ? ' is-success'
      : kind === 'warning'
        ? ' is-warning'
        : '';
  el.className = `toast${kindClass}`;
  el.textContent = message;
  toastEl.appendChild(el);
  window.setTimeout(() => {
    el.remove();
  }, duration);
}

function slugify(input) {
  return String(input || '')
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 80);
}

function formatDate(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return String(iso).slice(0, 16).replace('T', ' ');
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function toLocalDatetimeInput(iso) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function fromLocalDatetimeInput(val) {
  if (!val || !String(val).trim()) return null;
  const d = new Date(String(val).trim());
  if (Number.isNaN(d.getTime())) return null;
  return d.toISOString();
}

function getPublicUrl(slug, kind) {
  const encoded = encodeURIComponent(slug || '');
  return kind === 'page' ? `/${encoded}` : `/posts/${encoded}`;
}

function isScheduledPost(p) {
  if (!p || p.status !== 'published' || !p.published_at) return false;
  const t = new Date(p.published_at).getTime();
  return !Number.isNaN(t) && t > Date.now();
}

async function copyTextToClipboard(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {}
  }
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.setAttribute('readonly', '');
  ta.style.position = 'fixed';
  ta.style.top = '-9999px';
  ta.style.left = '-9999px';
  ta.style.opacity = '0';
  document.body.appendChild(ta);
  ta.focus();
  ta.select();
  let ok = false;
  try {
    ok = document.execCommand('copy');
  } catch {}
  document.body.removeChild(ta);
  return ok;
}

function toggleTheme() {
  const cur = document.documentElement.getAttribute('data-theme') === 'dark' ? 'dark' : 'light';
  const next = cur === 'dark' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', next);
  try {
    localStorage.setItem('typress-theme', next);
  } catch {}
}

function updatePreviewCustomCss(css) {
  let styleEl = document.getElementById(PREVIEW_CUSTOM_CSS_ID);
  if (!styleEl) {
    styleEl = document.createElement('style');
    styleEl.id = PREVIEW_CUSTOM_CSS_ID;
    document.head.appendChild(styleEl);
  }
  if (styleEl.textContent !== css) {
    styleEl.textContent = css;
  }
}

function removePreviewCustomCss() {
  document.getElementById(PREVIEW_CUSTOM_CSS_ID)?.remove();
}

async function apiFetch(url, options = {}) {
  const method = (options.method || 'GET').toUpperCase();
  const headers = new Headers(options.headers || {});
  if (method !== 'GET' && method !== 'HEAD' && method !== 'OPTIONS') {
    headers.set('X-Requested-With', CSRF_HEADER['X-Requested-With']);
  }
  if (options.json !== undefined) {
    headers.set('Content-Type', 'application/json');
  }
  const resp = await fetch(url, {
    credentials: 'same-origin',
    method,
    headers,
    body: options.json !== undefined ? JSON.stringify(options.json) : options.body,
  });

  if (resp.status === 401 && !url.includes('/api/auth/')) {
    state.user = null;
    renderLogin('登录状态已过期，请重新登录');
    throw new Error('Unauthorized');
  }

  if (options.responseType === 'blob') {
    if (!resp.ok) {
      let msg = `请求失败 (${resp.status})`;
      try {
        const errData = await resp.json();
        if (errData && (errData.error || errData.message)) msg = errData.error || errData.message;
      } catch {}
      throw new Error(msg);
    }
    return resp.blob();
  }

  let data = null;
  const text = await resp.text();
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { raw: text };
    }
  }

  if (!resp.ok) {
    const err = new Error((data && (data.error || data.message)) || `请求失败 (${resp.status})`);
    err.status = resp.status;
    err.data = data;
    throw err;
  }
  return data;
}

function cleanupActiveView() {
  if (state.previewTimer) {
    window.clearTimeout(state.previewTimer);
    state.previewTimer = null;
  }
  if (state.draftSaveTimer) {
    window.clearTimeout(state.draftSaveTimer);
    state.draftSaveTimer = null;
  }
  if (state.recompileTimer) {
    window.clearTimeout(state.recompileTimer);
    state.recompileTimer = null;
  }
  if (state.keydownCleanup) {
    state.keydownCleanup();
    state.keydownCleanup = null;
  }
  if (state.editorInstance && typeof state.editorInstance.destroy === 'function') {
    state.editorInstance.destroy();
  }
  state.editorInstance = null;
  state.dirty = false;
  removePreviewCustomCss();
}

// ---------------------------------------------------------------------------
// Image Upload Helper
// ---------------------------------------------------------------------------

async function uploadImageFile(file) {
  const form = new FormData();
  form.append('file', file, file.name || 'image.png');
  const data = await apiFetch('/api/admin/upload-image', {
    method: 'POST',
    body: form,
  });
  return data;
}

function extractImageFilesFromDataTransfer(dt) {
  if (!dt) return [];
  const files = [];
  if (dt.files && dt.files.length) {
    for (const f of dt.files) {
      if (f.type && f.type.startsWith('image/')) files.push(f);
    }
  }
  if (!files.length && dt.items && dt.items.length) {
    for (const item of dt.items) {
      if (item.kind === 'file' && item.type && item.type.startsWith('image/')) {
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    }
  }
  return files;
}

// ---------------------------------------------------------------------------
// CodeMirror 6 Dynamic ESM Loader + Enhanced Textarea Fallback
// ---------------------------------------------------------------------------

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
    const mod = await import('/static/admin/vendor/cm6-typst.js');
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

// ---------------------------------------------------------------------------
// Shell & Navigation
// ---------------------------------------------------------------------------

function navigate(hash) {
  if (window.location.hash === hash) {
    if (state.dirty && !window.confirm('当前有未保存的更改，确定要离开吗？')) {
      return;
    }
    state.dirty = false;
    state.lastHash = hash;
    handleRoute();
  } else {
    window.location.hash = hash;
  }
}

function renderShell(activeKey, bodyHtml, { fullscreen = false } = {}) {
  if (state.shellCleanup) {
    state.shellCleanup();
    state.shellCleanup = null;
  }
  document.body.classList.remove('admin-drawer-open');

  const sectionTitleMap = {
    posts: '文章管理',
    new: '新建文章',
    template: '全局模板',
    settings: '站点设置',
  };
  const sectionTitle = sectionTitleMap[activeKey] || '管理后台';

  appEl.innerHTML = `
    <div class="admin-shell">
      <div class="admin-drawer-backdrop" id="admin-drawer-backdrop" aria-hidden="true"></div>
      <aside class="admin-sidebar" id="admin-sidebar" aria-label="侧边导航">
        <div class="sidebar-brand-row">
          <a class="sidebar-brand" href="#/posts">
            <span class="site-brand-mark" aria-hidden="true">T</span>
            <span>TyPress</span>
          </a>
          <button type="button" class="admin-mobile-menu-btn" id="btn-admin-menu-close" aria-label="关闭菜单">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="18" y1="6" x2="6" y2="18"></line><line x1="6" y1="6" x2="18" y2="18"></line></svg>
          </button>
        </div>
        <nav class="sidebar-nav" aria-label="后台导航">
          <a class="sidebar-link${activeKey === 'posts' ? ' is-active' : ''}" href="#/posts">文章管理</a>
          <a class="sidebar-link${activeKey === 'new' ? ' is-active' : ''}" href="#/posts/new">新建文章</a>
          <a class="sidebar-link${activeKey === 'template' ? ' is-active' : ''}" href="#/template">全局模板</a>
          <a class="sidebar-link${activeKey === 'settings' ? ' is-active' : ''}" href="#/settings">站点设置</a>
          <a class="sidebar-link" href="/" target="_blank" rel="noopener">查看前台 ↗</a>
        </nav>
        <div class="sidebar-footer">
          <div class="sidebar-user">管理员：${esc(state.user?.username || 'admin')}</div>
          <div class="sidebar-footer-actions">
            <button type="button" class="btn btn-sm btn-ghost" id="btn-admin-theme">切换主题</button>
            <button type="button" class="btn btn-sm btn-ghost" id="btn-logout">退出</button>
          </div>
        </div>
      </aside>
      <main class="admin-main">
        <header class="admin-mobile-topbar">
          <button type="button" class="admin-mobile-menu-btn" id="btn-admin-menu-toggle" aria-label="打开菜单" aria-expanded="false" aria-controls="admin-sidebar">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="3" y1="6" x2="21" y2="6"></line><line x1="3" y1="12" x2="21" y2="12"></line><line x1="3" y1="18" x2="21" y2="18"></line></svg>
          </button>
          <a class="admin-mobile-brand" href="#/posts">
            <span class="site-brand-mark" aria-hidden="true">T</span>
            <span class="admin-mobile-title">${esc(sectionTitle)}</span>
          </a>
          <button type="button" class="admin-mobile-menu-btn" id="btn-admin-theme-mobile" aria-label="切换主题" title="切换主题">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"></circle><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"></path></svg>
          </button>
        </header>
        <div class="admin-content${fullscreen ? ' is-fullscreen' : ''}" id="admin-view">
          ${bodyHtml}
        </div>
      </main>
    </div>
  `;

  const toggleBtn = document.getElementById('btn-admin-menu-toggle');
  const closeBtn = document.getElementById('btn-admin-menu-close');
  const backdropEl = document.getElementById('admin-drawer-backdrop');
  const sidebarEl = document.getElementById('admin-sidebar');

  const setDrawerOpen = (open) => {
    document.body.classList.toggle('admin-drawer-open', open);
    toggleBtn?.setAttribute('aria-expanded', open ? 'true' : 'false');
    backdropEl?.setAttribute('aria-hidden', open ? 'false' : 'true');
  };

  toggleBtn?.addEventListener('click', () => {
    setDrawerOpen(!document.body.classList.contains('admin-drawer-open'));
  });
  closeBtn?.addEventListener('click', () => setDrawerOpen(false));
  backdropEl?.addEventListener('click', () => setDrawerOpen(false));
  sidebarEl?.querySelectorAll('.sidebar-link').forEach((link) => {
    link.addEventListener('click', () => setDrawerOpen(false));
  });

  const onShellKey = (e) => {
    if (e.key === 'Escape' && document.body.classList.contains('admin-drawer-open')) {
      setDrawerOpen(false);
    }
  };
  const mq = window.matchMedia('(min-width: 901px)');
  const onMqChange = (e) => {
    if (e.matches) setDrawerOpen(false);
  };
  window.addEventListener('keydown', onShellKey);
  if (typeof mq.addEventListener === 'function') {
    mq.addEventListener('change', onMqChange);
  } else if (typeof mq.addListener === 'function') {
    mq.addListener(onMqChange);
  }

  state.shellCleanup = () => {
    window.removeEventListener('keydown', onShellKey);
    if (typeof mq.removeEventListener === 'function') {
      mq.removeEventListener('change', onMqChange);
    } else if (typeof mq.removeListener === 'function') {
      mq.removeListener(onMqChange);
    }
    document.body.classList.remove('admin-drawer-open');
  };

  document.getElementById('btn-admin-theme')?.addEventListener('click', toggleTheme);
  document.getElementById('btn-admin-theme-mobile')?.addEventListener('click', toggleTheme);
  document.getElementById('btn-logout')?.addEventListener('click', async () => {
    if (state.dirty && !window.confirm('当前有未保存的更改，确定要离开吗？')) {
      return;
    }
    setDrawerOpen(false);
    try {
      await apiFetch('/api/auth/logout', { method: 'POST' });
    } catch {}
    state.user = null;
    renderLogin();
  });

  return document.getElementById('admin-view');
}

// ---------------------------------------------------------------------------
// Login View
// ---------------------------------------------------------------------------

function renderLogin(errorMsg = '', initialUsername = '') {
  cleanupActiveView();
  if (state.shellCleanup) {
    state.shellCleanup();
    state.shellCleanup = null;
  }
  document.body.classList.remove('admin-drawer-open');
  appEl.innerHTML = `
    <div class="login-shell">
      <div class="login-card">
        <div class="login-brand">
          <span class="site-brand-mark" aria-hidden="true">T</span>
          <h1 class="login-title">TyPress 管理后台</h1>
        </div>
        <p class="login-subtitle">使用管理员账号登录以管理 Typst 文章与模板。</p>
        <form class="login-form" id="login-form">
          ${errorMsg ? `<div class="login-error">${esc(errorMsg)}</div>` : ''}
          <div class="field">
            <label for="login-username">用户名</label>
            <input class="input" id="login-username" name="username" type="text" autocomplete="username" placeholder="admin" value="${esc(initialUsername)}" required>
          </div>
          <div class="field">
            <label for="login-password">密码</label>
            <input class="input" id="login-password" name="password" type="password" autocomplete="current-password" required>
          </div>
          <button class="btn btn-primary" type="submit" id="login-submit">登录</button>
          <a class="btn btn-ghost btn-sm" href="/">← 返回博客首页</a>
        </form>
      </div>
    </div>
  `;

  const usernameInput = document.getElementById('login-username');
  const passwordInput = document.getElementById('login-password');
  if (usernameInput && !usernameInput.value.trim()) {
    usernameInput.focus();
  } else if (passwordInput) {
    passwordInput.focus();
  }

  const form = document.getElementById('login-form');
  const submitBtn = document.getElementById('login-submit');
  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    submitBtn.disabled = true;
    submitBtn.textContent = '登录中…';
    const username = usernameInput.value.trim();
    const password = passwordInput.value;
    try {
      const data = await apiFetch('/api/auth/login', {
        method: 'POST',
        json: { username, password },
      });
      state.user = { username: data?.username || username };
      toast('登录成功', 'success');
      if (!window.location.hash || window.location.hash === '#/login') {
        navigate('#/posts');
      } else {
        state.lastHash = window.location.hash || '#/posts';
        handleRoute();
      }
    } catch (err) {
      renderLogin(err.message || '用户名或密码错误', username);
    }
  });
}

// ---------------------------------------------------------------------------
// Posts List View
// ---------------------------------------------------------------------------

async function renderPostsView() {
  cleanupActiveView();
  const q = state.postsQuery;
  const view = renderShell('posts', `
    <div class="view-header">
      <div>
        <h1 class="view-title">文章管理</h1>
        <p class="view-subtitle">创建、编辑、筛选与发布你的 Typst 博客文章与独立页面。</p>
      </div>
      <div class="view-header-actions">
        <button type="button" class="btn" id="btn-open-import">导入备份</button>
        <a class="btn" href="/api/admin/export" download>导出备份</a>
        <a class="btn btn-primary" href="#/posts/new">+ 新建文章</a>
      </div>
    </div>
    <div class="panel">
      <div class="filter-bar">
        <select class="select" id="filter-kind" aria-label="按类型筛选">
          <option value=""${q.kind === '' ? ' selected' : ''}>全部类型</option>
          <option value="post"${q.kind === 'post' ? ' selected' : ''}>文章</option>
          <option value="page"${q.kind === 'page' ? ' selected' : ''}>独立页面</option>
        </select>
        <select class="select" id="filter-status" aria-label="按状态筛选">
          <option value=""${q.status === '' ? ' selected' : ''}>全部状态</option>
          <option value="published"${q.status === 'published' ? ' selected' : ''}>已发布</option>
          <option value="draft"${q.status === 'draft' ? ' selected' : ''}>草稿</option>
        </select>
        <input class="input" id="filter-tag" type="text" placeholder="标签 slug 筛选…" value="${esc(q.tag)}" style="max-width: 170px;">
        <input class="input input-search" id="filter-q" type="search" placeholder="搜索标题 / 摘要 / slug…" value="${esc(q.q)}">
        <button class="btn" type="button" id="filter-apply">筛选</button>
      </div>
      <div class="data-table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>标题 / Slug</th>
              <th>状态</th>
              <th>标签</th>
              <th>更新时间</th>
              <th style="text-align:right;">操作</th>
            </tr>
          </thead>
          <tbody id="posts-tbody">
            <tr><td colspan="5" class="empty-row">加载中…</td></tr>
          </tbody>
        </table>
      </div>
      <div class="posts-cards" id="posts-cards">
        <div class="empty-row">加载中…</div>
      </div>
      <div class="table-footer" id="posts-pagination"></div>
    </div>

    <dialog id="import-backup-dialog" class="admin-modal" aria-label="导入 JSON 备份">
      <div class="admin-modal-box">
        <div class="admin-modal-header">
          <h2 class="admin-modal-title">导入 JSON 备份</h2>
          <button type="button" class="btn btn-sm btn-ghost" id="btn-close-import">关闭</button>
        </div>
        <div class="admin-modal-body">
          <p class="field-hint" style="margin:0 0 12px;">选择通过「导出备份」生成的 JSON 文件（<code>format_version: 1</code>）。默认仅恢复文章并跳过已存在的 slug，图床密钥会自动保留。</p>
          <div class="field">
            <label for="import-file-input">备份文件 (.json)</label>
            <input class="input" id="import-file-input" type="file" accept=".json,application/json">
          </div>
          <div id="import-summary-slot"></div>
          <div class="import-options-grid">
            <div class="field">
              <label for="import-mode">冲突处理策略</label>
              <select class="select" id="import-mode">
                <option value="skip_existing" selected>跳过已存在 slug（安全）</option>
                <option value="overwrite">覆盖已存在 slug（自动保存旧版本快照）</option>
              </select>
            </div>
            <label class="checkbox-label">
              <input type="checkbox" id="import-templates">
              同时导入并校验全局模板（会生成新的递增版本）
            </label>
            <label class="checkbox-label">
              <input type="checkbox" id="import-settings">
              同时导入站点设置（保留现有图床密钥）
            </label>
          </div>
        </div>
        <div class="admin-modal-footer">
          <span class="field-hint" id="import-error-slot" style="color:var(--admin-danger);"></span>
          <div style="display:flex;gap:8px;">
            <button type="button" class="btn btn-sm" id="btn-cancel-import">取消</button>
            <button type="button" class="btn btn-primary btn-sm" id="btn-submit-import" disabled>开始导入</button>
          </div>
        </div>
      </div>
    </dialog>
  `);

  const tbody = view.querySelector('#posts-tbody');
  const cardsEl = view.querySelector('#posts-cards');
  const pagEl = view.querySelector('#posts-pagination');

  async function loadPosts() {
    tbody.innerHTML = '<tr><td colspan="5" class="empty-row">加载中…</td></tr>';
    if (cardsEl) cardsEl.innerHTML = '<div class="empty-row">加载中…</div>';
    const params = new URLSearchParams();
    if (q.kind) params.set('kind', q.kind);
    if (q.status) params.set('status', q.status);
    if (q.tag) params.set('tag', q.tag);
    if (q.q) params.set('q', q.q);
    params.set('page', String(q.page));
    params.set('per_page', String(q.per_page));
    try {
      const data = await apiFetch(`/api/admin/posts?${params.toString()}`);
      const items = data.items || data.posts || (Array.isArray(data) ? data : []);
      const total = data.total ?? items.length;
      const page = data.page ?? q.page;
      const perPage = data.per_page ?? q.per_page;
      const totalPages = data.total_pages ?? Math.max(1, Math.ceil(total / perPage));

      if (!items.length) {
        tbody.innerHTML = '<tr><td colspan="5" class="empty-row">没有符合条件的文章。</td></tr>';
        if (cardsEl) cardsEl.innerHTML = '<div class="empty-row">没有符合条件的文章。</div>';
      } else {
        const mapped = items.map((p) => {
          const tags = Array.isArray(p.tags)
            ? p.tags.map((t) => (typeof t === 'string' ? t : t.name)).join(', ')
            : '';
          const isPage = p.kind === 'page';
          const isPinned = Boolean(p.pinned);
          const scheduled = isScheduledPost(p);
          const statusClass = scheduled
            ? 'status-scheduled'
            : (p.status === 'published' ? 'status-published' : 'status-draft');
          const statusLabel = scheduled
            ? '定时发布'
            : (p.status === 'published' ? '已发布' : '草稿');
          const publicUrl = getPublicUrl(p.slug, p.kind);
          const slugPath = isPage ? `/${p.slug}` : `/posts/${p.slug}`;
          const updatedAtText = formatDate(p.updated_at || p.published_at || p.created_at);
          return { p, tags, isPage, isPinned, scheduled, statusClass, statusLabel, publicUrl, slugPath, updatedAtText };
        });

        tbody.innerHTML = mapped.map(({ p, tags, isPage, isPinned, scheduled, statusClass, statusLabel, publicUrl, slugPath, updatedAtText }) => `
            <tr>
              <td>
                <div class="post-row-title-line">
                  <span class="post-row-title" data-edit="${esc(p.id)}">${esc(p.title)}</span>
                  ${isPage ? '<span class="mini-badge mini-badge-page">页面</span>' : ''}
                  ${isPinned ? '<span class="mini-badge mini-badge-pin">置顶</span>' : ''}
                </div>
                <div class="post-row-slug">${esc(slugPath)}</div>
              </td>
              <td>
                <span class="status-badge ${statusClass}">${statusLabel}</span>
                ${scheduled ? `<div class="status-subtext">${esc(formatDate(p.published_at))}</div>` : ''}
              </td>
              <td>${tags ? esc(tags) : '<span style="color:var(--admin-text-muted)">—</span>'}</td>
              <td style="font-variant-numeric:tabular-nums;">${esc(updatedAtText)}</td>
              <td>
                <div class="row-actions">
                  <button class="btn btn-sm" type="button" data-edit="${esc(p.id)}">编辑</button>
                  ${p.status === 'published' && !scheduled
                    ? `<a class="btn btn-sm btn-ghost" href="${publicUrl}" target="_blank" rel="noopener">预览</a>`
                    : ''}
                  <button class="btn btn-sm btn-danger" type="button" data-delete="${esc(p.id)}" data-title="${esc(p.title)}">删除</button>
                </div>
              </td>
            </tr>
          `).join('');

        if (cardsEl) {
          cardsEl.innerHTML = mapped.map(({ p, tags, isPage, isPinned, scheduled, statusClass, statusLabel, publicUrl, slugPath, updatedAtText }) => `
            <article class="post-mobile-card">
              <div class="post-mobile-card-head">
                <button type="button" class="post-mobile-card-title" data-edit="${esc(p.id)}">${esc(p.title)}</button>
                <span class="status-badge ${statusClass}">${statusLabel}</span>
              </div>
              <div class="post-mobile-card-slug">${esc(slugPath)}</div>
              ${isPage || isPinned ? `
                <div class="post-mobile-card-badges">
                  ${isPage ? '<span class="mini-badge mini-badge-page">页面</span>' : ''}
                  ${isPinned ? '<span class="mini-badge mini-badge-pin">置顶</span>' : ''}
                </div>
              ` : ''}
              <div class="post-mobile-card-meta">
                <span>${esc(scheduled ? `定时：${formatDate(p.published_at)}` : updatedAtText)}</span>
                ${tags ? `<span>标签：${esc(tags)}</span>` : ''}
              </div>
              <div class="post-mobile-card-actions">
                <button class="btn btn-sm" type="button" data-edit="${esc(p.id)}">编辑</button>
                ${p.status === 'published' && !scheduled
                  ? `<a class="btn btn-sm btn-ghost" href="${publicUrl}" target="_blank" rel="noopener">预览</a>`
                  : ''}
                <button class="btn btn-sm btn-danger" type="button" data-delete="${esc(p.id)}" data-title="${esc(p.title)}">删除</button>
              </div>
            </article>
          `).join('');
        }

        [tbody, cardsEl].filter(Boolean).forEach((container) => {
          container.querySelectorAll('[data-edit]').forEach((el) => {
            el.addEventListener('click', () => navigate(`#/posts/${el.getAttribute('data-edit')}`));
          });
          container.querySelectorAll('[data-delete]').forEach((el) => {
            el.addEventListener('click', async () => {
              const id = el.getAttribute('data-delete');
              const title = el.getAttribute('data-title');
              if (!window.confirm(`确定要删除《${title}》吗？此操作不可恢复。`)) return;
              try {
                await apiFetch(`/api/admin/posts/${encodeURIComponent(id)}`, { method: 'DELETE' });
                toast('内容已删除', 'success');
                loadPosts();
              } catch (err) {
                toast(`删除失败：${err.message}`, 'error');
              }
            });
          });
        });
      }

      pagEl.innerHTML = `
        <span>共 ${esc(total)} 篇 · 第 ${esc(page)} / ${esc(totalPages)} 页</span>
        <div style="display:flex;gap:8px;">
          <button class="btn btn-sm" type="button" id="pg-prev"${page <= 1 ? ' disabled' : ''}>← 上一页</button>
          <button class="btn btn-sm" type="button" id="pg-next"${page >= totalPages ? ' disabled' : ''}>下一页 →</button>
        </div>
      `;
      pagEl.querySelector('#pg-prev')?.addEventListener('click', () => { q.page = Math.max(1, page - 1); loadPosts(); });
      pagEl.querySelector('#pg-next')?.addEventListener('click', () => { q.page = Math.min(totalPages, page + 1); loadPosts(); });
    } catch (err) {
      if (err.message !== 'Unauthorized') {
        tbody.innerHTML = `<tr><td colspan="5" class="empty-row" style="color:var(--admin-danger);">加载失败：${esc(err.message)}</td></tr>`;
        if (cardsEl) cardsEl.innerHTML = `<div class="empty-row" style="color:var(--admin-danger);">加载失败：${esc(err.message)}</div>`;
      }
    }
  }

  const applyFilter = () => {
    q.kind = view.querySelector('#filter-kind').value;
    q.status = view.querySelector('#filter-status').value;
    q.tag = view.querySelector('#filter-tag').value.trim();
    q.q = view.querySelector('#filter-q').value.trim();
    q.page = 1;
    loadPosts();
  };

  view.querySelector('#filter-kind').addEventListener('change', applyFilter);
  view.querySelector('#filter-status').addEventListener('change', applyFilter);
  view.querySelector('#filter-apply').addEventListener('click', applyFilter);
  view.querySelector('#filter-q').addEventListener('keydown', (e) => { if (e.key === 'Enter') applyFilter(); });
  view.querySelector('#filter-tag').addEventListener('keydown', (e) => { if (e.key === 'Enter') applyFilter(); });

  const importDialog = view.querySelector('#import-backup-dialog');
  const importFileInput = view.querySelector('#import-file-input');
  const importSummarySlot = view.querySelector('#import-summary-slot');
  const importErrorSlot = view.querySelector('#import-error-slot');
  const importModeEl = view.querySelector('#import-mode');
  const importTemplatesEl = view.querySelector('#import-templates');
  const importSettingsEl = view.querySelector('#import-settings');
  const submitImportBtn = view.querySelector('#btn-submit-import');
  let parsedBackup = null;

  const resetImportModal = () => {
    parsedBackup = null;
    if (importFileInput) importFileInput.value = '';
    if (importSummarySlot) importSummarySlot.innerHTML = '';
    if (importErrorSlot) importErrorSlot.textContent = '';
    if (importModeEl) importModeEl.value = 'skip_existing';
    if (importTemplatesEl) importTemplatesEl.checked = false;
    if (importSettingsEl) importSettingsEl.checked = false;
    if (submitImportBtn) {
      submitImportBtn.disabled = true;
      submitImportBtn.textContent = '开始导入';
    }
  };

  view.querySelector('#btn-open-import')?.addEventListener('click', () => {
    resetImportModal();
    if (importDialog && typeof importDialog.showModal === 'function' && !importDialog.open) {
      importDialog.showModal();
    }
  });
  view.querySelector('#btn-close-import')?.addEventListener('click', () => importDialog?.close());
  view.querySelector('#btn-cancel-import')?.addEventListener('click', () => importDialog?.close());
  importDialog?.addEventListener('click', (e) => {
    if (e.target === importDialog) importDialog.close();
  });

  importFileInput?.addEventListener('change', async () => {
    parsedBackup = null;
    if (importSummarySlot) importSummarySlot.innerHTML = '';
    if (importErrorSlot) importErrorSlot.textContent = '';
    if (submitImportBtn) submitImportBtn.disabled = true;

    const file = importFileInput.files && importFileInput.files[0];
    if (!file) return;
    try {
      const text = await file.text();
      const obj = JSON.parse(text);
      if (!obj || typeof obj !== 'object' || obj.format_version !== 1) {
        throw new Error('仅支持 format_version: 1 的 TyPress 备份文件');
      }
      const postCount = Array.isArray(obj.posts) ? obj.posts.length : 0;
      const tplCount = Array.isArray(obj.templates) ? obj.templates.length : 0;
      parsedBackup = obj;
      if (importSummarySlot) {
        importSummarySlot.innerHTML = `
          <div class="import-summary-card">
            <div><strong>导出时间：</strong>${esc(obj.exported_at ? formatDate(obj.exported_at) : '未知')}</div>
            <div><strong>包含文章/页面：</strong>${esc(postCount)} 篇</div>
            <div><strong>包含模板版本：</strong>${esc(tplCount)} 个</div>
            <div><strong>包含站点设置：</strong>${obj.settings ? '是' : '否'}</div>
          </div>
        `;
      }
      if (submitImportBtn) submitImportBtn.disabled = false;
    } catch (err) {
      if (importErrorSlot) importErrorSlot.textContent = `文件解析失败：${err.message}`;
    }
  });

  submitImportBtn?.addEventListener('click', async () => {
    if (!parsedBackup) return;
    submitImportBtn.disabled = true;
    submitImportBtn.textContent = '导入中…';
    if (importErrorSlot) importErrorSlot.textContent = '';
    try {
      const res = await apiFetch('/api/admin/import', {
        method: 'POST',
        json: {
          mode: importModeEl?.value || 'skip_existing',
          import_templates: Boolean(importTemplatesEl?.checked),
          import_settings: Boolean(importSettingsEl?.checked),
          backup: parsedBackup,
        },
      });
      const warnings = Array.isArray(res?.warnings) ? res.warnings : [];
      const summary = `导入完成：新增 ${res?.created_posts ?? 0}，覆盖 ${res?.updated_posts ?? 0}，跳过 ${res?.skipped_posts ?? 0}${warnings.length ? `（${warnings.length} 条提示）` : ''}`;
      toast(summary, warnings.length ? 'warning' : 'success', warnings.length ? 6000 : 3500);
      if (importDialog?.open) importDialog.close();
      await loadPosts();
    } catch (err) {
      if (importErrorSlot) importErrorSlot.textContent = `导入失败：${err.message}`;
      toast(`导入失败：${err.message}`, 'error');
      submitImportBtn.disabled = false;
      submitImportBtn.textContent = '开始导入';
    }
  });

  await loadPosts();
}

// ---------------------------------------------------------------------------
// Split-Screen Post Editor View
// ---------------------------------------------------------------------------

const QUICK_SNIPPETS = {
  callout: '\n#callout(kind: "note", title: "提示")[\n  在这里编写提示内容。\n]\n',
  pic: '\n#pic("https://example.com/image.png", alt: "图片说明", caption: "图注")\n',
  frame: '\n#frame[\n  #rect(width: 100%, inset: 12pt, radius: 6pt, stroke: 0.8pt + luma(160))[\n    在这里绘制 Typst 矢量图形\n  ]\n]\n',
  math: '\n$\n  f(x) = integral_(-infinity)^(infinity) hat(f)(xi) e^(2 pi i xi x) d xi\n$\n',
  code: '\n```rust\nfn main() {\n  println!("Hello, TyPress!");\n}\n```\n',
  table: '\n#table(\n  columns: (auto, 1fr, 1fr),\n  [*列 1*], [*列 2*], [*列 3*],\n  [内容 A], [内容 B], [内容 C],\n)\n',
};

async function renderEditorView(postId = null) {
  cleanupActiveView();
  state.editingPostId = postId;

  let post = {
    title: '',
    slug: '',
    summary: '',
    source_typ: '在这里开始使用 Typst 写作（主标题会自动在网页与 PDF 页首渲染，正文建议从二级标题 `==` 开始）。\n\n== 引言\n\n$ E = m c^2 $\n',
    status: 'draft',
    kind: 'post',
    pinned: false,
    allow_pdf: true,
    allow_source: false,
    published_at: null,
    tags: [],
  };

  if (postId) {
    renderShell('posts', '<div class="admin-loading" style="min-height:60vh;">正在加载文章…</div>', { fullscreen: true });
    try {
      const loaded = await apiFetch(`/api/admin/posts/${encodeURIComponent(postId)}`);
      post = {
        ...post,
        ...loaded,
        kind: loaded.kind === 'page' ? 'page' : 'post',
        pinned: Boolean(loaded.pinned),
        allow_pdf: loaded.allow_pdf !== false && loaded.allow_pdf !== 0,
        allow_source: Boolean(loaded.allow_source),
        published_at: loaded.published_at || null,
      };
    } catch (err) {
      if (err.message !== 'Unauthorized') {
        toast(`无法加载文章：${err.message}`, 'error');
        navigate('#/posts');
      }
      return;
    }
  }

  const tagsStr = Array.isArray(post.tags)
    ? post.tags.map((t) => (typeof t === 'string' ? t : t.name)).join(', ')
    : '';

  const view = renderShell(postId ? 'posts' : 'new', `
    <div class="editor-topbar">
      <div class="editor-topbar-left">
        <a class="btn btn-sm btn-ghost editor-back-btn" href="#/posts" aria-label="返回列表">←<span class="hide-sm"> 返回列表</span></a>
        <strong id="editor-heading" class="hide-sm">${postId ? (post.kind === 'page' ? '编辑独立页面' : '编辑文章') : '新建文章'}</strong>
        <span class="editor-save-state hide-sm" id="save-state"></span>
      </div>
      <div class="editor-topbar-right">
        <button type="button" class="btn btn-sm btn-toggle-props editor-mobile-only" id="btn-toggle-props" aria-expanded="false" aria-controls="editor-meta-strip">属性</button>
        <div class="editor-desktop-actions editor-desktop-only" id="editor-desktop-actions">
          <button type="button" class="btn btn-sm" id="btn-revisions"${postId ? '' : ' hidden'}>历史版本</button>
          <button type="button" class="btn btn-sm" id="btn-share-preview"${postId ? '' : ' hidden'}>私密分享</button>
          <button type="button" class="btn btn-sm" id="btn-preview-pdf">预览 PDF</button>
          ${postId && post.status === 'published' && post.slug
            ? `<a class="btn btn-sm" id="btn-view-public" href="${getPublicUrl(post.slug, post.kind)}" target="_blank" rel="noopener">查看前台 ↗</a>`
            : ''}
        </div>
        <div class="editor-more-wrap editor-mobile-only" id="editor-more-wrap">
          <button type="button" class="btn btn-sm" id="btn-editor-more" aria-expanded="false" aria-haspopup="menu" aria-controls="editor-more-menu">更多 ▾</button>
          <div class="editor-more-menu" id="editor-more-menu" role="menu" hidden>
            <button type="button" class="editor-more-item" role="menuitem" id="btn-revisions-mobile"${postId ? '' : ' hidden'}>历史版本</button>
            <button type="button" class="editor-more-item" role="menuitem" id="btn-share-preview-mobile"${postId ? '' : ' hidden'}>私密分享</button>
            <button type="button" class="editor-more-item" role="menuitem" id="btn-preview-pdf-mobile">预览 PDF</button>
            <a class="editor-more-item" role="menuitem" id="btn-view-public-mobile" href="${postId && post.status === 'published' && post.slug ? getPublicUrl(post.slug, post.kind) : '#'}" target="_blank" rel="noopener"${postId && post.status === 'published' && post.slug ? '' : ' hidden'}>查看前台 ↗</a>
          </div>
        </div>
        <button type="button" class="btn btn-primary btn-sm" id="btn-save-post">保存<span class="hide-sm"> (Ctrl+S)</span></button>
      </div>
    </div>

    <div id="draft-recovery-slot"></div>

    <div class="editor-meta-strip" id="editor-meta-strip">
      <div class="field editor-title-field">
        <label for="post-title">标题</label>
        <input class="input" id="post-title" type="text" placeholder="文章标题" value="${esc(post.title)}">
      </div>
      <div class="field editor-prop-field field-span-2">
        <label for="post-slug">Slug</label>
        <input class="input" id="post-slug" type="text" placeholder="url-friendly-slug" value="${esc(post.slug)}">
      </div>
      <div class="field editor-prop-field field-span-2">
        <label for="post-tags">标签（逗号分隔）</label>
        <input class="input" id="post-tags" type="text" placeholder="typst, rust, notes" value="${esc(tagsStr)}">
      </div>
      <div class="field editor-prop-field">
        <label for="post-kind">类型</label>
        <select class="select" id="post-kind">
          <option value="post"${post.kind !== 'page' ? ' selected' : ''}>文章</option>
          <option value="page"${post.kind === 'page' ? ' selected' : ''}>独立页面</option>
        </select>
      </div>
      <div class="field editor-prop-field">
        <label for="post-status">状态</label>
        <select class="select" id="post-status">
          <option value="draft"${post.status === 'draft' ? ' selected' : ''}>草稿</option>
          <option value="published"${post.status === 'published' ? ' selected' : ''}>已发布</option>
        </select>
      </div>
      <div class="field editor-prop-field field-span-2">
        <label for="post-published-at" title="留空使用当前时间；设为未来时间可定时发布">发布时间（可选）</label>
        <input class="input" id="post-published-at" type="datetime-local" value="${esc(toLocalDatetimeInput(post.published_at))}">
      </div>
    </div>
    <div class="editor-summary-row editor-prop-field">
      <input class="input" id="post-summary" type="text" placeholder="简短摘要（用于首页列表与 RSS 描述）" value="${esc(post.summary || '')}">
      <div class="editor-flags">
        <label class="checkbox-label">
          <input type="checkbox" id="post-pinned"${post.pinned ? ' checked' : ''}>
          置顶
        </label>
        <label class="checkbox-label">
          <input type="checkbox" id="post-allow-pdf"${post.allow_pdf ? ' checked' : ''}>
          允许导出 PDF
        </label>
        <label class="checkbox-label">
          <input type="checkbox" id="post-allow-source"${post.allow_source ? ' checked' : ''}>
          允许源码 .typ
        </label>
      </div>
    </div>

    <div class="editor-mobile-tabs" role="tablist" aria-label="编辑器视图切换">
      <button type="button" class="editor-mobile-tab is-active" data-editor-tab="source" role="tab" aria-selected="true">源码</button>
      <button type="button" class="editor-mobile-tab" data-editor-tab="preview" role="tab" aria-selected="false">预览 <span class="editor-tab-status" id="preview-status-mobile"></span></button>
    </div>

    <div class="editor-split" id="editor-split" data-mobile-tab="source">
      <section class="editor-pane editor-pane-source">
        <div class="editor-pane-header">
          <span>Typst 源码 · <span id="editor-engine-label">textarea</span></span>
          <div class="editor-pane-tools">
            <span id="upload-status" style="color:var(--admin-accent);font-weight:500;"></span>
            <input type="file" id="typ-file-input" accept=".typ,text/plain" hidden>
            <input type="file" id="image-file-input" accept="image/*" multiple hidden>
            <button type="button" class="btn btn-sm" id="btn-import-typ">导入 .typ</button>
            <button type="button" class="btn btn-sm" id="btn-upload-image">上传图片</button>
          </div>
        </div>
        <div class="editor-quick-bar" aria-label="快捷插入">
          <button type="button" class="btn btn-xs" data-insert="callout">Callout</button>
          <button type="button" class="btn btn-xs" data-insert="pic">图片</button>
          <button type="button" class="btn btn-xs" data-insert="frame">SVG 框</button>
          <button type="button" class="btn btn-xs" data-insert="math">公式块</button>
          <button type="button" class="btn btn-xs" data-insert="code">代码块</button>
          <button type="button" class="btn btn-xs" data-insert="table">表格</button>
          <span class="quick-bar-sep editor-mobile-only" aria-hidden="true"></span>
          <button type="button" class="btn btn-xs editor-mobile-only" id="btn-upload-image-mobile">上传图片</button>
          <button type="button" class="btn btn-xs editor-mobile-only" id="btn-import-typ-mobile">导入 .typ</button>
        </div>
        <div class="editor-host" id="source-editor-host"></div>
      </section>

      <section class="editor-pane editor-pane-preview">
        <div class="editor-pane-header">
          <span>实时 HTML 预览</span>
          <span id="preview-status" style="color:var(--admin-text-muted);font-weight:400;">就绪</span>
        </div>
        <div class="preview-scroll">
          <div class="prose typ-content" id="preview-output"></div>
        </div>
      </section>
    </div>

    <div class="diagnostics-bar" id="diagnostics-bar">
      <div class="diagnostics-header">
        <span class="diag-ok">编译正常</span>
      </div>
    </div>

    <dialog id="revisions-dialog" class="admin-modal admin-modal-wide" aria-label="历史版本">
      <div class="admin-modal-box">
        <div class="admin-modal-header">
          <h2 class="admin-modal-title">文章历史版本</h2>
          <button type="button" class="btn btn-sm btn-ghost" id="btn-close-revisions">关闭</button>
        </div>
        <div id="revisions-body" class="revisions-layout">
          <div class="empty-row">正在加载…</div>
        </div>
      </div>
    </dialog>

    <dialog id="share-dialog" class="admin-modal" aria-label="私密草稿预览分享">
      <div class="admin-modal-box">
        <div class="admin-modal-header">
          <h2 class="admin-modal-title">私密预览分享</h2>
          <button type="button" class="btn btn-sm btn-ghost" id="btn-close-share">关闭</button>
        </div>
        <div class="admin-modal-body" id="share-body">
          <p class="field-hint" style="margin:0 0 12px;">生成有时效的私密链接，无需登录即可预览草稿或定时发布的文章（自动标记 noindex）。</p>
          <div class="share-create-row">
            <select class="select" id="share-ttl" aria-label="有效期">
              <option value="24">有效期 24 小时</option>
              <option value="72" selected>有效期 72 小时</option>
              <option value="168">有效期 7 天</option>
            </select>
            <button type="button" class="btn btn-primary btn-sm" id="btn-create-share-token">生成预览链接</button>
          </div>
          <div id="share-new-link-slot"></div>
          <div style="font-size:12px;font-weight:600;color:var(--admin-text-secondary);margin-bottom:6px;">有效链接</div>
          <div id="share-tokens-slot" class="field-hint">正在加载…</div>
        </div>
        <div class="admin-modal-footer">
          <button type="button" class="btn btn-sm btn-danger" id="btn-revoke-share-tokens">撤销全部链接</button>
          <button type="button" class="btn btn-sm" id="btn-close-share-footer">完成</button>
        </div>
      </div>
    </dialog>
  `, { fullscreen: true });

  const editorHeadingEl = view.querySelector('#editor-heading');
  const desktopActionsEl = view.querySelector('#editor-desktop-actions');
  const propsToggleBtnEl = view.querySelector('#btn-toggle-props');
  const moreWrapEl = view.querySelector('#editor-more-wrap');
  const moreBtnEl = view.querySelector('#btn-editor-more');
  const moreMenuEl = view.querySelector('#editor-more-menu');
  const editorSplitEl = view.querySelector('#editor-split');
  const saveBtnEl = view.querySelector('#btn-save-post');
  const saveStateEl = view.querySelector('#save-state');
  const draftRecoverySlot = view.querySelector('#draft-recovery-slot');
  const revisionsBtnEl = view.querySelector('#btn-revisions');
  const revisionsBtnMobileEl = view.querySelector('#btn-revisions-mobile');
  const shareBtnEl = view.querySelector('#btn-share-preview');
  const shareBtnMobileEl = view.querySelector('#btn-share-preview-mobile');
  const viewPublicMobileEl = view.querySelector('#btn-view-public-mobile');
  const titleEl = view.querySelector('#post-title');
  const slugEl = view.querySelector('#post-slug');
  const tagsEl = view.querySelector('#post-tags');
  const kindEl = view.querySelector('#post-kind');
  const statusEl = view.querySelector('#post-status');
  const publishedAtEl = view.querySelector('#post-published-at');
  const summaryEl = view.querySelector('#post-summary');
  const pinnedEl = view.querySelector('#post-pinned');
  const allowPdfEl = view.querySelector('#post-allow-pdf');
  const allowSourceEl = view.querySelector('#post-allow-source');
  const previewOutEl = view.querySelector('#preview-output');
  const previewStatusEl = view.querySelector('#preview-status');
  const previewStatusMobileEl = view.querySelector('#preview-status-mobile');
  const diagBarEl = view.querySelector('#diagnostics-bar');
  const uploadStatusEl = view.querySelector('#upload-status');
  const engineLabelEl = view.querySelector('#editor-engine-label');
  const sourceHost = view.querySelector('#source-editor-host');
  const revisionsDialog = view.querySelector('#revisions-dialog');
  const revisionsBody = view.querySelector('#revisions-body');
  const shareDialog = view.querySelector('#share-dialog');
  const shareNewSlot = view.querySelector('#share-new-link-slot');
  const shareTokensSlot = view.querySelector('#share-tokens-slot');

  function setEditorMobileTab(tab) {
    const nextTab = tab === 'preview' ? 'preview' : 'source';
    if (editorSplitEl) editorSplitEl.dataset.mobileTab = nextTab;
    view.querySelectorAll('[data-editor-tab]').forEach((b) => {
      const isAct = b.getAttribute('data-editor-tab') === nextTab;
      b.classList.toggle('is-active', isAct);
      b.setAttribute('aria-selected', isAct ? 'true' : 'false');
    });
  }

  let publishedAtTouched = false;
  let slugTouched = Boolean(postId || post.slug);

  function getDraftKey(id = state.editingPostId) {
    return `typress-draft:${id || 'new'}`;
  }

  function clearLocalDraft(id = state.editingPostId) {
    try {
      localStorage.removeItem(getDraftKey(id));
      localStorage.removeItem('typress-draft:new');
    } catch {}
    if (draftRecoverySlot) draftRecoverySlot.innerHTML = '';
  }

  function saveLocalDraftNow() {
    if (!titleEl.isConnected) return;
    try {
      const payload = {
        title: titleEl.value,
        slug: slugEl.value,
        summary: summaryEl.value,
        tags: tagsEl.value,
        kind: kindEl.value === 'page' ? 'page' : 'post',
        status: statusEl.value,
        pinned: pinnedEl.checked,
        allow_pdf: allowPdfEl.checked,
        allow_source: allowSourceEl.checked,
        published_at_local: publishedAtEl.value,
        published_at_touched: publishedAtTouched,
        source_typ: state.editorInstance ? state.editorInstance.getValue() : post.source_typ,
        savedAt: new Date().toISOString(),
      };
      localStorage.setItem(getDraftKey(), JSON.stringify(payload));
    } catch {}
  }

  function scheduleDraftSave() {
    if (state.draftSaveTimer) window.clearTimeout(state.draftSaveTimer);
    state.draftSaveTimer = window.setTimeout(saveLocalDraftNow, 800);
  }

  function syncPublicViewLink(slug, status, kind) {
    let link = view.querySelector('#btn-view-public');
    const shouldShow = Boolean(state.editingPostId && slug && status === 'published');
    if (shouldShow) {
      const href = getPublicUrl(slug, kind);
      if (!link && desktopActionsEl) {
        link = document.createElement('a');
        link.id = 'btn-view-public';
        link.className = 'btn btn-sm';
        link.target = '_blank';
        link.rel = 'noopener';
        link.textContent = '查看前台 ↗';
        desktopActionsEl.appendChild(link);
      }
      if (link) {
        link.href = href;
        link.hidden = false;
      }
      if (viewPublicMobileEl) {
        viewPublicMobileEl.href = href;
        viewPublicMobileEl.hidden = false;
      }
    } else {
      if (link) link.remove();
      if (viewPublicMobileEl) {
        viewPublicMobileEl.href = '#';
        viewPublicMobileEl.hidden = true;
      }
    }
  }

  function getEffectivePublishedAt() {
    return publishedAtTouched
      ? fromLocalDatetimeInput(publishedAtEl.value)
      : (post.published_at || null);
  }

  function getParsedTags() {
    return tagsEl.value
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
  }

  function markDirty() {
    state.dirty = true;
    if (saveStateEl) saveStateEl.textContent = '未保存更改';
    scheduleDraftSave();
  }

  slugEl.addEventListener('input', () => { slugTouched = true; markDirty(); });
  titleEl.addEventListener('input', () => {
    if (!slugTouched) slugEl.value = slugify(titleEl.value);
    markDirty();
    schedulePreview();
  });
  [tagsEl, summaryEl].forEach((el) => {
    el.addEventListener('input', () => {
      markDirty();
      schedulePreview();
    });
  });
  publishedAtEl.addEventListener('input', () => {
    publishedAtTouched = true;
    markDirty();
    schedulePreview();
  });
  publishedAtEl.addEventListener('change', () => {
    publishedAtTouched = true;
    markDirty();
    schedulePreview();
  });
  [kindEl, statusEl, pinnedEl, allowPdfEl, allowSourceEl].forEach((el) => {
    el.addEventListener('change', () => {
      if (el === kindEl && editorHeadingEl && state.editingPostId) {
        editorHeadingEl.textContent = kindEl.value === 'page' ? '编辑独立页面' : '编辑文章';
      }
      markDirty();
    });
  });

  function renderDiagnostics(diagnostics = [], ok = true) {
    if (!diagnostics.length) {
      diagBarEl.innerHTML = `<div class="diagnostics-header"><span class="${ok ? 'diag-ok' : 'diag-error'}">${ok ? '编译正常 · 无错误或警告' : '编译失败'}</span></div>`;
      return;
    }
    const errCount = diagnostics.filter((d) => d.severity === 'error').length;
    const warnCount = diagnostics.length - errCount;
    diagBarEl.innerHTML = `
      <div class="diagnostics-header">
        <span class="${errCount ? 'diag-error' : 'diag-warning'}">
          ${errCount ? `${errCount} 个错误` : ''}${errCount && warnCount ? ' · ' : ''}${warnCount ? `${warnCount} 个警告` : ''}
        </span>
      </div>
      <ul class="diag-list">
        ${diagnostics.map((d) => {
          const fileName = d.file || 'post.typ';
          const lineNum = Number(d.line);
          const colNum = Number(d.column) || 1;
          const canJump = fileName === 'post.typ' && Number.isInteger(lineNum) && lineNum >= 1;
          return `
            <li class="diag-item ${d.severity === 'error' ? 'is-error' : 'is-warning'}${canJump ? ' is-clickable' : ''}"${canJump ? ` data-jump-line="${lineNum}" data-jump-col="${colNum}" tabindex="0" role="button" title="点击跳转到第 ${lineNum} 行第 ${colNum} 列"` : ''}>
              <div>
                <strong>[${esc(d.severity)}]</strong> ${esc(fileName)}:${esc(d.line ?? '?')}:${esc(d.column ?? '?')} — ${esc(d.message)}
                ${canJump ? '<span class="diag-jump-hint">点击跳转 ↗</span>' : ''}
              </div>
              ${Array.isArray(d.hints) && d.hints.length
                ? d.hints.map((h) => `<div class="diag-hint">提示：${esc(h)}</div>`).join('')
                : ''}
            </li>
          `;
        }).join('')}
      </ul>
    `;

    diagBarEl.querySelectorAll('.diag-item.is-clickable').forEach((itemEl) => {
      const jump = () => {
        const line = parseInt(itemEl.getAttribute('data-jump-line'), 10);
        const col = parseInt(itemEl.getAttribute('data-jump-col'), 10) || 1;
        setEditorMobileTab('source');
        if (!Number.isNaN(line) && state.editorInstance?.jumpTo) {
          state.editorInstance.jumpTo(line, col);
        }
      };
      itemEl.addEventListener('click', jump);
      itemEl.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          jump();
        }
      });
    });
  }

  let previewSeq = 0;
  async function runPreview() {
    const seq = ++previewSeq;
    const source_typ = state.editorInstance ? state.editorInstance.getValue() : post.source_typ;
    previewStatusEl.textContent = '编译中…';
    if (previewStatusMobileEl) previewStatusMobileEl.textContent = '· 编译中';
    try {
      const data = await apiFetch('/api/admin/preview', {
        method: 'POST',
        json: {
          title: titleEl.value.trim() || 'Untitled',
          summary: summaryEl.value.trim(),
          tags: getParsedTags(),
          published_at: getEffectivePublishedAt(),
          source_typ,
          template_code: null,
        },
      });
      if (seq !== previewSeq || !previewOutEl.isConnected) return;
      if (typeof data.custom_css === 'string') {
        updatePreviewCustomCss(data.custom_css);
      }
      if (typeof data.html === 'string') {
        previewOutEl.innerHTML = data.html;
      }
      renderDiagnostics(data.diagnostics || [], data.ok !== false);
      previewStatusEl.textContent = data.ok === false ? '有编译错误' : '已更新';
      if (previewStatusMobileEl) {
        previewStatusMobileEl.textContent = data.ok === false ? '· 有错误' : '';
      }
    } catch (err) {
      if (seq !== previewSeq || !previewOutEl.isConnected) return;
      previewStatusEl.textContent = '预览失败';
      if (previewStatusMobileEl) previewStatusMobileEl.textContent = '· 失败';
      renderDiagnostics([{ severity: 'error', file: 'post.typ', line: 1, column: 1, message: err.message, hints: [] }], false);
    }
  }

  function schedulePreview() {
    if (state.previewTimer) window.clearTimeout(state.previewTimer);
    state.previewTimer = window.setTimeout(runPreview, 300);
  }

  let isSaving = false;

  async function savePost() {
    if (isSaving) return;
    const title = titleEl.value.trim();
    if (!title) {
      toast('请填写文章标题', 'error');
      titleEl.focus();
      return;
    }
    const slug = slugEl.value.trim() || slugify(title);
    slugEl.value = slug;
    const tags = getParsedTags();
    const kind = kindEl.value === 'page' ? 'page' : 'post';
    const payload = {
      title,
      slug,
      summary: summaryEl.value.trim(),
      source_typ: state.editorInstance ? state.editorInstance.getValue() : post.source_typ,
      status: statusEl.value,
      kind,
      pinned: pinnedEl.checked,
      allow_pdf: allowPdfEl.checked,
      allow_source: allowSourceEl.checked,
      published_at: getEffectivePublishedAt(),
      tags,
    };

    isSaving = true;
    saveBtnEl.disabled = true;
    saveStateEl.textContent = '保存中…';
    try {
      let saved;
      if (state.editingPostId) {
        saved = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}`, {
          method: 'PUT',
          json: payload,
        });
      } else {
        saved = await apiFetch('/api/admin/posts', {
          method: 'POST',
          json: payload,
        });
      }
      const savedPost = saved?.post || saved;
      if (!state.editingPostId && savedPost && savedPost.id) {
        state.editingPostId = savedPost.id;
        const nextHash = `#/posts/${encodeURIComponent(savedPost.id)}`;
        window.history.replaceState(null, '', nextHash);
        state.lastHash = nextHash;
      }
      if (state.editingPostId) {
        if (editorHeadingEl) {
          editorHeadingEl.textContent = kind === 'page' ? '编辑独立页面' : '编辑文章';
        }
        if (revisionsBtnEl) revisionsBtnEl.hidden = false;
        if (revisionsBtnMobileEl) revisionsBtnMobileEl.hidden = false;
        if (shareBtnEl) shareBtnEl.hidden = false;
        if (shareBtnMobileEl) shareBtnMobileEl.hidden = false;
      }
      const resolvedSlug = (savedPost && typeof savedPost.slug === 'string' && savedPost.slug)
        ? savedPost.slug
        : slug;
      if (resolvedSlug) {
        slugEl.value = resolvedSlug;
        slugTouched = true;
      }
      if (savedPost && 'published_at' in savedPost) {
        post.published_at = savedPost.published_at || null;
        publishedAtEl.value = toLocalDatetimeInput(post.published_at);
        publishedAtTouched = false;
      }
      syncPublicViewLink(resolvedSlug, statusEl.value, kind);

      if (state.draftSaveTimer) {
        window.clearTimeout(state.draftSaveTimer);
        state.draftSaveTimer = null;
      }
      clearLocalDraft(state.editingPostId);

      const diagnostics = Array.isArray(saved?.diagnostics) ? saved.diagnostics : [];
      const compiledOk = saved?.compiled_ok !== false && !diagnostics.some((d) => d.severity === 'error');
      state.dirty = false;
      saveStateEl.textContent = compiledOk
        ? `已保存于 ${new Date().toLocaleTimeString()}`
        : `已保存（存在编译错误）· ${new Date().toLocaleTimeString()}`;
      if (compiledOk) {
        toast('已保存', 'success');
      } else {
        toast('草稿已保存（存在编译错误）', 'warning', 4500);
      }
      if (saved && (Array.isArray(saved.diagnostics) || saved.compiled_ok === false)) {
        renderDiagnostics(diagnostics, compiledOk);
      }
    } catch (err) {
      saveStateEl.textContent = '保存失败';
      toast(`保存失败：${err.message}`, 'error');
      if (err.data && Array.isArray(err.data.diagnostics)) {
        renderDiagnostics(err.data.diagnostics, false);
      }
    } finally {
      isSaving = false;
      saveBtnEl.disabled = false;
    }
  }

  function computeLineDiff(oldText, newText) {
    const oldLines = String(oldText ?? '').replace(/\r\n/g, '\n').split('\n');
    const newLines = String(newText ?? '').replace(/\r\n/g, '\n').split('\n');
    if (oldLines.length === newLines.length && oldLines.every((l, i) => l === newLines[i])) {
      return { ops: [], added: 0, removed: 0, identical: true };
    }

    let prefix = 0;
    const minLen = Math.min(oldLines.length, newLines.length);
    while (prefix < minLen && oldLines[prefix] === newLines[prefix]) {
      prefix += 1;
    }
    let suffix = 0;
    while (
      suffix < minLen - prefix &&
      oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
    ) {
      suffix += 1;
    }

    const midOld = oldLines.slice(prefix, oldLines.length - suffix);
    const midNew = newLines.slice(prefix, newLines.length - suffix);
    const m = midOld.length;
    const n = midNew.length;

    const ops = [];
    for (let i = 0; i < prefix; i++) {
      ops.push({ type: 'ctx', text: oldLines[i], oldNo: i + 1, newNo: i + 1 });
    }

    let added = 0;
    let removed = 0;
    if (m * n <= 1000000) {
      const dp = Array.from({ length: m + 1 }, () => new Uint32Array(n + 1));
      for (let i = m - 1; i >= 0; i--) {
        for (let j = n - 1; j >= 0; j--) {
          if (midOld[i] === midNew[j]) {
            dp[i][j] = dp[i + 1][j + 1] + 1;
          } else {
            dp[i][j] = Math.max(dp[i + 1][j], dp[i][j + 1]);
          }
        }
      }
      let i = 0;
      let j = 0;
      while (i < m && j < n) {
        if (midOld[i] === midNew[j]) {
          ops.push({ type: 'ctx', text: midOld[i], oldNo: prefix + i + 1, newNo: prefix + j + 1 });
          i += 1;
          j += 1;
        } else if (dp[i + 1][j] >= dp[i][j + 1]) {
          ops.push({ type: 'del', text: midOld[i], oldNo: prefix + i + 1, newNo: null });
          removed += 1;
          i += 1;
        } else {
          ops.push({ type: 'add', text: midNew[j], oldNo: null, newNo: prefix + j + 1 });
          added += 1;
          j += 1;
        }
      }
      while (i < m) {
        ops.push({ type: 'del', text: midOld[i], oldNo: prefix + i + 1, newNo: null });
        removed += 1;
        i += 1;
      }
      while (j < n) {
        ops.push({ type: 'add', text: midNew[j], oldNo: null, newNo: prefix + j + 1 });
        added += 1;
        j += 1;
      }
    } else {
      for (let i = 0; i < m; i++) {
        ops.push({ type: 'del', text: midOld[i], oldNo: prefix + i + 1, newNo: null });
        removed += 1;
      }
      for (let j = 0; j < n; j++) {
        ops.push({ type: 'add', text: midNew[j], oldNo: null, newNo: prefix + j + 1 });
        added += 1;
      }
    }

    const oldTailStart = oldLines.length - suffix;
    const newTailStart = newLines.length - suffix;
    for (let k = 0; k < suffix; k++) {
      ops.push({
        type: 'ctx',
        text: oldLines[oldTailStart + k],
        oldNo: oldTailStart + k + 1,
        newNo: newTailStart + k + 1,
      });
    }

    return { ops, added, removed, identical: false };
  }

  async function previewPdf() {
    const btns = [
      view.querySelector('#btn-preview-pdf'),
      view.querySelector('#btn-preview-pdf-mobile'),
    ].filter(Boolean);
    btns.forEach((b) => {
      b.disabled = true;
      b.textContent = '生成 PDF…';
    });
    try {
      const blob = await apiFetch('/api/admin/preview/pdf', {
        method: 'POST',
        responseType: 'blob',
        json: {
          title: titleEl.value.trim() || 'Untitled',
          summary: summaryEl.value.trim(),
          tags: getParsedTags(),
          published_at: getEffectivePublishedAt(),
          source_typ: state.editorInstance ? state.editorInstance.getValue() : post.source_typ,
          template_code: null,
        },
      });
      const url = URL.createObjectURL(blob);
      window.open(url, '_blank', 'noopener');
      window.setTimeout(() => URL.revokeObjectURL(url), 60000);
    } catch (err) {
      toast(`PDF 预览失败：${err.message}`, 'error');
    } finally {
      btns.forEach((b) => {
        b.disabled = false;
        b.textContent = '预览 PDF';
      });
    }
  }

  // Revisions Modal
  async function openRevisionsModal() {
    if (!state.editingPostId || !revisionsDialog) return;
    if (typeof revisionsDialog.showModal === 'function' && !revisionsDialog.open) {
      revisionsDialog.showModal();
    }
    revisionsBody.innerHTML = '<div class="empty-row" style="grid-column:1 / -1;">正在加载历史版本…</div>';
    try {
      const res = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}/revisions`);
      const list = Array.isArray(res) ? res : (res?.revisions || []);
      if (!list.length) {
        revisionsBody.innerHTML = '<div class="empty-row" style="grid-column:1 / -1;">暂无历史版本快照（编辑并保存正文、标题或摘要后会自动生成快照）。</div>';
        return;
      }

      revisionsBody.innerHTML = `
        <ul class="revisions-list" id="revisions-list">
          ${list.map((rev, idx) => `
            <li>
              <button type="button" class="revision-item${idx === 0 ? ' is-active' : ''}" data-rev-id="${esc(rev.id)}">
                <span class="revision-item-title">#${esc(rev.id)} · ${esc(rev.title || '无标题')}</span>
                <span class="revision-item-meta">${esc(formatDate(rev.created_at))} · ${esc(rev.source_len ?? 0)} 字符</span>
              </button>
            </li>
          `).join('')}
        </ul>
        <div class="revision-preview-pane" id="revision-preview-pane">
          <div class="empty-row">请选择一个历史版本查看内容</div>
        </div>
      `;

      const listEl = revisionsBody.querySelector('#revisions-list');
      const detailPane = revisionsBody.querySelector('#revision-preview-pane');

      async function loadRevisionDetail(revId) {
        detailPane.innerHTML = '<div class="empty-row">正在加载版本详情…</div>';
        try {
          const rev = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}/revisions/${encodeURIComponent(revId)}`);
          const currentSource = state.editorInstance ? state.editorInstance.getValue() : post.source_typ;
          const diff = computeLineDiff(rev.source_typ || '', currentSource || '');
          const metaDiffs = [];
          if ((rev.title || '') !== titleEl.value.trim()) metaDiffs.push('标题已变更');
          if ((rev.summary || '') !== summaryEl.value.trim()) metaDiffs.push('摘要已变更');
          if ((rev.status || '') !== statusEl.value) metaDiffs.push(`状态：${rev.status} → ${statusEl.value}`);
          const defaultMode = diff.identical ? 'source' : 'diff';
          const diffHtml = diff.identical
            ? '<div class="diff-empty-notice">此历史版本正文与当前编辑器内容完全一致。</div>'
            : diff.ops.map((op) => {
              const cls = op.type === 'add' ? 'diff-add' : (op.type === 'del' ? 'diff-del' : 'diff-ctx');
              const sign = op.type === 'add' ? '+' : (op.type === 'del' ? '-' : ' ');
              return `<div class="diff-line ${cls}"><span class="diff-lineno diff-lineno-old">${op.oldNo ?? ''}</span><span class="diff-lineno diff-lineno-new">${op.newNo ?? ''}</span><span class="diff-lineno diff-lineno-single">${op.newNo ?? op.oldNo ?? ''}</span><span class="diff-sign">${sign}</span><span class="diff-text">${esc(op.text)}</span></div>`;
            }).join('');

          detailPane.innerHTML = `
            <div class="revision-preview-meta">
              <div>
                <strong>#${esc(rev.id)} · ${esc(rev.title)}</strong>
                <div class="field-hint">Slug: ${esc(rev.slug)} · 状态: ${esc(rev.status)} · ${esc(formatDate(rev.created_at))}</div>
                ${rev.summary ? `<div class="field-hint">摘要: ${esc(rev.summary)}</div>` : ''}
                ${metaDiffs.length ? `<div class="revision-meta-badges">${metaDiffs.map((m) => `<span class="mini-badge mini-badge-page">${esc(m)}</span>`).join('')}</div>` : ''}
              </div>
              <button type="button" class="btn btn-primary btn-sm" id="btn-restore-revision" data-rev-id="${esc(rev.id)}">恢复此版本</button>
            </div>
            <div class="revision-toolbar">
              <div class="revision-mode-tabs" role="tablist" aria-label="历史版本视图">
                <button type="button" class="revision-mode-tab${defaultMode === 'diff' ? ' is-active' : ''}" data-rev-tab="diff">与当前对比 (Diff)</button>
                <button type="button" class="revision-mode-tab${defaultMode === 'source' ? ' is-active' : ''}" data-rev-tab="source">完整源码</button>
              </div>
              <div class="diff-stats">
                <span class="diff-stat-add">+${esc(diff.added)}</span>
                <span class="diff-stat-del">-${esc(diff.removed)}</span>
                <span class="field-hint">行</span>
              </div>
            </div>
            <div class="revision-diff-wrap" id="rev-panel-diff"${defaultMode === 'diff' ? '' : ' hidden'}>${diffHtml}</div>
            <pre class="revision-source-pre" id="rev-panel-source"${defaultMode === 'source' ? '' : ' hidden'}>${esc(rev.source_typ || '')}</pre>
          `;

          const diffPanel = detailPane.querySelector('#rev-panel-diff');
          const sourcePanel = detailPane.querySelector('#rev-panel-source');
          detailPane.querySelectorAll('[data-rev-tab]').forEach((tabBtn) => {
            tabBtn.addEventListener('click', () => {
              const mode = tabBtn.getAttribute('data-rev-tab');
              detailPane.querySelectorAll('[data-rev-tab]').forEach((b) => b.classList.toggle('is-active', b === tabBtn));
              if (diffPanel) diffPanel.hidden = mode !== 'diff';
              if (sourcePanel) sourcePanel.hidden = mode !== 'source';
            });
          });

          detailPane.querySelector('#btn-restore-revision')?.addEventListener('click', async (e) => {
            const btn = e.currentTarget;
            if (!window.confirm(`确定恢复至版本 #${rev.id}？（当前内容会自动保存为一条新的历史快照）`)) return;
            btn.disabled = true;
            btn.textContent = '恢复中…';
            try {
              const restored = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}/revisions/${encodeURIComponent(rev.id)}/restore`, {
                method: 'POST',
              });
              const rp = restored?.post || restored;
              if (rp) {
                titleEl.value = rp.title ?? titleEl.value;
                if (rp.slug) {
                  slugEl.value = rp.slug;
                  slugTouched = true;
                }
                summaryEl.value = rp.summary ?? '';
                if (rp.status) statusEl.value = rp.status;
                if (rp.kind) kindEl.value = rp.kind === 'page' ? 'page' : 'post';
                if (typeof rp.source_typ === 'string' && state.editorInstance) {
                  state.editorInstance.setValue(rp.source_typ);
                }
                if ('published_at' in rp) {
                  post.published_at = rp.published_at || null;
                  publishedAtEl.value = toLocalDatetimeInput(post.published_at);
                  publishedAtTouched = false;
                }
                syncPublicViewLink(slugEl.value, statusEl.value, kindEl.value);
              }
              if (state.draftSaveTimer) {
                window.clearTimeout(state.draftSaveTimer);
                state.draftSaveTimer = null;
              }
              clearLocalDraft(state.editingPostId);
              state.dirty = false;
              if (saveStateEl) saveStateEl.textContent = `已恢复自版本 #${rev.id}`;
              if (Array.isArray(restored?.diagnostics)) {
                renderDiagnostics(restored.diagnostics, restored.ok !== false);
              }
              if (revisionsDialog.open) revisionsDialog.close();
              toast(`已恢复历史版本 #${rev.id}`, 'success');
              runPreview();
            } catch (err) {
              toast(`恢复版本失败：${err.message}`, 'error');
              btn.disabled = false;
              btn.textContent = '恢复此版本';
            }
          });
        } catch (err) {
          detailPane.innerHTML = `<div class="empty-row" style="color:var(--admin-danger);">加载失败：${esc(err.message)}</div>`;
        }
      }

      listEl.querySelectorAll('.revision-item').forEach((btn) => {
        btn.addEventListener('click', () => {
          listEl.querySelectorAll('.revision-item').forEach((b) => b.classList.remove('is-active'));
          btn.classList.add('is-active');
          loadRevisionDetail(btn.getAttribute('data-rev-id'));
        });
      });

      loadRevisionDetail(list[0].id);
    } catch (err) {
      revisionsBody.innerHTML = `<div class="empty-row" style="grid-column:1 / -1;color:var(--admin-danger);">加载失败：${esc(err.message)}</div>`;
    }
  }

  // Private Preview Share Modal
  async function refreshShareTokens() {
    if (!state.editingPostId || !shareTokensSlot) return;
    shareTokensSlot.innerHTML = '<div class="field-hint">正在加载…</div>';
    try {
      const res = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}/preview-token`);
      const tokens = Array.isArray(res) ? res : (res?.tokens || []);
      if (!tokens.length) {
        shareTokensSlot.innerHTML = '<div class="field-hint">当前没有有效的私密预览链接。</div>';
        return;
      }
      shareTokensSlot.innerHTML = `
        <ul class="share-token-list">
          ${tokens.map((t) => {
            const fullUrl = `${window.location.origin}${t.url || `/preview/${t.token}`}`;
            return `
              <li class="share-token-item">
                <div style="min-width:0;flex:1;">
                  <div class="share-token-url">${esc(fullUrl)}</div>
                  <div class="share-token-meta">到期：${esc(formatDate(t.expires_at))}</div>
                </div>
                <button type="button" class="btn btn-sm" data-copy-url="${esc(fullUrl)}">复制链接</button>
              </li>
            `;
          }).join('')}
        </ul>
      `;
      shareTokensSlot.querySelectorAll('[data-copy-url]').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const ok = await copyTextToClipboard(btn.getAttribute('data-copy-url') || '');
          toast(ok ? '预览链接已复制' : '复制失败，请手动复制', ok ? 'success' : 'error');
        });
      });
    } catch (err) {
      shareTokensSlot.innerHTML = `<div style="color:var(--admin-danger);font-size:12.5px;">加载失败：${esc(err.message)}</div>`;
    }
  }

  async function openShareModal() {
    if (!state.editingPostId || !shareDialog) return;
    if (shareNewSlot) shareNewSlot.innerHTML = '';
    if (typeof shareDialog.showModal === 'function' && !shareDialog.open) {
      shareDialog.showModal();
    }
    await refreshShareTokens();
  }

  const closeMoreMenu = () => {
    if (!moreMenuEl || moreMenuEl.hidden) return;
    moreMenuEl.hidden = true;
    moreBtnEl?.setAttribute('aria-expanded', 'false');
  };

  moreBtnEl?.addEventListener('click', (e) => {
    e.stopPropagation();
    if (!moreMenuEl) return;
    const willOpen = moreMenuEl.hidden;
    moreMenuEl.hidden = !willOpen;
    moreBtnEl.setAttribute('aria-expanded', willOpen ? 'true' : 'false');
  });

  moreMenuEl?.querySelectorAll('.editor-more-item').forEach((item) => {
    item.addEventListener('click', closeMoreMenu);
  });

  const onDocClick = (e) => {
    if (moreWrapEl && !moreWrapEl.contains(e.target)) {
      closeMoreMenu();
    }
  };
  document.addEventListener('click', onDocClick);

  propsToggleBtnEl?.addEventListener('click', () => {
    const willOpen = !view.classList.contains('is-props-open');
    view.classList.toggle('is-props-open', willOpen);
    propsToggleBtnEl.classList.toggle('is-active', willOpen);
    propsToggleBtnEl.setAttribute('aria-expanded', willOpen ? 'true' : 'false');
  });

  view.querySelectorAll('[data-editor-tab]').forEach((tabBtn) => {
    tabBtn.addEventListener('click', () => {
      const target = tabBtn.getAttribute('data-editor-tab');
      setEditorMobileTab(target);
      if (target === 'preview') {
        runPreview();
      }
    });
  });

  revisionsBtnEl?.addEventListener('click', openRevisionsModal);
  revisionsBtnMobileEl?.addEventListener('click', openRevisionsModal);
  view.querySelector('#btn-close-revisions')?.addEventListener('click', () => {
    if (revisionsDialog?.open) revisionsDialog.close();
  });
  revisionsDialog?.addEventListener('click', (e) => {
    if (e.target === revisionsDialog) revisionsDialog.close();
  });

  shareBtnEl?.addEventListener('click', openShareModal);
  shareBtnMobileEl?.addEventListener('click', openShareModal);
  view.querySelector('#btn-close-share')?.addEventListener('click', () => {
    if (shareDialog?.open) shareDialog.close();
  });
  view.querySelector('#btn-close-share-footer')?.addEventListener('click', () => {
    if (shareDialog?.open) shareDialog.close();
  });
  shareDialog?.addEventListener('click', (e) => {
    if (e.target === shareDialog) shareDialog.close();
  });

  view.querySelector('#btn-create-share-token')?.addEventListener('click', async (e) => {
    if (!state.editingPostId) return;
    const btn = e.currentTarget;
    const ttlHours = parseInt(view.querySelector('#share-ttl')?.value || '72', 10) || 72;
    btn.disabled = true;
    try {
      const res = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}/preview-token`, {
        method: 'POST',
        json: { ttl_hours: ttlHours },
      });
      const fullUrl = `${window.location.origin}${res.url || `/preview/${res.token}`}`;
      if (shareNewSlot) {
        shareNewSlot.innerHTML = `
          <div class="share-highlight-box">
            <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:4px;">
              <strong style="font-size:12.5px;color:var(--admin-success);">新预览链接已生成</strong>
              <button type="button" class="btn btn-sm" id="btn-copy-new-share">复制链接</button>
            </div>
            <div class="share-token-url">${esc(fullUrl)}</div>
            <div class="share-token-meta">到期：${esc(formatDate(res.expires_at))}</div>
          </div>
        `;
        shareNewSlot.querySelector('#btn-copy-new-share')?.addEventListener('click', async () => {
          const ok = await copyTextToClipboard(fullUrl);
          toast(ok ? '预览链接已复制' : '复制失败，请手动复制', ok ? 'success' : 'error');
        });
      }
      await copyTextToClipboard(fullUrl);
      toast('预览链接已生成并复制到剪贴板', 'success');
      await refreshShareTokens();
    } catch (err) {
      toast(`生成失败：${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  });

  view.querySelector('#btn-revoke-share-tokens')?.addEventListener('click', async (e) => {
    if (!state.editingPostId) return;
    if (!window.confirm('确定撤销此文章的所有私密预览链接？撤销后现有链接将立即失效。')) return;
    const btn = e.currentTarget;
    btn.disabled = true;
    try {
      const res = await apiFetch(`/api/admin/posts/${encodeURIComponent(state.editingPostId)}/preview-token`, {
        method: 'DELETE',
      });
      if (shareNewSlot) shareNewSlot.innerHTML = '';
      toast(`已撤销 ${res?.revoked ?? 0} 条预览链接`, 'success');
      await refreshShareTokens();
    } catch (err) {
      toast(`撤销失败：${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  });

  saveBtnEl.addEventListener('click', savePost);
  view.querySelector('#btn-preview-pdf')?.addEventListener('click', previewPdf);
  view.querySelector('#btn-preview-pdf-mobile')?.addEventListener('click', previewPdf);

  // Quick-insert snippets
  view.querySelectorAll('[data-insert]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const key = btn.getAttribute('data-insert');
      const snippet = QUICK_SNIPPETS[key];
      if (snippet && state.editorInstance) {
        state.editorInstance.insertAtCursor(snippet);
      }
    });
  });

  // Import local .typ file
  const typFileInput = view.querySelector('#typ-file-input');
  view.querySelector('#btn-import-typ')?.addEventListener('click', () => typFileInput?.click());
  view.querySelector('#btn-import-typ-mobile')?.addEventListener('click', () => typFileInput?.click());
  typFileInput?.addEventListener('change', async () => {
    const file = typFileInput.files && typFileInput.files[0];
    typFileInput.value = '';
    if (!file) return;
    if (state.dirty && !window.confirm(`导入「${file.name}」将替换当前编辑器中的源码，是否继续？`)) {
      return;
    }
    try {
      const text = await file.text();
      if (state.editorInstance) {
        state.editorInstance.setValue(text);
      }
      if (!titleEl.value.trim()) {
        const headingMatch = text.match(/^\s*=\s+(.+?)\s*$/m);
        if (headingMatch && headingMatch[1]) {
          titleEl.value = headingMatch[1].trim();
          if (!slugTouched) {
            slugEl.value = slugify(titleEl.value);
          }
        }
      }
      markDirty();
      schedulePreview();
      toast(`已导入 ${file.name}`, 'success');
    } catch (err) {
      toast(`读取文件失败：${err.message}`, 'error');
    }
  });

  const fileInput = view.querySelector('#image-file-input');
  view.querySelector('#btn-upload-image')?.addEventListener('click', () => fileInput?.click());
  view.querySelector('#btn-upload-image-mobile')?.addEventListener('click', () => fileInput?.click());
  fileInput?.addEventListener('change', () => {
    const files = Array.from(fileInput.files || []);
    if (files.length && state.editorInstance?.uploadFiles) {
      state.editorInstance.uploadFiles(files);
    }
    fileInput.value = '';
  });

  const onGlobalKey = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      savePost();
    } else if (e.key === 'Escape') {
      closeMoreMenu();
    }
  };
  window.addEventListener('keydown', onGlobalKey);
  state.keydownCleanup = () => {
    window.removeEventListener('keydown', onGlobalKey);
    document.removeEventListener('click', onDocClick);
  };

  // Initialize editor synchronously (textarea immediately, upgrades to CM6 in background)
  state.editorInstance = createCodeEditor(sourceHost, {
    value: post.source_typ,
    placeholder: '在此输入 Typst 正文…支持直接粘贴截图或拖拽图片上传',
    onChange: () => {
      markDirty();
      schedulePreview();
    },
    onSave: savePost,
    enableUpload: true,
    onUploadStatus: (msg) => { uploadStatusEl.textContent = msg; },
    onEngineReady: (kind) => {
      if (engineLabelEl.isConnected) {
        engineLabelEl.textContent = kind === 'codemirror6' ? 'CodeMirror 6' : '增强编辑器';
      }
    },
  });
  engineLabelEl.textContent = state.editorInstance.kind === 'codemirror6' ? 'CodeMirror 6' : '增强编辑器';

  // Check for local unsaved draft recovery
  try {
    const rawDraft = localStorage.getItem(getDraftKey(postId));
    if (rawDraft) {
      const draft = JSON.parse(rawDraft);
      const initialPublishedLocal = toLocalDatetimeInput(post.published_at);
      const differs = draft && typeof draft === 'object' && (
        (typeof draft.title === 'string' && draft.title !== post.title) ||
        (typeof draft.slug === 'string' && draft.slug !== post.slug) ||
        (typeof draft.summary === 'string' && draft.summary !== (post.summary || '')) ||
        (typeof draft.tags === 'string' && draft.tags !== tagsStr) ||
        (typeof draft.kind === 'string' && draft.kind !== post.kind) ||
        (typeof draft.status === 'string' && draft.status !== post.status) ||
        (typeof draft.pinned === 'boolean' && draft.pinned !== Boolean(post.pinned)) ||
        (typeof draft.allow_pdf === 'boolean' && draft.allow_pdf !== Boolean(post.allow_pdf)) ||
        (typeof draft.allow_source === 'boolean' && draft.allow_source !== Boolean(post.allow_source)) ||
        (typeof draft.published_at_local === 'string' && draft.published_at_local !== initialPublishedLocal) ||
        (typeof draft.source_typ === 'string' && draft.source_typ !== post.source_typ)
      );
      if (differs && draftRecoverySlot) {
        const timeText = draft.savedAt ? formatDate(draft.savedAt) : '刚刚';
        draftRecoverySlot.innerHTML = `
          <div class="draft-recovery-banner" role="status">
            <span>检测到本地未保存草稿（${esc(timeText)}），是否恢复？</span>
            <div class="draft-recovery-actions">
              <button type="button" class="btn btn-primary btn-sm" id="btn-restore-local-draft">恢复</button>
              <button type="button" class="btn btn-sm" id="btn-discard-local-draft">丢弃</button>
            </div>
          </div>
        `;
        draftRecoverySlot.querySelector('#btn-restore-local-draft')?.addEventListener('click', () => {
          if (typeof draft.title === 'string') titleEl.value = draft.title;
          if (typeof draft.slug === 'string') {
            slugEl.value = draft.slug;
            if (draft.slug) slugTouched = true;
          }
          if (typeof draft.summary === 'string') summaryEl.value = draft.summary;
          if (typeof draft.tags === 'string') tagsEl.value = draft.tags;
          if (draft.kind === 'page' || draft.kind === 'post') {
            kindEl.value = draft.kind;
            if (editorHeadingEl && state.editingPostId) {
              editorHeadingEl.textContent = draft.kind === 'page' ? '编辑独立页面' : '编辑文章';
            }
          }
          if (draft.status === 'draft' || draft.status === 'published') statusEl.value = draft.status;
          if (typeof draft.pinned === 'boolean') pinnedEl.checked = draft.pinned;
          if (typeof draft.allow_pdf === 'boolean') allowPdfEl.checked = draft.allow_pdf;
          if (typeof draft.allow_source === 'boolean') allowSourceEl.checked = draft.allow_source;
          if (typeof draft.published_at_local === 'string') {
            publishedAtEl.value = draft.published_at_local;
            publishedAtTouched = Boolean(draft.published_at_touched);
          }
          if (typeof draft.source_typ === 'string' && state.editorInstance) {
            state.editorInstance.setValue(draft.source_typ);
          }
          draftRecoverySlot.innerHTML = '';
          markDirty();
          runPreview();
          toast('已恢复本地草稿', 'success');
        });
        draftRecoverySlot.querySelector('#btn-discard-local-draft')?.addEventListener('click', () => {
          clearLocalDraft(postId);
          toast('已丢弃本地草稿', 'info');
        });
      }
    }
  } catch {}

  // Initial live preview (fires immediately without waiting for CM6 CDN)
  await runPreview();
}

// ---------------------------------------------------------------------------
// Global Template View
// ---------------------------------------------------------------------------

async function renderTemplateView() {
  cleanupActiveView();
  const view = renderShell('template', `
    <div class="view-header">
      <div>
        <h1 class="view-title">全局模板与样式</h1>
        <p class="view-subtitle">编辑全局 Typst 模板与前台自定义 CSS；保存前自动试编译校验。</p>
      </div>
    </div>
    <div id="recompile-status-slot"></div>
    <div id="template-body" class="panel panel-body">正在加载模板…</div>
  `);

  const statusSlot = view.querySelector('#recompile-status-slot');
  const bodyEl = view.querySelector('#template-body');

  function renderRecompileBanner(st) {
    if (!st || (!st.running && !st.in_progress && !(st.failed && st.failed.length) && !(st.errors && st.errors.length))) {
      statusSlot.innerHTML = '';
      return;
    }
    const done = st.done ?? st.completed ?? 0;
    const total = st.total ?? 0;
    const running = Boolean(st.running || st.in_progress);
    const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : (running ? 15 : 100);
    const failed = st.failed || st.errors || [];
    statusSlot.innerHTML = `
      <div class="recompile-banner">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:12px;">
          <strong>${running ? '正在批量重编已发布文章…' : '最近一次批量重编已完成'}</strong>
          <span style="font-variant-numeric:tabular-nums;">${esc(done)} / ${esc(total)}${failed.length ? `（失败 ${failed.length} 篇）` : ''}</span>
        </div>
        ${running ? `<div class="progress-bar"><div class="progress-fill" style="width:${pct}%"></div></div>` : ''}
        ${failed.length ? `
          <ul style="margin:8px 0 0;padding-left:18px;color:var(--admin-danger);font-size:12.5px;">
            ${failed.map((f) => `<li>${esc(typeof f === 'string' ? f : `${f.slug || f.title || f.id}: ${f.error || f.message || ''}`)}</li>`).join('')}
          </ul>
        ` : ''}
      </div>
    `;
  }

  async function pollRecompileStatus() {
    if (!statusSlot.isConnected) return;
    try {
      const st = await apiFetch('/api/admin/recompile/status');
      renderRecompileBanner(st);
      if (st && (st.running || st.in_progress)) {
        state.recompileTimer = window.setTimeout(pollRecompileStatus, 1200);
      }
    } catch {}
  }

  async function loadTemplate() {
    try {
      const data = await apiFetch('/api/admin/template');
      const active = data.active || data.current || data;
      const history = data.history || data.versions || [];

      bodyEl.className = 'template-layout';
      bodyEl.innerHTML = `
        <div class="panel panel-body">
          <div style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;margin-bottom:12px;">
            <div>
              <strong>当前生效版本：<span class="version-num">v${esc(active.version ?? 1)}</span></strong>
              <span class="field-hint" style="margin-left:10px;">${esc(formatDate(active.created_at))}</span>
            </div>
            <button type="button" class="btn btn-sm" id="btn-load-default-tpl">载入最新默认模板</button>
          </div>
          <div class="template-mobile-tabs" role="tablist" aria-label="模板编辑切换">
            <button type="button" class="editor-mobile-tab is-active" data-tpl-tab-btn="typst" role="tab" aria-selected="true">Typst 模板</button>
            <button type="button" class="editor-mobile-tab" data-tpl-tab-btn="css" role="tab" aria-selected="false">自定义 CSS</button>
          </div>
          <div class="template-editors" id="template-editors" data-tpl-tab="typst">
            <div class="field" data-tpl-pane="typst">
              <label for="tpl-typst-code">全局 Typst 模板 (<code>/template.typ</code>)</label>
              <div class="template-code-box">
                <textarea class="textarea textarea-mono" id="tpl-typst-code" spellcheck="false">${esc(active.typst_code || '')}</textarea>
              </div>
            </div>
            <div class="field" data-tpl-pane="css">
              <label for="tpl-custom-css">前台自定义 CSS</label>
              <div class="template-code-box">
                <textarea class="textarea textarea-mono" id="tpl-custom-css" spellcheck="false">${esc(active.custom_css || '')}</textarea>
              </div>
            </div>
          </div>
          <div id="tpl-diagnostics"></div>
          <div class="template-controls">
            <div style="display:flex;flex-wrap:wrap;align-items:center;gap:12px;flex:1;">
              <input class="input" id="tpl-note" type="text" placeholder="变更备注（例如：调整 PDF 页边距）" style="max-width:300px;">
              <label class="checkbox-label">
                <input type="checkbox" id="tpl-recompile" checked>
                保存后重编全部已发布文章
              </label>
            </div>
            <button type="button" class="btn btn-primary" id="btn-save-template">校验并保存新版本</button>
          </div>
        </div>

        <aside class="panel">
          <div class="panel-header">历史版本</div>
          <ul class="version-list">
            ${history.length ? history.map((v) => `
              <li class="version-item">
                <div class="version-item-top">
                  <span class="version-num">v${esc(v.version)} ${v.is_active ? '<span class="status-badge status-published">当前</span>' : ''}</span>
                  ${!v.is_active ? `<button class="btn btn-sm" type="button" data-rollback="${esc(v.version)}">回滚</button>` : ''}
                </div>
                <div class="version-note">${esc(v.note || '无备注')}</div>
                <div class="version-time">${esc(formatDate(v.created_at))}</div>
              </li>
            `).join('') : '<li class="empty-row">暂无历史记录</li>'}
          </ul>
        </aside>
      `;

      const typstEl = bodyEl.querySelector('#tpl-typst-code');
      const cssEl = bodyEl.querySelector('#tpl-custom-css');
      const noteEl = bodyEl.querySelector('#tpl-note');
      const recompileEl = bodyEl.querySelector('#tpl-recompile');
      const diagEl = bodyEl.querySelector('#tpl-diagnostics');
      const tplEditorsEl = bodyEl.querySelector('#template-editors');

      bodyEl.querySelectorAll('[data-tpl-tab-btn]').forEach((tabBtn) => {
        tabBtn.addEventListener('click', () => {
          const target = tabBtn.getAttribute('data-tpl-tab-btn');
          if (tplEditorsEl) tplEditorsEl.dataset.tplTab = target;
          bodyEl.querySelectorAll('[data-tpl-tab-btn]').forEach((b) => {
            const activeTab = b === tabBtn;
            b.classList.toggle('is-active', activeTab);
            b.setAttribute('aria-selected', activeTab ? 'true' : 'false');
          });
        });
      });

      bodyEl.querySelector('#btn-load-default-tpl')?.addEventListener('click', async (e) => {
        if (!window.confirm('将用系统内置的最新默认 Typst 模板与自定义 CSS 替换当前编辑框内容（尚未保存，你可以检查后再保存新版本）。是否继续？')) {
          return;
        }
        const btn = e.currentTarget;
        btn.disabled = true;
        try {
          const def = await apiFetch('/api/admin/template/default');
          if (typeof def?.typst_code === 'string') typstEl.value = def.typst_code;
          if (typeof def?.custom_css === 'string') cssEl.value = def.custom_css;
          if (!noteEl.value.trim()) {
            noteEl.value = '载入最新内置默认模板';
          }
          toast('已载入最新默认模板，请检查后点击保存', 'info');
        } catch (err) {
          toast(`载入默认模板失败：${err.message}`, 'error');
        } finally {
          btn.disabled = false;
        }
      });

      // Allow Tab indent inside template textareas
      [typstEl, cssEl].forEach((ta) => {
        ta.addEventListener('keydown', (e) => {
          if (e.key === 'Tab') {
            e.preventDefault();
            const start = ta.selectionStart;
            const end = ta.selectionEnd;
            ta.value = ta.value.slice(0, start) + '  ' + ta.value.slice(end);
            ta.selectionStart = ta.selectionEnd = start + 2;
          }
        });
      });

      bodyEl.querySelector('#btn-save-template').addEventListener('click', async () => {
        const btn = bodyEl.querySelector('#btn-save-template');
        btn.disabled = true;
        diagEl.innerHTML = '';
        try {
          const res = await apiFetch('/api/admin/template', {
            method: 'PUT',
            json: {
              typst_code: typstEl.value,
              custom_css: cssEl.value,
              note: noteEl.value.trim(),
              recompile_all: recompileEl.checked,
            },
          });
          toast(`模板已保存为 v${res.version}`, 'success');
          if (res.recompile_started) {
            pollRecompileStatus();
          }
          loadTemplate();
        } catch (err) {
          toast(`模板保存失败：${err.message}`, 'error');
          const diags = err.data?.diagnostics;
          if (Array.isArray(diags) && diags.length) {
            diagEl.innerHTML = `
              <ul class="diag-list" style="margin-top:12px;border:1px solid var(--admin-border);border-radius:6px;overflow:hidden;">
                ${diags.map((d) => `
                  <li class="diag-item is-error">
                    <strong>[${esc(d.severity)}]</strong> ${esc(d.file || 'template.typ')}:${esc(d.line ?? '?')}:${esc(d.column ?? '?')} — ${esc(d.message)}
                  </li>
                `).join('')}
              </ul>
            `;
          }
        } finally {
          btn.disabled = false;
        }
      });

      bodyEl.querySelectorAll('[data-rollback]').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const ver = btn.getAttribute('data-rollback');
          if (!window.confirm(`确定回滚至版本 v${ver}？（将基于 v${ver} 生成新的递增版本）`)) return;
          btn.disabled = true;
          try {
            const res = await apiFetch(`/api/admin/template/rollback/${encodeURIComponent(ver)}`, {
              method: 'POST',
              json: { recompile_all: recompileEl.checked },
            });
            toast(`已回滚并生成新版本 v${res.version ?? ''}`, 'success');
            if (res.recompile_started) pollRecompileStatus();
            loadTemplate();
          } catch (err) {
            toast(`回滚失败：${err.message}`, 'error');
            btn.disabled = false;
          }
        });
      });

      pollRecompileStatus();
    } catch (err) {
      if (err.message !== 'Unauthorized') {
        bodyEl.innerHTML = `<div style="color:var(--admin-danger);">加载失败：${esc(err.message)}</div>`;
      }
    }
  }

  await loadTemplate();
}

// ---------------------------------------------------------------------------
// Settings View
// ---------------------------------------------------------------------------

async function renderSettingsView() {
  cleanupActiveView();
  const view = renderShell('settings', `
    <div class="view-header">
      <div>
        <h1 class="view-title">站点设置</h1>
        <p class="view-subtitle">配置站点元数据、PDF 图片域名白名单以及 Cloudflare 图床上传适配器。</p>
      </div>
    </div>
    <div id="settings-body" class="panel panel-body">正在加载设置…</div>
  `);

  const bodyEl = view.querySelector('#settings-body');

  try {
    const data = await apiFetch('/api/admin/settings');
    const uploader = data.uploader_config || {};
    const mode = uploader.mode || 'cloudflare_imgbed';
    const customHeadersText = uploader.custom_headers
      ? (typeof uploader.custom_headers === 'string'
        ? uploader.custom_headers
        : JSON.stringify(uploader.custom_headers, null, 2))
      : '{}';

    bodyEl.className = '';
    bodyEl.innerHTML = `
      <form id="settings-form">
        <section class="panel settings-section">
          <div class="panel-header">站点基本信息</div>
          <div class="panel-body settings-grid">
            <div class="field">
              <label for="s-site-title">站点标题</label>
              <input class="input" id="s-site-title" type="text" value="${esc(data.site_title || 'TyPress')}">
            </div>
            <div class="field">
              <label for="s-author-name">作者名称</label>
              <input class="input" id="s-author-name" type="text" value="${esc(data.author_name || '')}">
            </div>
            <div class="field span-2">
              <label for="s-site-subtitle">站点副标题</label>
              <input class="input" id="s-site-subtitle" type="text" value="${esc(data.site_subtitle || '')}">
            </div>
            <div class="field">
              <label for="s-site-url">站点 URL（用于 RSS 链接）</label>
              <input class="input" id="s-site-url" type="url" placeholder="https://blog.example.com" value="${esc(data.site_url || '')}">
            </div>
            <div class="field">
              <label for="s-pdf-hosts">PDF 允许拉取的图片域名白名单（逗号分隔）</label>
              <input class="input" id="s-pdf-hosts" type="text" placeholder="img.saulchen.com" value="${esc(Array.isArray(data.pdf_allowed_image_hosts) ? data.pdf_allowed_image_hosts.join(', ') : (data.pdf_allowed_image_hosts || 'img.saulchen.com'))}">
            </div>
          </div>
        </section>

        <section class="panel settings-section">
          <div class="panel-header">
            <span>图床上传配置</span>
            <button type="button" class="btn btn-sm" id="btn-test-uploader">测试连通性</button>
          </div>
          <div class="panel-body">
            <div class="field" style="max-width:320px;margin-bottom:14px;">
              <label for="u-mode">上传模式</label>
              <select class="select" id="u-mode">
                <option value="cloudflare_imgbed"${mode === 'cloudflare_imgbed' ? ' selected' : ''}>Cloudflare ImgBed（默认）</option>
                <option value="custom_http"${mode === 'custom_http' ? ' selected' : ''}>自定义 HTTP 上传</option>
                <option value="cloudflare_r2"${mode === 'cloudflare_r2' ? ' selected' : ''}>Cloudflare R2（SigV4 直传）</option>
                <option value="disabled"${mode === 'disabled' ? ' selected' : ''}>禁用上传（纯外链模式）</option>
              </select>
            </div>

            <div class="settings-grid mode-panel" data-mode="cloudflare_imgbed">
              <div class="field">
                <label for="u-base-url">图床 Base URL</label>
                <input class="input" id="u-base-url" type="url" placeholder="https://img.saulchen.com" value="${esc(uploader.base_url || 'https://img.saulchen.com')}">
              </div>
              <div class="field">
                <label for="u-upload-path">上传路径</label>
                <input class="input" id="u-upload-path" type="text" placeholder="/upload" value="${esc(uploader.upload_path || '/upload')}">
              </div>
              <div class="field">
                <label for="u-upload-folder">上传目录 (uploadFolder)</label>
                <input class="input" id="u-upload-folder" type="text" placeholder="blog" value="${esc(uploader.upload_folder || 'blog')}">
              </div>
              <div class="field">
                <label for="u-upload-channel">上传渠道 (uploadChannel，可选)</label>
                <input class="input" id="u-upload-channel" type="text" placeholder="cfr2 / telegram" value="${esc(uploader.upload_channel || '')}">
              </div>
              <div class="field">
                <label for="u-auth-code">Auth Code（留空或保持 ${MASKED_SECRET} 则保留原值）</label>
                <input class="input" id="u-auth-code" type="password" placeholder="${MASKED_SECRET}" value="${esc(uploader.auth_code || '')}">
              </div>
              <div class="field">
                <label for="u-api-token">API Token（Bearer，可选）</label>
                <input class="input" id="u-api-token" type="password" placeholder="${MASKED_SECRET}" value="${esc(uploader.api_token || '')}">
              </div>
            </div>

            <div class="settings-grid mode-panel" data-mode="custom_http">
              <div class="field span-2">
                <label for="u-custom-endpoint">上传 Endpoint URL</label>
                <input class="input" id="u-custom-endpoint" type="url" placeholder="https://example.com/upload" value="${esc(uploader.custom_endpoint || '')}">
              </div>
              <div class="field">
                <label for="u-custom-field">文件字段名</label>
                <input class="input" id="u-custom-field" type="text" placeholder="file" value="${esc(uploader.custom_file_field || 'file')}">
              </div>
              <div class="field">
                <label for="u-custom-path">JSON 路径提取器</label>
                <input class="input" id="u-custom-path" type="text" placeholder="0.src 或 data.url" value="${esc(uploader.custom_response_path || '0.src')}">
              </div>
              <div class="field span-2">
                <label for="u-custom-prefix">URL 前缀（返回相对路径时拼接）</label>
                <input class="input" id="u-custom-prefix" type="text" placeholder="https://img.example.com" value="${esc(uploader.custom_url_prefix || '')}">
              </div>
              <div class="field span-2">
                <label for="u-custom-headers">自定义请求头 JSON</label>
                <textarea class="textarea textarea-mono" id="u-custom-headers" rows="3">${esc(customHeadersText)}</textarea>
              </div>
            </div>

            <div class="settings-grid mode-panel" data-mode="cloudflare_r2">
              <div class="field">
                <label for="u-r2-account">Account ID</label>
                <input class="input" id="u-r2-account" type="text" value="${esc(uploader.r2_account_id || '')}">
              </div>
              <div class="field">
                <label for="u-r2-bucket">Bucket 名称</label>
                <input class="input" id="u-r2-bucket" type="text" value="${esc(uploader.r2_bucket || '')}">
              </div>
              <div class="field">
                <label for="u-r2-access-key">Access Key ID</label>
                <input class="input" id="u-r2-access-key" type="text" value="${esc(uploader.r2_access_key_id || '')}">
              </div>
              <div class="field">
                <label for="u-r2-secret-key">Secret Access Key</label>
                <input class="input" id="u-r2-secret-key" type="password" placeholder="${MASKED_SECRET}" value="${esc(uploader.r2_secret_access_key || '')}">
              </div>
              <div class="field">
                <label for="u-r2-public-url">公开访问 Base URL</label>
                <input class="input" id="u-r2-public-url" type="url" placeholder="https://img.saulchen.com" value="${esc(uploader.r2_public_base_url || '')}">
              </div>
              <div class="field">
                <label for="u-r2-prefix">对象键前缀</label>
                <input class="input" id="u-r2-prefix" type="text" placeholder="blog" value="${esc(uploader.r2_prefix || 'blog')}">
              </div>
            </div>

            <div class="mode-panel field-hint" data-mode="disabled">
              已禁用后台图片上传，你仍可在 Typst 文章中手动使用 <code>#pic("https://...")</code> 插入外部图片链接。
            </div>

            <div id="test-uploader-result"></div>
          </div>
        </section>

        <section class="panel settings-section">
          <div class="panel-header">Giscus 评论配置（可选）</div>
          <div class="panel-body">
            <p class="field-hint" style="margin:0 0 14px;">填写 GitHub Discussions 的 Giscus 参数后，公开文章底部将显示评论区并自动同步深浅主题；留空则关闭评论。</p>
            <div class="settings-grid">
              <div class="field">
                <label for="s-giscus-repo">仓库 (repo)</label>
                <input class="input" id="s-giscus-repo" type="text" placeholder="owner/repo" value="${esc(data.giscus_repo || '')}">
              </div>
              <div class="field">
                <label for="s-giscus-repo-id">仓库 ID (repo-id)</label>
                <input class="input" id="s-giscus-repo-id" type="text" placeholder="R_kgDO..." value="${esc(data.giscus_repo_id || '')}">
              </div>
              <div class="field">
                <label for="s-giscus-category">分类名称 (category)</label>
                <input class="input" id="s-giscus-category" type="text" placeholder="Announcements" value="${esc(data.giscus_category || '')}">
              </div>
              <div class="field">
                <label for="s-giscus-category-id">分类 ID (category-id)</label>
                <input class="input" id="s-giscus-category-id" type="text" placeholder="DIC_kwDO..." value="${esc(data.giscus_category_id || '')}">
              </div>
            </div>
          </div>
        </section>

        <div style="display:flex;justify-content:flex-end;gap:10px;">
          <button type="submit" class="btn btn-primary" id="btn-save-settings">保存设置</button>
        </div>
      </form>

      <hr class="security-divider">

      <div id="account-security-section">
        <section class="panel settings-section">
          <div class="panel-header">
            <span>账号安全与会话管理</span>
            <button type="button" class="btn btn-sm btn-danger" id="btn-revoke-other-sessions" disabled>下线其他设备</button>
          </div>
          <div class="panel-body">
            <div style="font-size:12.5px;font-weight:600;color:var(--admin-text-secondary);margin-bottom:8px;">当前活跃会话</div>
            <div id="sessions-list-slot" class="field-hint">正在加载会话列表…</div>
          </div>
        </section>

        <section class="panel settings-section">
          <div class="panel-header">修改管理员密码</div>
          <div class="panel-body" id="password-section-slot">
            <div class="field-hint">正在检测账号配置…</div>
          </div>
        </section>
      </div>
    `;

    const modeSelect = bodyEl.querySelector('#u-mode');
    const syncModePanels = () => {
      const m = modeSelect.value;
      bodyEl.querySelectorAll('.mode-panel').forEach((panel) => {
        panel.style.display = panel.getAttribute('data-mode') === m ? '' : 'none';
      });
    };
    modeSelect.addEventListener('change', syncModePanels);
    syncModePanels();

    function collectSettingsPayload() {
      let customHeaders = {};
      try {
        const raw = bodyEl.querySelector('#u-custom-headers').value.trim();
        customHeaders = raw ? JSON.parse(raw) : {};
        if (!customHeaders || typeof customHeaders !== 'object' || Array.isArray(customHeaders)) {
          throw new Error('not object');
        }
      } catch {
        throw new Error('自定义请求头必须是合法的 JSON 对象');
      }
      return {
        site_title: bodyEl.querySelector('#s-site-title').value.trim(),
        site_subtitle: bodyEl.querySelector('#s-site-subtitle').value.trim(),
        site_url: bodyEl.querySelector('#s-site-url').value.trim(),
        author_name: bodyEl.querySelector('#s-author-name').value.trim(),
        pdf_allowed_image_hosts: bodyEl.querySelector('#s-pdf-hosts').value.trim(),
        giscus_repo: bodyEl.querySelector('#s-giscus-repo').value.trim(),
        giscus_repo_id: bodyEl.querySelector('#s-giscus-repo-id').value.trim(),
        giscus_category: bodyEl.querySelector('#s-giscus-category').value.trim(),
        giscus_category_id: bodyEl.querySelector('#s-giscus-category-id').value.trim(),
        uploader_config: {
          mode: modeSelect.value,
          base_url: bodyEl.querySelector('#u-base-url').value.trim(),
          upload_path: bodyEl.querySelector('#u-upload-path').value.trim(),
          upload_folder: bodyEl.querySelector('#u-upload-folder').value.trim(),
          upload_channel: bodyEl.querySelector('#u-upload-channel').value.trim(),
          auth_code: bodyEl.querySelector('#u-auth-code').value.trim(),
          api_token: bodyEl.querySelector('#u-api-token').value.trim(),
          custom_endpoint: bodyEl.querySelector('#u-custom-endpoint').value.trim(),
          custom_file_field: bodyEl.querySelector('#u-custom-field').value.trim() || 'file',
          custom_response_path: bodyEl.querySelector('#u-custom-path').value.trim(),
          custom_url_prefix: bodyEl.querySelector('#u-custom-prefix').value.trim(),
          custom_headers: customHeaders,
          r2_account_id: bodyEl.querySelector('#u-r2-account').value.trim(),
          r2_bucket: bodyEl.querySelector('#u-r2-bucket').value.trim(),
          r2_access_key_id: bodyEl.querySelector('#u-r2-access-key').value.trim(),
          r2_secret_access_key: bodyEl.querySelector('#u-r2-secret-key').value.trim(),
          r2_public_base_url: bodyEl.querySelector('#u-r2-public-url').value.trim(),
          r2_prefix: bodyEl.querySelector('#u-r2-prefix').value.trim(),
        },
      };
    }

    bodyEl.querySelector('#btn-test-uploader').addEventListener('click', async () => {
      const btn = bodyEl.querySelector('#btn-test-uploader');
      const resEl = bodyEl.querySelector('#test-uploader-result');
      btn.disabled = true;
      btn.textContent = '检测中…';
      resEl.innerHTML = '';
      try {
        const { uploader_config } = collectSettingsPayload();
        const res = await apiFetch('/api/admin/settings/test-uploader', {
          method: 'POST',
          json: { uploader_config },
        });
        resEl.innerHTML = `<div class="test-result ${res.ok ? 'is-ok' : 'is-fail'}">${esc(res.message || (res.ok ? '连通性正常' : '连接失败'))}${res.status ? ` (HTTP ${esc(res.status)})` : ''}</div>`;
      } catch (err) {
        resEl.innerHTML = `<div class="test-result is-fail">测试失败：${esc(err.message)}</div>`;
      } finally {
        btn.disabled = false;
        btn.textContent = '测试连通性';
      }
    });

    bodyEl.querySelector('#settings-form').addEventListener('submit', async (e) => {
      e.preventDefault();
      const saveBtn = bodyEl.querySelector('#btn-save-settings');
      saveBtn.disabled = true;
      try {
        const payload = collectSettingsPayload();
        await apiFetch('/api/admin/settings', {
          method: 'PUT',
          json: payload,
        });
        toast('设置已保存', 'success');
        renderSettingsView();
      } catch (err) {
        toast(`保存失败：${err.message}`, 'error');
        saveBtn.disabled = false;
      }
    });

    // Independent Account Security & Sessions Loader
    const sessionsSlot = bodyEl.querySelector('#sessions-list-slot');
    const passwordSlot = bodyEl.querySelector('#password-section-slot');
    const revokeOthersBtn = bodyEl.querySelector('#btn-revoke-other-sessions');

    async function loadAccountSecurity() {
      if (!sessionsSlot || !passwordSlot) return;
      try {
        const sec = await apiFetch('/api/admin/account/sessions');
        const sessions = Array.isArray(sec?.sessions) ? sec.sessions : [];
        const otherCount = sessions.filter((s) => !s.is_current).length;
        if (revokeOthersBtn) revokeOthersBtn.disabled = otherCount === 0;

        if (!sessions.length) {
          sessionsSlot.innerHTML = '<div class="field-hint">暂无活跃会话记录。</div>';
        } else {
          sessionsSlot.innerHTML = `
            <ul class="session-list">
              ${sessions.map((s) => `
                <li class="session-item">
                  <div class="session-item-main">
                    <code>${esc(s.id_prefix || 'session')}…</code>
                    ${s.is_current ? '<span class="status-badge status-published">当前设备</span>' : '<span class="mini-badge mini-badge-page">其他设备</span>'}
                  </div>
                  <div class="session-item-meta">
                    登录：${esc(formatDate(s.created_at))} · 过期：${esc(formatDate(s.expires_at))}
                  </div>
                </li>
              `).join('')}
            </ul>
          `;
        }

        if (sec?.password_managed_by_env) {
          passwordSlot.innerHTML = `
            <div class="info-banner">
              当前管理员密码由环境变量（<code>ADMIN_PASSWORD</code> 或 <code>ADMIN_PASSWORD_HASH</code>）接管，无法在网页后台直接修改。如需更换密码，请更新服务器环境变量并重启 TyPress 服务。
            </div>
          `;
        } else {
          passwordSlot.innerHTML = `
            <form id="password-change-form" class="settings-grid">
              <div class="field span-2" style="max-width:380px;">
                <label for="pw-current">当前密码</label>
                <input class="input" id="pw-current" type="password" autocomplete="current-password" required>
              </div>
              <div class="field">
                <label for="pw-new">新密码（至少 8 位）</label>
                <input class="input" id="pw-new" type="password" autocomplete="new-password" minlength="8" required>
              </div>
              <div class="field">
                <label for="pw-confirm">确认新密码</label>
                <input class="input" id="pw-confirm" type="password" autocomplete="new-password" minlength="8" required>
              </div>
              <div class="span-2" style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;">
                <label class="checkbox-label">
                  <input type="checkbox" id="pw-revoke-others" checked>
                  修改密码后同时下线其他设备
                </label>
                <button type="submit" class="btn btn-primary" id="btn-change-password">修改密码</button>
              </div>
            </form>
          `;

          const pwForm = passwordSlot.querySelector('#password-change-form');
          pwForm?.addEventListener('submit', async (e) => {
            e.preventDefault();
            const currentPassword = passwordSlot.querySelector('#pw-current').value;
            const newPassword = passwordSlot.querySelector('#pw-new').value;
            const confirmPassword = passwordSlot.querySelector('#pw-confirm').value;
            const revokeOtherSessions = passwordSlot.querySelector('#pw-revoke-others').checked;
            if (newPassword.length < 8) {
              toast('新密码长度至少为 8 位', 'error');
              return;
            }
            if (newPassword !== confirmPassword) {
              toast('两次输入的新密码不一致', 'error');
              return;
            }
            const btn = passwordSlot.querySelector('#btn-change-password');
            btn.disabled = true;
            btn.textContent = '提交中…';
            try {
              await apiFetch('/api/admin/account/password', {
                method: 'PUT',
                json: {
                  current_password: currentPassword,
                  new_password: newPassword,
                  revoke_other_sessions: revokeOtherSessions,
                },
              });
              pwForm.reset();
              passwordSlot.querySelector('#pw-revoke-others').checked = true;
              toast('管理员密码已更新', 'success');
              loadAccountSecurity();
            } catch (err) {
              toast(`修改密码失败：${err.message}`, 'error');
            } finally {
              btn.disabled = false;
              btn.textContent = '修改密码';
            }
          });
        }
      } catch (err) {
        if (err.message !== 'Unauthorized') {
          sessionsSlot.innerHTML = `<div style="color:var(--admin-danger);">加载会话信息失败：${esc(err.message)}</div>`;
          passwordSlot.innerHTML = `<div style="color:var(--admin-danger);">无法检测密码配置：${esc(err.message)}</div>`;
        }
      }
    }

    revokeOthersBtn?.addEventListener('click', async () => {
      if (!window.confirm('确定下线除当前设备外的所有其他登录会话？')) return;
      revokeOthersBtn.disabled = true;
      try {
        const res = await apiFetch('/api/admin/account/sessions/others', { method: 'DELETE' });
        toast(`已下线 ${res?.revoked ?? 0} 个其他设备会话`, 'success');
        await loadAccountSecurity();
      } catch (err) {
        toast(`操作失败：${err.message}`, 'error');
        revokeOthersBtn.disabled = false;
      }
    });

    await loadAccountSecurity();
  } catch (err) {
    if (err.message !== 'Unauthorized') {
      bodyEl.innerHTML = `<div style="color:var(--admin-danger);">加载设置失败：${esc(err.message)}</div>`;
    }
  }
}

// ---------------------------------------------------------------------------
// Router & Bootstrap
// ---------------------------------------------------------------------------

async function handleRoute() {
  if (!state.user) {
    renderLogin();
    return;
  }
  const hash = window.location.hash || '#/posts';
  state.lastHash = hash;
  if (hash === '#/posts/new') {
    await renderEditorView(null);
    return;
  }
  const postMatch = hash.match(/^#\/posts\/([^/]+)$/);
  if (postMatch) {
    await renderEditorView(decodeURIComponent(postMatch[1]));
    return;
  }
  if (hash === '#/template') {
    await renderTemplateView();
    return;
  }
  if (hash === '#/settings') {
    await renderSettingsView();
    return;
  }
  await renderPostsView();
}

async function bootstrap() {
  window.addEventListener('beforeunload', (e) => {
    if (!state.dirty) return;
    e.preventDefault();
    e.returnValue = '';
  });

  window.addEventListener('hashchange', () => {
    const nextHash = window.location.hash || '#/posts';
    if (nextHash === state.lastHash) return;
    if (state.dirty) {
      const leave = window.confirm('当前有未保存的更改，确定要离开吗？');
      if (!leave) {
        window.history.replaceState(null, '', state.lastHash);
        return;
      }
      state.dirty = false;
    }
    state.lastHash = nextHash;
    handleRoute();
  });
  try {
    const me = await apiFetch('/api/auth/me');
    if (me && me.authenticated !== false && me.username) {
      state.user = { username: me.username };
      await handleRoute();
      return;
    }
  } catch {}
  renderLogin();
}

bootstrap();
