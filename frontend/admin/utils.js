import { toastEl } from './state.js';
export { updatePreviewCustomCss, removePreviewCustomCss } from './state.js';

export function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function toast(message, kind = 'info', duration = 3200) {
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

export function slugify(input) {
  return String(input || '')
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 80);
}

export function formatDate(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return String(iso).slice(0, 16).replace('T', ' ');
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function toLocalDatetimeInput(iso) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fromLocalDatetimeInput(val) {
  if (!val || !String(val).trim()) return null;
  const d = new Date(String(val).trim());
  if (Number.isNaN(d.getTime())) return null;
  return d.toISOString();
}

export function getPublicUrl(slug, kind) {
  const encoded = encodeURIComponent(slug || '');
  return kind === 'page' ? `/${encoded}` : `/posts/${encoded}`;
}

export function isScheduledPost(p) {
  if (!p || p.status !== 'published' || !p.published_at) return false;
  const t = new Date(p.published_at).getTime();
  return !Number.isNaN(t) && t > Date.now();
}

export async function copyTextToClipboard(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {}
  }
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.setAttribute('readonly', '');
  ta.style.position = 'fixed';
  ta.style.top = '-9999px';
  ta.style.left = '-9999px';
  ta.style.opacity = '0';
  document.body.appendChild(ta);
  ta.focus();
  ta.select();
  let ok = false;
  try {
    ok = document.execCommand('copy');
  } catch {}
  document.body.removeChild(ta);
  return ok;
}

export function toggleTheme() {
  const cur = document.documentElement.getAttribute('data-theme') === 'dark' ? 'dark' : 'light';
  const next = cur === 'dark' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', next);
  try {
    localStorage.setItem('typress-theme', next);
  } catch {}
}
