import { state, cleanupActiveView, navigate } from '../state.js';
import {
  esc,
  toast,
  slugify,
  formatDate,
  toLocalDatetimeInput,
  fromLocalDatetimeInput,
  getPublicUrl,
  isScheduledPost,
  copyTextToClipboard,
  updatePreviewCustomCss,
} from '../utils.js';
import { apiFetch } from '../api.js';
import { createCodeEditor } from '../editor-core.js';
import { renderShell } from '../shell.js';

const QUICK_SNIPPETS = {
  callout: '\n#callout(kind: "note", title: "提示")[\n  在这里编写提示内容。\n]\n',
  pic: '\n#pic("https://example.com/image.png", alt: "图片说明", caption: "图注")\n',
  frame: '\n#frame[\n  #rect(width: 100%, inset: 12pt, radius: 6pt, stroke: 0.8pt + luma(160))[\n    在这里绘制 Typst 矢量图形\n  ]\n]\n',
  math: '\n$\n  f(x) = integral_(-infinity)^(infinity) hat(f)(xi) e^(2 pi i xi x) d xi\n$\n',
  code: '\n```rust\nfn main() {\n  println!("Hello, TyPress!");\n}\n```\n',
  table: '\n#table(\n  columns: (auto, 1fr, 1fr),\n  [*列 1*], [*列 2*], [*列 3*],\n  [内容 A], [内容 B], [内容 C],\n)\n',
};

export async function renderEditorView(postId = null) {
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
