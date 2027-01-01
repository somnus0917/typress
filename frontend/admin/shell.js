import { state, appEl, hooks } from './state.js';
import { esc, toggleTheme } from './utils.js';
import { apiFetch } from './api.js';

export function renderShell(activeKey, bodyHtml, { fullscreen = false } = {}) {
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
    state.csrfToken = null;
    hooks.onLogin?.();
  });

  return document.getElementById('admin-view');
}
