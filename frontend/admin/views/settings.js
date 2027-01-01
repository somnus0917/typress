import { MASKED_SECRET, cleanupActiveView } from '../state.js';
import { esc, toast, formatDate } from '../utils.js';
import { apiFetch } from '../api.js';
import { renderShell } from '../shell.js';

export async function renderSettingsView() {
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
