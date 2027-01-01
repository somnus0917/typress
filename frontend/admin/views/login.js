import { state, appEl, hooks, cleanupActiveView, navigate } from '../state.js';
import { esc, toast } from '../utils.js';
import { apiFetch } from '../api.js';

export function renderLogin(errorMsg = '', initialUsername = '') {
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
      state.csrfToken = data?.csrf_token || null;
      toast('登录成功', 'success');
      if (!window.location.hash || window.location.hash === '#/login') {
        navigate('#/posts');
      } else {
        state.lastHash = window.location.hash || '#/posts';
        hooks.onRoute?.();
      }
    } catch (err) {
      renderLogin(err.message || '用户名或密码错误', username);
    }
  });
}
