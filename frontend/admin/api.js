import { state, hooks } from './state.js';

const CSRF_HEADER = { 'X-Requested-With': 'typress' };
const CSRF_TOKEN_HEADER = 'X-CSRF-Token';

export async function apiFetch(url, options = {}) {
  const method = (options.method || 'GET').toUpperCase();
  const headers = new Headers(options.headers || {});
  if (method !== 'GET' && method !== 'HEAD' && method !== 'OPTIONS') {
    headers.set('X-Requested-With', CSRF_HEADER['X-Requested-With']);
    if (state.csrfToken) {
      headers.set(CSRF_TOKEN_HEADER, state.csrfToken);
    }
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
    state.csrfToken = null;
    hooks.onLogin?.('登录状态已过期，请重新登录');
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

export async function uploadImageFile(file) {
  const form = new FormData();
  form.append('file', file, file.name || 'image.png');
  const data = await apiFetch('/api/admin/upload-image', {
    method: 'POST',
    body: form,
  });
  return data;
}

export function extractImageFilesFromDataTransfer(dt) {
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
