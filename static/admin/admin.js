// TyPress Zero-Node.js Admin SPA (Native ES Modules + CodeMirror 6 dynamic import w/ fallback)

const CSRF_HEADER = { 'X-Requested-With': 'typress' };
const MASKED_SECRET = '••••••••';

const PREVIEW_CUSTOM_CSS_ID = 'typress-preview-custom-css';

const state = {
  user: null,
  route: 'posts',
  editingPostId: null,
  postsQuery: { status: '', tag: '', q: '', page: 1, per_page: 20 },
  editorInstance: null,
  previewTimer: null,
  recompileTimer: null,
  dirty: false,
  lastHash: window.location.hash || '#/posts',
  keydownCleanup: null,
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
    const loader = Promise.all([
      import('https://esm.sh/@codemirror/state@6'),
      import('https://esm.sh/@codemirror/view@6'),
      import('https://esm.sh/@codemirror/commands@6'),
    ]);
    const [cmState, cmView, cmCommands] = await withTimeout(loader, 3500);
    return { cmState, cmView, cmCommands };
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

        const { cmState, cmView, cmCommands } = cm;
        const extensions = [
          cmView.lineNumbers(),
          cmView.highlightActiveLine(),
          cmView.EditorView.lineWrapping,
          cmCommands.history(),
          cmView.keymap.of([
            {
              key: 'Mod-s',
              run: () => {
                onSave?.();
                return true;
              },
            },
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
        ];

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
  appEl.innerHTML = `
    <div class="admin-shell">
      <aside class="admin-sidebar">
        <a class="sidebar-brand" href="#/posts">
          <span class="site-brand-mark" aria-hidden="true">T</span>
          <span>TyPress</span>
        </a>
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
        <div class="admin-content${fullscreen ? ' is-fullscreen' : ''}" id="admin-view">
          ${bodyHtml}
        </div>
      </main>
    </div>
  `;

  document.getElementById('btn-admin-theme')?.addEventListener('click', toggleTheme);
  document.getElementById('btn-logout')?.addEventListener('click', async () => {
    if (state.dirty && !window.confirm('当前有未保存的更改，确定要离开吗？')) {
      return;
    }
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
        <p class="view-subtitle">创建、编辑、筛选与发布你的 Typst 博客文章。</p>
      </div>
      <a class="btn btn-primary" href="#/posts/new">+ 新建文章</a>
    </div>
    <div class="panel">
      <div class="filter-bar">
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
      <div class="table-footer" id="posts-pagination"></div>
    </div>
  `);

  const tbody = view.querySelector('#posts-tbody');
  const pagEl = view.querySelector('#posts-pagination');

  async function loadPosts() {
    tbody.innerHTML = '<tr><td colspan="5" class="empty-row">加载中…</td></tr>';
    const params = new URLSearchParams();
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
      } else {
        tbody.innerHTML = items.map((p) => {
          const tags = Array.isArray(p.tags)
            ? p.tags.map((t) => (typeof t === 'string' ? t : t.name)).join(', ')
            : '';
          const statusClass = p.status === 'published' ? 'status-published' : 'status-draft';
          const statusLabel = p.status === 'published' ? '已发布' : '草稿';
          return `
            <tr>
              <td>
                <div class="post-row-title" data-edit="${esc(p.id)}">${esc(p.title)}</div>
                <div class="post-row-slug">/${esc(p.slug)}</div>
              </td>
              <td><span class="status-badge ${statusClass}">${statusLabel}</span></td>
              <td>${tags ? esc(tags) : '<span style="color:var(--admin-text-muted)">—</span>'}</td>
              <td style="font-variant-numeric:tabular-nums;">${esc(formatDate(p.updated_at || p.published_at || p.created_at))}</td>
              <td>
                <div class="row-actions">
                  <button class="btn btn-sm" type="button" data-edit="${esc(p.id)}">编辑</button>
                  ${p.status === 'published'
                    ? `<a class="btn btn-sm btn-ghost" href="/posts/${encodeURIComponent(p.slug)}" target="_blank" rel="noopener">预览</a>`
                    : ''}
                  <button class="btn btn-sm btn-danger" type="button" data-delete="${esc(p.id)}" data-title="${esc(p.title)}">删除</button>
                </div>
              </td>
            </tr>
          `;
        }).join('');

        tbody.querySelectorAll('[data-edit]').forEach((el) => {
          el.addEventListener('click', () => navigate(`#/posts/${el.getAttribute('data-edit')}`));
        });
        tbody.querySelectorAll('[data-delete]').forEach((el) => {
          el.addEventListener('click', async () => {
            const id = el.getAttribute('data-delete');
            const title = el.getAttribute('data-title');
            if (!window.confirm(`确定要删除文章《${title}》吗？此操作不可恢复。`)) return;
            try {
              await apiFetch(`/api/admin/posts/${encodeURIComponent(id)}`, { method: 'DELETE' });
              toast('文章已删除', 'success');
              loadPosts();
            } catch (err) {
              toast(`删除失败：${err.message}`, 'error');
            }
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
      }
    }
  }

  const applyFilter = () => {
    q.status = view.querySelector('#filter-status').value;
    q.tag = view.querySelector('#filter-tag').value.trim();
    q.q = view.querySelector('#filter-q').value.trim();
    q.page = 1;
    loadPosts();
  };

  view.querySelector('#filter-status').addEventListener('change', applyFilter);
  view.querySelector('#filter-apply').addEventListener('click', applyFilter);
  view.querySelector('#filter-q').addEventListener('keydown', (e) => { if (e.key === 'Enter') applyFilter(); });
  view.querySelector('#filter-tag').addEventListener('keydown', (e) => { if (e.key === 'Enter') applyFilter(); });

  await loadPosts();
}

// ---------------------------------------------------------------------------
// Split-Screen Post Editor View
// ---------------------------------------------------------------------------

async function renderEditorView(postId = null) {
  cleanupActiveView();
  state.editingPostId = postId;

  let post = {
    title: '',
    slug: '',
    summary: '',
    source_typ: '= 新文章\n\n在这里开始使用 Typst 写作。\n\n$ E = m c^2 $\n',
    status: 'draft',
    allow_pdf: true,
    tags: [],
  };

  if (postId) {
    renderShell('posts', '<div class="admin-loading" style="min-height:60vh;">正在加载文章…</div>', { fullscreen: true });
    try {
      const loaded = await apiFetch(`/api/admin/posts/${encodeURIComponent(postId)}`);
      post = {
        ...post,
        ...loaded,
        allow_pdf: loaded.allow_pdf !== false && loaded.allow_pdf !== 0,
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
        <a class="btn btn-sm btn-ghost" href="#/posts">← 返回列表</a>
        <strong id="editor-heading">${postId ? '编辑文章' : '新建文章'}</strong>
        <span class="editor-save-state" id="save-state"></span>
      </div>
      <div class="editor-topbar-right">
        <label class="checkbox-label">
          <input type="checkbox" id="post-allow-pdf"${post.allow_pdf ? ' checked' : ''}>
          允许导出 PDF
        </label>
        <button type="button" class="btn btn-sm" id="btn-preview-pdf">预览 PDF</button>
        ${postId && post.status === 'published' && post.slug
          ? `<a class="btn btn-sm" id="btn-view-public" href="/posts/${encodeURIComponent(post.slug)}" target="_blank" rel="noopener">查看前台 ↗</a>`
          : ''}
        <button type="button" class="btn btn-primary btn-sm" id="btn-save-post">保存 (Ctrl+S)</button>
      </div>
    </div>

    <div class="editor-meta-strip">
      <div class="field">
        <label for="post-title">标题</label>
        <input class="input" id="post-title" type="text" placeholder="文章标题" value="${esc(post.title)}">
      </div>
      <div class="field">
        <label for="post-slug">Slug</label>
        <input class="input" id="post-slug" type="text" placeholder="url-friendly-slug" value="${esc(post.slug)}">
      </div>
      <div class="field">
        <label for="post-tags">标签（逗号分隔）</label>
        <input class="input" id="post-tags" type="text" placeholder="typst, rust, notes" value="${esc(tagsStr)}">
      </div>
      <div class="field" style="min-width:110px;">
        <label for="post-status">状态</label>
        <select class="select" id="post-status">
          <option value="draft"${post.status === 'draft' ? ' selected' : ''}>草稿</option>
          <option value="published"${post.status === 'published' ? ' selected' : ''}>已发布</option>
        </select>
      </div>
    </div>
    <div class="editor-summary-row">
      <input class="input" id="post-summary" type="text" placeholder="简短摘要（用于首页列表与 RSS 描述）" value="${esc(post.summary || '')}">
    </div>

    <div class="editor-split">
      <section class="editor-pane editor-pane-source">
        <div class="editor-pane-header">
          <span>Typst 源码 · <span id="editor-engine-label">textarea</span></span>
          <div class="editor-pane-tools">
            <span id="upload-status" style="color:var(--admin-accent);font-weight:500;"></span>
            <input type="file" id="image-file-input" accept="image/*" multiple hidden>
            <button type="button" class="btn btn-sm" id="btn-upload-image">插入图片</button>
          </div>
        </div>
        <div class="editor-host" id="source-editor-host"></div>
      </section>

      <section class="editor-pane">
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
  `, { fullscreen: true });

  const editorHeadingEl = view.querySelector('#editor-heading');
  const topbarRightEl = view.querySelector('.editor-topbar-right');
  const saveBtnEl = view.querySelector('#btn-save-post');
  const saveStateEl = view.querySelector('#save-state');
  const titleEl = view.querySelector('#post-title');
  const slugEl = view.querySelector('#post-slug');
  const tagsEl = view.querySelector('#post-tags');
  const statusEl = view.querySelector('#post-status');
  const summaryEl = view.querySelector('#post-summary');
  const allowPdfEl = view.querySelector('#post-allow-pdf');
  const previewOutEl = view.querySelector('#preview-output');
  const previewStatusEl = view.querySelector('#preview-status');
  const diagBarEl = view.querySelector('#diagnostics-bar');
  const uploadStatusEl = view.querySelector('#upload-status');
  const engineLabelEl = view.querySelector('#editor-engine-label');
  const sourceHost = view.querySelector('#source-editor-host');

  function syncPublicViewLink(slug, status) {
    let link = view.querySelector('#btn-view-public');
    const shouldShow = Boolean(state.editingPostId && slug && status === 'published');
    if (shouldShow) {
      const href = `/posts/${encodeURIComponent(slug)}`;
      if (!link) {
        link = document.createElement('a');
        link.id = 'btn-view-public';
        link.className = 'btn btn-sm';
        link.target = '_blank';
        link.rel = 'noopener';
        link.textContent = '查看前台 ↗';
        topbarRightEl.insertBefore(link, saveBtnEl);
      }
      link.href = href;
      link.hidden = false;
    } else if (link) {
      link.remove();
    }
  }

  let slugTouched = Boolean(postId || post.slug);
  slugEl.addEventListener('input', () => { slugTouched = true; markDirty(); });
  titleEl.addEventListener('input', () => {
    if (!slugTouched) slugEl.value = slugify(titleEl.value);
    markDirty();
    schedulePreview();
  });
  [tagsEl, summaryEl].forEach((el) => {
    el.addEventListener('input', markDirty);
  });
  [tagsEl, statusEl, summaryEl, allowPdfEl].forEach((el) => {
    el.addEventListener('change', markDirty);
  });

  function markDirty() {
    state.dirty = true;
    if (saveStateEl) saveStateEl.textContent = '未保存更改';
  }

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
        ${diagnostics.map((d) => `
          <li class="diag-item ${d.severity === 'error' ? 'is-error' : 'is-warning'}">
            <div><strong>[${esc(d.severity)}]</strong> ${esc(d.file || 'post.typ')}:${esc(d.line ?? '?')}:${esc(d.column ?? '?')} — ${esc(d.message)}</div>
            ${Array.isArray(d.hints) && d.hints.length
              ? d.hints.map((h) => `<div class="diag-hint">提示：${esc(h)}</div>`).join('')
              : ''}
          </li>
        `).join('')}
      </ul>
    `;
  }

  let previewSeq = 0;
  async function runPreview() {
    const seq = ++previewSeq;
    const source_typ = state.editorInstance ? state.editorInstance.getValue() : post.source_typ;
    previewStatusEl.textContent = '编译中…';
    try {
      const data = await apiFetch('/api/admin/preview', {
        method: 'POST',
        json: {
          title: titleEl.value.trim() || 'Untitled',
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
    } catch (err) {
      if (seq !== previewSeq || !previewOutEl.isConnected) return;
      previewStatusEl.textContent = '预览失败';
      renderDiagnostics([{ severity: 'error', file: 'post.typ', line: 1, column: 1, message: err.message, hints: [] }], false);
    }
  }

  function schedulePreview() {
    if (state.previewTimer) window.clearTimeout(state.previewTimer);
    state.previewTimer = window.setTimeout(runPreview, 300);
  }

  async function savePost() {
    const title = titleEl.value.trim();
    if (!title) {
      toast('请填写文章标题', 'error');
      titleEl.focus();
      return;
    }
    const slug = slugEl.value.trim() || slugify(title);
    slugEl.value = slug;
    const tags = tagsEl.value
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    const payload = {
      title,
      slug,
      summary: summaryEl.value.trim(),
      source_typ: state.editorInstance ? state.editorInstance.getValue() : post.source_typ,
      status: statusEl.value,
      allow_pdf: allowPdfEl.checked,
      tags,
    };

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
      if (!state.editingPostId && saved && saved.id) {
        state.editingPostId = saved.id;
        const nextHash = `#/posts/${encodeURIComponent(saved.id)}`;
        window.history.replaceState(null, '', nextHash);
        state.lastHash = nextHash;
      }
      if (editorHeadingEl && state.editingPostId) {
        editorHeadingEl.textContent = '编辑文章';
      }
      const resolvedSlug = (saved && typeof saved.slug === 'string' && saved.slug)
        ? saved.slug
        : (saved?.post?.slug || slug);
      if (resolvedSlug) {
        slugEl.value = resolvedSlug;
        slugTouched = true;
      }
      syncPublicViewLink(resolvedSlug, statusEl.value);

      const diagnostics = Array.isArray(saved?.diagnostics) ? saved.diagnostics : [];
      const compiledOk = saved?.compiled_ok !== false && !diagnostics.some((d) => d.severity === 'error');
      state.dirty = false;
      saveStateEl.textContent = compiledOk
        ? `已保存于 ${new Date().toLocaleTimeString()}`
        : `已保存（存在编译错误）· ${new Date().toLocaleTimeString()}`;
      if (compiledOk) {
        toast('文章已保存', 'success');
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
      saveBtnEl.disabled = false;
    }
  }

  async function previewPdf() {
    const btn = view.querySelector('#btn-preview-pdf');
    btn.disabled = true;
    btn.textContent = '生成 PDF…';
    try {
      const blob = await apiFetch('/api/admin/preview/pdf', {
        method: 'POST',
        responseType: 'blob',
        json: {
          title: titleEl.value.trim() || 'Untitled',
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
      btn.disabled = false;
      btn.textContent = '预览 PDF';
    }
  }

  saveBtnEl.addEventListener('click', savePost);
  view.querySelector('#btn-preview-pdf').addEventListener('click', previewPdf);

  const fileInput = view.querySelector('#image-file-input');
  view.querySelector('#btn-upload-image').addEventListener('click', () => fileInput.click());
  fileInput.addEventListener('change', () => {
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
    }
  };
  window.addEventListener('keydown', onGlobalKey);
  state.keydownCleanup = () => window.removeEventListener('keydown', onGlobalKey);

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
          <div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:12px;">
            <strong>当前生效版本：<span class="version-num">v${esc(active.version ?? 1)}</span></strong>
            <span class="field-hint">${esc(formatDate(active.created_at))}</span>
          </div>
          <div class="template-editors">
            <div class="field">
              <label for="tpl-typst-code">全局 Typst 模板 (<code>/template.typ</code>)</label>
              <div class="template-code-box">
                <textarea class="textarea textarea-mono" id="tpl-typst-code" spellcheck="false">${esc(active.typst_code || '')}</textarea>
              </div>
            </div>
            <div class="field">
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

        <div style="display:flex;justify-content:flex-end;gap:10px;">
          <button type="submit" class="btn btn-primary" id="btn-save-settings">保存设置</button>
        </div>
      </form>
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
