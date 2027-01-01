export const MASKED_SECRET = '••••••••';

export const state = {
  user: null,
  csrfToken: null,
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

export const appEl = document.getElementById('app');
export const toastEl = document.getElementById('toast-container');

export const hooks = {
  onRoute: null,
  onLogin: null,
};

const PREVIEW_CUSTOM_CSS_ID = 'typress-preview-custom-css';

export function removePreviewCustomCss() {
  document.getElementById(PREVIEW_CUSTOM_CSS_ID)?.remove();
}

export function updatePreviewCustomCss(css) {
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

export function cleanupActiveView() {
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

export function navigate(hash) {
  if (window.location.hash === hash) {
    if (state.dirty && !window.confirm('当前有未保存的更改，确定要离开吗？')) {
      return;
    }
    state.dirty = false;
    state.lastHash = hash;
    hooks.onRoute?.();
  } else {
    window.location.hash = hash;
  }
}
