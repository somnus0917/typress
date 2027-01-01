import { state, cleanupActiveView, navigate } from '../state.js';
import { esc, toast, formatDate, getPublicUrl, isScheduledPost } from '../utils.js';
import { apiFetch } from '../api.js';
import { renderShell } from '../shell.js';

export async function renderPostsView() {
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

