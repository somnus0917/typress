import { state, cleanupActiveView } from '../state.js';
import { esc, toast, formatDate, updatePreviewCustomCss } from '../utils.js';
import { apiFetch } from '../api.js';
import { createCodeEditor } from '../editor-core.js';
import { renderShell } from '../shell.js';

export async function renderTemplateView() {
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
