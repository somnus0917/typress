import { state, hooks } from './state.js';
import { apiFetch } from './api.js';
import { renderLogin } from './views/login.js';
import { renderPostsView } from './views/posts.js';
import { renderEditorView } from './views/editor.js';
import { renderTemplateView } from './views/template.js';
import { renderSettingsView } from './views/settings.js';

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

hooks.onRoute = handleRoute;
hooks.onLogin = renderLogin;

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
      state.csrfToken = me.csrf_token || null;
      await handleRoute();
      return;
    }
  } catch {}
  renderLogin();
}

bootstrap();
