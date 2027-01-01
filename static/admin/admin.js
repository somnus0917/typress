var Ee="\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022",a={user:null,csrfToken:null,route:"posts",editingPostId:null,postsQuery:{status:"",kind:"",tag:"",q:"",page:1,per_page:20},editorInstance:null,previewTimer:null,draftSaveTimer:null,recompileTimer:null,dirty:!1,lastHash:window.location.hash||"#/posts",keydownCleanup:null,shellCleanup:null},Ce=document.getElementById("app"),it=document.getElementById("toast-container"),ae={onRoute:null,onLogin:null},Oe="typress-preview-custom-css";function at(){document.getElementById(Oe)?.remove()}function Fe(t){let e=document.getElementById(Oe);e||(e=document.createElement("style"),e.id=Oe,document.head.appendChild(e)),e.textContent!==t&&(e.textContent=t)}function ne(){a.previewTimer&&(window.clearTimeout(a.previewTimer),a.previewTimer=null),a.draftSaveTimer&&(window.clearTimeout(a.draftSaveTimer),a.draftSaveTimer=null),a.recompileTimer&&(window.clearTimeout(a.recompileTimer),a.recompileTimer=null),a.keydownCleanup&&(a.keydownCleanup(),a.keydownCleanup=null),a.editorInstance&&typeof a.editorInstance.destroy=="function"&&a.editorInstance.destroy(),a.editorInstance=null,a.dirty=!1,at()}function ke(t){if(window.location.hash===t){if(a.dirty&&!window.confirm("\u5F53\u524D\u6709\u672A\u4FDD\u5B58\u7684\u66F4\u6539\uFF0C\u786E\u5B9A\u8981\u79BB\u5F00\u5417\uFF1F"))return;a.dirty=!1,a.lastHash=t,ae.onRoute?.()}else window.location.hash=t}var ft={"X-Requested-With":"typress"},vt="X-CSRF-Token";async function A(t,e={}){let r=(e.method||"GET").toUpperCase(),s=new Headers(e.headers||{});r!=="GET"&&r!=="HEAD"&&r!=="OPTIONS"&&(s.set("X-Requested-With",ft["X-Requested-With"]),a.csrfToken&&s.set(vt,a.csrfToken)),e.json!==void 0&&s.set("Content-Type","application/json");let b=await fetch(t,{credentials:"same-origin",method:r,headers:s,body:e.json!==void 0?JSON.stringify(e.json):e.body});if(b.status===401&&!t.includes("/api/auth/"))throw a.user=null,a.csrfToken=null,ae.onLogin?.("\u767B\u5F55\u72B6\u6001\u5DF2\u8FC7\u671F\uFF0C\u8BF7\u91CD\u65B0\u767B\u5F55"),new Error("Unauthorized");if(e.responseType==="blob"){if(!b.ok){let p=`\u8BF7\u6C42\u5931\u8D25 (${b.status})`;try{let L=await b.json();L&&(L.error||L.message)&&(p=L.error||L.message)}catch{}throw new Error(p)}return b.blob()}let l=null,u=await b.text();if(u)try{l=JSON.parse(u)}catch{l={raw:u}}if(!b.ok){let p=new Error(l&&(l.error||l.message)||`\u8BF7\u6C42\u5931\u8D25 (${b.status})`);throw p.status=b.status,p.data=l,p}return l}async function nt(t){let e=new FormData;return e.append("file",t,t.name||"image.png"),await A("/api/admin/upload-image",{method:"POST",body:e})}function Ve(t){if(!t)return[];let e=[];if(t.files&&t.files.length)for(let r of t.files)r.type&&r.type.startsWith("image/")&&e.push(r);if(!e.length&&t.items&&t.items.length){for(let r of t.items)if(r.kind==="file"&&r.type&&r.type.startsWith("image/")){let s=r.getAsFile();s&&e.push(s)}}return e}function i(t){return String(t??"").replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;").replace(/"/g,"&quot;").replace(/'/g,"&#39;")}function E(t,e="info",r=3200){let s=document.createElement("div"),b=e==="error"?" is-error":e==="success"?" is-success":e==="warning"?" is-warning":"";s.className=`toast${b}`,s.textContent=t,it.appendChild(s),window.setTimeout(()=>{s.remove()},r)}function Me(t){return String(t||"").trim().toLowerCase().replace(/[^a-z0-9]+/g,"-").replace(/^-+|-+$/g,"").slice(0,80)}function J(t){if(!t)return"\u2014";let e=new Date(t);if(Number.isNaN(e.getTime()))return String(t).slice(0,16).replace("T"," ");let r=s=>String(s).padStart(2,"0");return`${e.getFullYear()}-${r(e.getMonth()+1)}-${r(e.getDate())} ${r(e.getHours())}:${r(e.getMinutes())}`}function Te(t){if(!t)return"";let e=new Date(t);if(Number.isNaN(e.getTime()))return"";let r=s=>String(s).padStart(2,"0");return`${e.getFullYear()}-${r(e.getMonth()+1)}-${r(e.getDate())}T${r(e.getHours())}:${r(e.getMinutes())}`}function ot(t){if(!t||!String(t).trim())return null;let e=new Date(String(t).trim());return Number.isNaN(e.getTime())?null:e.toISOString()}function Se(t,e){let r=encodeURIComponent(t||"");return e==="page"?`/${r}`:`/posts/${r}`}function rt(t){if(!t||t.status!=="published"||!t.published_at)return!1;let e=new Date(t.published_at).getTime();return!Number.isNaN(e)&&e>Date.now()}async function Ae(t){if(navigator.clipboard&&typeof navigator.clipboard.writeText=="function")try{return await navigator.clipboard.writeText(t),!0}catch{}let e=document.createElement("textarea");e.value=t,e.setAttribute("readonly",""),e.style.position="fixed",e.style.top="-9999px",e.style.left="-9999px",e.style.opacity="0",document.body.appendChild(e),e.focus(),e.select();let r=!1;try{r=document.execCommand("copy")}catch{}return document.body.removeChild(e),r}function Je(){let e=(document.documentElement.getAttribute("data-theme")==="dark"?"dark":"light")==="dark"?"light":"dark";document.documentElement.setAttribute("data-theme",e);try{localStorage.setItem("typress-theme",e)}catch{}}function Le(t="",e=""){ne(),a.shellCleanup&&(a.shellCleanup(),a.shellCleanup=null),document.body.classList.remove("admin-drawer-open"),Ce.innerHTML=`
    <div class="login-shell">
      <div class="login-card">
        <div class="login-brand">
          <span class="site-brand-mark" aria-hidden="true">T</span>
          <h1 class="login-title">TyPress \u7BA1\u7406\u540E\u53F0</h1>
        </div>
        <p class="login-subtitle">\u4F7F\u7528\u7BA1\u7406\u5458\u8D26\u53F7\u767B\u5F55\u4EE5\u7BA1\u7406 Typst \u6587\u7AE0\u4E0E\u6A21\u677F\u3002</p>
        <form class="login-form" id="login-form">
          ${t?`<div class="login-error">${i(t)}</div>`:""}
          <div class="field">
            <label for="login-username">\u7528\u6237\u540D</label>
            <input class="input" id="login-username" name="username" type="text" autocomplete="username" placeholder="admin" value="${i(e)}" required>
          </div>
          <div class="field">
            <label for="login-password">\u5BC6\u7801</label>
            <input class="input" id="login-password" name="password" type="password" autocomplete="current-password" required>
          </div>
          <button class="btn btn-primary" type="submit" id="login-submit">\u767B\u5F55</button>
          <a class="btn btn-ghost btn-sm" href="/">\u2190 \u8FD4\u56DE\u535A\u5BA2\u9996\u9875</a>
        </form>
      </div>
    </div>
  `;let r=document.getElementById("login-username"),s=document.getElementById("login-password");r&&!r.value.trim()?r.focus():s&&s.focus();let b=document.getElementById("login-form"),l=document.getElementById("login-submit");b.addEventListener("submit",async u=>{u.preventDefault(),l.disabled=!0,l.textContent="\u767B\u5F55\u4E2D\u2026";let p=r.value.trim(),L=s.value;try{let d=await A("/api/auth/login",{method:"POST",json:{username:p,password:L}});a.user={username:d?.username||p},a.csrfToken=d?.csrf_token||null,E("\u767B\u5F55\u6210\u529F","success"),!window.location.hash||window.location.hash==="#/login"?ke("#/posts"):(a.lastHash=window.location.hash||"#/posts",ae.onRoute?.())}catch(d){Le(d.message||"\u7528\u6237\u540D\u6216\u5BC6\u7801\u9519\u8BEF",p)}})}function le(t,e,{fullscreen:r=!1}={}){a.shellCleanup&&(a.shellCleanup(),a.shellCleanup=null),document.body.classList.remove("admin-drawer-open");let b={posts:"\u6587\u7AE0\u7BA1\u7406",new:"\u65B0\u5EFA\u6587\u7AE0",template:"\u5168\u5C40\u6A21\u677F",settings:"\u7AD9\u70B9\u8BBE\u7F6E"}[t]||"\u7BA1\u7406\u540E\u53F0";Ce.innerHTML=`
    <div class="admin-shell">
      <div class="admin-drawer-backdrop" id="admin-drawer-backdrop" aria-hidden="true"></div>
      <aside class="admin-sidebar" id="admin-sidebar" aria-label="\u4FA7\u8FB9\u5BFC\u822A">
        <div class="sidebar-brand-row">
          <a class="sidebar-brand" href="#/posts">
            <span class="site-brand-mark" aria-hidden="true">T</span>
            <span>TyPress</span>
          </a>
          <button type="button" class="admin-mobile-menu-btn" id="btn-admin-menu-close" aria-label="\u5173\u95ED\u83DC\u5355">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="18" y1="6" x2="6" y2="18"></line><line x1="6" y1="6" x2="18" y2="18"></line></svg>
          </button>
        </div>
        <nav class="sidebar-nav" aria-label="\u540E\u53F0\u5BFC\u822A">
          <a class="sidebar-link${t==="posts"?" is-active":""}" href="#/posts">\u6587\u7AE0\u7BA1\u7406</a>
          <a class="sidebar-link${t==="new"?" is-active":""}" href="#/posts/new">\u65B0\u5EFA\u6587\u7AE0</a>
          <a class="sidebar-link${t==="template"?" is-active":""}" href="#/template">\u5168\u5C40\u6A21\u677F</a>
          <a class="sidebar-link${t==="settings"?" is-active":""}" href="#/settings">\u7AD9\u70B9\u8BBE\u7F6E</a>
          <a class="sidebar-link" href="/" target="_blank" rel="noopener">\u67E5\u770B\u524D\u53F0 \u2197</a>
        </nav>
        <div class="sidebar-footer">
          <div class="sidebar-user">\u7BA1\u7406\u5458\uFF1A${i(a.user?.username||"admin")}</div>
          <div class="sidebar-footer-actions">
            <button type="button" class="btn btn-sm btn-ghost" id="btn-admin-theme">\u5207\u6362\u4E3B\u9898</button>
            <button type="button" class="btn btn-sm btn-ghost" id="btn-logout">\u9000\u51FA</button>
          </div>
        </div>
      </aside>
      <main class="admin-main">
        <header class="admin-mobile-topbar">
          <button type="button" class="admin-mobile-menu-btn" id="btn-admin-menu-toggle" aria-label="\u6253\u5F00\u83DC\u5355" aria-expanded="false" aria-controls="admin-sidebar">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="3" y1="6" x2="21" y2="6"></line><line x1="3" y1="12" x2="21" y2="12"></line><line x1="3" y1="18" x2="21" y2="18"></line></svg>
          </button>
          <a class="admin-mobile-brand" href="#/posts">
            <span class="site-brand-mark" aria-hidden="true">T</span>
            <span class="admin-mobile-title">${i(b)}</span>
          </a>
          <button type="button" class="admin-mobile-menu-btn" id="btn-admin-theme-mobile" aria-label="\u5207\u6362\u4E3B\u9898" title="\u5207\u6362\u4E3B\u9898">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"></circle><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"></path></svg>
          </button>
        </header>
        <div class="admin-content${r?" is-fullscreen":""}" id="admin-view">
          ${e}
        </div>
      </main>
    </div>
  `;let l=document.getElementById("btn-admin-menu-toggle"),u=document.getElementById("btn-admin-menu-close"),p=document.getElementById("admin-drawer-backdrop"),L=document.getElementById("admin-sidebar"),d=m=>{document.body.classList.toggle("admin-drawer-open",m),l?.setAttribute("aria-expanded",m?"true":"false"),p?.setAttribute("aria-hidden",m?"false":"true")};l?.addEventListener("click",()=>{d(!document.body.classList.contains("admin-drawer-open"))}),u?.addEventListener("click",()=>d(!1)),p?.addEventListener("click",()=>d(!1)),L?.querySelectorAll(".sidebar-link").forEach(m=>{m.addEventListener("click",()=>d(!1))});let h=m=>{m.key==="Escape"&&document.body.classList.contains("admin-drawer-open")&&d(!1)},x=window.matchMedia("(min-width: 901px)"),k=m=>{m.matches&&d(!1)};return window.addEventListener("keydown",h),typeof x.addEventListener=="function"?x.addEventListener("change",k):typeof x.addListener=="function"&&x.addListener(k),a.shellCleanup=()=>{window.removeEventListener("keydown",h),typeof x.removeEventListener=="function"?x.removeEventListener("change",k):typeof x.removeListener=="function"&&x.removeListener(k),document.body.classList.remove("admin-drawer-open")},document.getElementById("btn-admin-theme")?.addEventListener("click",Je),document.getElementById("btn-admin-theme-mobile")?.addEventListener("click",Je),document.getElementById("btn-logout")?.addEventListener("click",async()=>{if(!(a.dirty&&!window.confirm("\u5F53\u524D\u6709\u672A\u4FDD\u5B58\u7684\u66F4\u6539\uFF0C\u786E\u5B9A\u8981\u79BB\u5F00\u5417\uFF1F"))){d(!1);try{await A("/api/auth/logout",{method:"POST"})}catch{}a.user=null,a.csrfToken=null,ae.onLogin?.()}}),document.getElementById("admin-view")}async function lt(){ne();let t=a.postsQuery,e=le("posts",`
    <div class="view-header">
      <div>
        <h1 class="view-title">\u6587\u7AE0\u7BA1\u7406</h1>
        <p class="view-subtitle">\u521B\u5EFA\u3001\u7F16\u8F91\u3001\u7B5B\u9009\u4E0E\u53D1\u5E03\u4F60\u7684 Typst \u535A\u5BA2\u6587\u7AE0\u4E0E\u72EC\u7ACB\u9875\u9762\u3002</p>
      </div>
      <div class="view-header-actions">
        <button type="button" class="btn" id="btn-open-import">\u5BFC\u5165\u5907\u4EFD</button>
        <a class="btn" href="/api/admin/export" download>\u5BFC\u51FA\u5907\u4EFD</a>
        <a class="btn btn-primary" href="#/posts/new">+ \u65B0\u5EFA\u6587\u7AE0</a>
      </div>
    </div>
    <div class="panel">
      <div class="filter-bar">
        <select class="select" id="filter-kind" aria-label="\u6309\u7C7B\u578B\u7B5B\u9009">
          <option value=""${t.kind===""?" selected":""}>\u5168\u90E8\u7C7B\u578B</option>
          <option value="post"${t.kind==="post"?" selected":""}>\u6587\u7AE0</option>
          <option value="page"${t.kind==="page"?" selected":""}>\u72EC\u7ACB\u9875\u9762</option>
        </select>
        <select class="select" id="filter-status" aria-label="\u6309\u72B6\u6001\u7B5B\u9009">
          <option value=""${t.status===""?" selected":""}>\u5168\u90E8\u72B6\u6001</option>
          <option value="published"${t.status==="published"?" selected":""}>\u5DF2\u53D1\u5E03</option>
          <option value="draft"${t.status==="draft"?" selected":""}>\u8349\u7A3F</option>
        </select>
        <input class="input" id="filter-tag" type="text" placeholder="\u6807\u7B7E slug \u7B5B\u9009\u2026" value="${i(t.tag)}" style="max-width: 170px;">
        <input class="input input-search" id="filter-q" type="search" placeholder="\u641C\u7D22\u6807\u9898 / \u6458\u8981 / slug\u2026" value="${i(t.q)}">
        <button class="btn" type="button" id="filter-apply">\u7B5B\u9009</button>
      </div>
      <div class="data-table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>\u6807\u9898 / Slug</th>
              <th>\u72B6\u6001</th>
              <th>\u6807\u7B7E</th>
              <th>\u66F4\u65B0\u65F6\u95F4</th>
              <th style="text-align:right;">\u64CD\u4F5C</th>
            </tr>
          </thead>
          <tbody id="posts-tbody">
            <tr><td colspan="5" class="empty-row">\u52A0\u8F7D\u4E2D\u2026</td></tr>
          </tbody>
        </table>
      </div>
      <div class="posts-cards" id="posts-cards">
        <div class="empty-row">\u52A0\u8F7D\u4E2D\u2026</div>
      </div>
      <div class="table-footer" id="posts-pagination"></div>
    </div>

    <dialog id="import-backup-dialog" class="admin-modal" aria-label="\u5BFC\u5165 JSON \u5907\u4EFD">
      <div class="admin-modal-box">
        <div class="admin-modal-header">
          <h2 class="admin-modal-title">\u5BFC\u5165 JSON \u5907\u4EFD</h2>
          <button type="button" class="btn btn-sm btn-ghost" id="btn-close-import">\u5173\u95ED</button>
        </div>
        <div class="admin-modal-body">
          <p class="field-hint" style="margin:0 0 12px;">\u9009\u62E9\u901A\u8FC7\u300C\u5BFC\u51FA\u5907\u4EFD\u300D\u751F\u6210\u7684 JSON \u6587\u4EF6\uFF08<code>format_version: 1</code>\uFF09\u3002\u9ED8\u8BA4\u4EC5\u6062\u590D\u6587\u7AE0\u5E76\u8DF3\u8FC7\u5DF2\u5B58\u5728\u7684 slug\uFF0C\u56FE\u5E8A\u5BC6\u94A5\u4F1A\u81EA\u52A8\u4FDD\u7559\u3002</p>
          <div class="field">
            <label for="import-file-input">\u5907\u4EFD\u6587\u4EF6 (.json)</label>
            <input class="input" id="import-file-input" type="file" accept=".json,application/json">
          </div>
          <div id="import-summary-slot"></div>
          <div class="import-options-grid">
            <div class="field">
              <label for="import-mode">\u51B2\u7A81\u5904\u7406\u7B56\u7565</label>
              <select class="select" id="import-mode">
                <option value="skip_existing" selected>\u8DF3\u8FC7\u5DF2\u5B58\u5728 slug\uFF08\u5B89\u5168\uFF09</option>
                <option value="overwrite">\u8986\u76D6\u5DF2\u5B58\u5728 slug\uFF08\u81EA\u52A8\u4FDD\u5B58\u65E7\u7248\u672C\u5FEB\u7167\uFF09</option>
              </select>
            </div>
            <label class="checkbox-label">
              <input type="checkbox" id="import-templates">
              \u540C\u65F6\u5BFC\u5165\u5E76\u6821\u9A8C\u5168\u5C40\u6A21\u677F\uFF08\u4F1A\u751F\u6210\u65B0\u7684\u9012\u589E\u7248\u672C\uFF09
            </label>
            <label class="checkbox-label">
              <input type="checkbox" id="import-settings">
              \u540C\u65F6\u5BFC\u5165\u7AD9\u70B9\u8BBE\u7F6E\uFF08\u4FDD\u7559\u73B0\u6709\u56FE\u5E8A\u5BC6\u94A5\uFF09
            </label>
          </div>
        </div>
        <div class="admin-modal-footer">
          <span class="field-hint" id="import-error-slot" style="color:var(--admin-danger);"></span>
          <div style="display:flex;gap:8px;">
            <button type="button" class="btn btn-sm" id="btn-cancel-import">\u53D6\u6D88</button>
            <button type="button" class="btn btn-primary btn-sm" id="btn-submit-import" disabled>\u5F00\u59CB\u5BFC\u5165</button>
          </div>
        </div>
      </div>
    </dialog>
  `),r=e.querySelector("#posts-tbody"),s=e.querySelector("#posts-cards"),b=e.querySelector("#posts-pagination");async function l(){r.innerHTML='<tr><td colspan="5" class="empty-row">\u52A0\u8F7D\u4E2D\u2026</td></tr>',s&&(s.innerHTML='<div class="empty-row">\u52A0\u8F7D\u4E2D\u2026</div>');let f=new URLSearchParams;t.kind&&f.set("kind",t.kind),t.status&&f.set("status",t.status),t.tag&&f.set("tag",t.tag),t.q&&f.set("q",t.q),f.set("page",String(t.page)),f.set("per_page",String(t.per_page));try{let S=await A(`/api/admin/posts?${f.toString()}`),q=S.items||S.posts||(Array.isArray(S)?S:[]),B=S.total??q.length,K=S.page??t.page,H=S.per_page??t.per_page,j=S.total_pages??Math.max(1,Math.ceil(B/H));if(!q.length)r.innerHTML='<tr><td colspan="5" class="empty-row">\u6CA1\u6709\u7B26\u5408\u6761\u4EF6\u7684\u6587\u7AE0\u3002</td></tr>',s&&(s.innerHTML='<div class="empty-row">\u6CA1\u6709\u7B26\u5408\u6761\u4EF6\u7684\u6587\u7AE0\u3002</div>');else{let Y=q.map($=>{let N=Array.isArray($.tags)?$.tags.map(ue=>typeof ue=="string"?ue:ue.name).join(", "):"",z=$.kind==="page",G=!!$.pinned,P=rt($),D=P?"status-scheduled":$.status==="published"?"status-published":"status-draft",O=P?"\u5B9A\u65F6\u53D1\u5E03":$.status==="published"?"\u5DF2\u53D1\u5E03":"\u8349\u7A3F",Z=Se($.slug,$.kind),oe=z?`/${$.slug}`:`/posts/${$.slug}`,ee=J($.updated_at||$.published_at||$.created_at);return{p:$,tags:N,isPage:z,isPinned:G,scheduled:P,statusClass:D,statusLabel:O,publicUrl:Z,slugPath:oe,updatedAtText:ee}});r.innerHTML=Y.map(({p:$,tags:N,isPage:z,isPinned:G,scheduled:P,statusClass:D,statusLabel:O,publicUrl:Z,slugPath:oe,updatedAtText:ee})=>`
            <tr>
              <td>
                <div class="post-row-title-line">
                  <span class="post-row-title" data-edit="${i($.id)}">${i($.title)}</span>
                  ${z?'<span class="mini-badge mini-badge-page">\u9875\u9762</span>':""}
                  ${G?'<span class="mini-badge mini-badge-pin">\u7F6E\u9876</span>':""}
                </div>
                <div class="post-row-slug">${i(oe)}</div>
              </td>
              <td>
                <span class="status-badge ${D}">${O}</span>
                ${P?`<div class="status-subtext">${i(J($.published_at))}</div>`:""}
              </td>
              <td>${N?i(N):'<span style="color:var(--admin-text-muted)">\u2014</span>'}</td>
              <td style="font-variant-numeric:tabular-nums;">${i(ee)}</td>
              <td>
                <div class="row-actions">
                  <button class="btn btn-sm" type="button" data-edit="${i($.id)}">\u7F16\u8F91</button>
                  ${$.status==="published"&&!P?`<a class="btn btn-sm btn-ghost" href="${Z}" target="_blank" rel="noopener">\u9884\u89C8</a>`:""}
                  <button class="btn btn-sm btn-danger" type="button" data-delete="${i($.id)}" data-title="${i($.title)}">\u5220\u9664</button>
                </div>
              </td>
            </tr>
          `).join(""),s&&(s.innerHTML=Y.map(({p:$,tags:N,isPage:z,isPinned:G,scheduled:P,statusClass:D,statusLabel:O,publicUrl:Z,slugPath:oe,updatedAtText:ee})=>`
            <article class="post-mobile-card">
              <div class="post-mobile-card-head">
                <button type="button" class="post-mobile-card-title" data-edit="${i($.id)}">${i($.title)}</button>
                <span class="status-badge ${D}">${O}</span>
              </div>
              <div class="post-mobile-card-slug">${i(oe)}</div>
              ${z||G?`
                <div class="post-mobile-card-badges">
                  ${z?'<span class="mini-badge mini-badge-page">\u9875\u9762</span>':""}
                  ${G?'<span class="mini-badge mini-badge-pin">\u7F6E\u9876</span>':""}
                </div>
              `:""}
              <div class="post-mobile-card-meta">
                <span>${i(P?`\u5B9A\u65F6\uFF1A${J($.published_at)}`:ee)}</span>
                ${N?`<span>\u6807\u7B7E\uFF1A${i(N)}</span>`:""}
              </div>
              <div class="post-mobile-card-actions">
                <button class="btn btn-sm" type="button" data-edit="${i($.id)}">\u7F16\u8F91</button>
                ${$.status==="published"&&!P?`<a class="btn btn-sm btn-ghost" href="${Z}" target="_blank" rel="noopener">\u9884\u89C8</a>`:""}
                <button class="btn btn-sm btn-danger" type="button" data-delete="${i($.id)}" data-title="${i($.title)}">\u5220\u9664</button>
              </div>
            </article>
          `).join("")),[r,s].filter(Boolean).forEach($=>{$.querySelectorAll("[data-edit]").forEach(N=>{N.addEventListener("click",()=>ke(`#/posts/${N.getAttribute("data-edit")}`))}),$.querySelectorAll("[data-delete]").forEach(N=>{N.addEventListener("click",async()=>{let z=N.getAttribute("data-delete"),G=N.getAttribute("data-title");if(window.confirm(`\u786E\u5B9A\u8981\u5220\u9664\u300A${G}\u300B\u5417\uFF1F\u6B64\u64CD\u4F5C\u4E0D\u53EF\u6062\u590D\u3002`))try{await A(`/api/admin/posts/${encodeURIComponent(z)}`,{method:"DELETE"}),E("\u5185\u5BB9\u5DF2\u5220\u9664","success"),l()}catch(P){E(`\u5220\u9664\u5931\u8D25\uFF1A${P.message}`,"error")}})})})}b.innerHTML=`
        <span>\u5171 ${i(B)} \u7BC7 \xB7 \u7B2C ${i(K)} / ${i(j)} \u9875</span>
        <div style="display:flex;gap:8px;">
          <button class="btn btn-sm" type="button" id="pg-prev"${K<=1?" disabled":""}>\u2190 \u4E0A\u4E00\u9875</button>
          <button class="btn btn-sm" type="button" id="pg-next"${K>=j?" disabled":""}>\u4E0B\u4E00\u9875 \u2192</button>
        </div>
      `,b.querySelector("#pg-prev")?.addEventListener("click",()=>{t.page=Math.max(1,K-1),l()}),b.querySelector("#pg-next")?.addEventListener("click",()=>{t.page=Math.min(j,K+1),l()})}catch(S){S.message!=="Unauthorized"&&(r.innerHTML=`<tr><td colspan="5" class="empty-row" style="color:var(--admin-danger);">\u52A0\u8F7D\u5931\u8D25\uFF1A${i(S.message)}</td></tr>`,s&&(s.innerHTML=`<div class="empty-row" style="color:var(--admin-danger);">\u52A0\u8F7D\u5931\u8D25\uFF1A${i(S.message)}</div>`))}}let u=()=>{t.kind=e.querySelector("#filter-kind").value,t.status=e.querySelector("#filter-status").value,t.tag=e.querySelector("#filter-tag").value.trim(),t.q=e.querySelector("#filter-q").value.trim(),t.page=1,l()};e.querySelector("#filter-kind").addEventListener("change",u),e.querySelector("#filter-status").addEventListener("change",u),e.querySelector("#filter-apply").addEventListener("click",u),e.querySelector("#filter-q").addEventListener("keydown",f=>{f.key==="Enter"&&u()}),e.querySelector("#filter-tag").addEventListener("keydown",f=>{f.key==="Enter"&&u()});let p=e.querySelector("#import-backup-dialog"),L=e.querySelector("#import-file-input"),d=e.querySelector("#import-summary-slot"),h=e.querySelector("#import-error-slot"),x=e.querySelector("#import-mode"),k=e.querySelector("#import-templates"),m=e.querySelector("#import-settings"),M=e.querySelector("#btn-submit-import"),g=null,_=()=>{g=null,L&&(L.value=""),d&&(d.innerHTML=""),h&&(h.textContent=""),x&&(x.value="skip_existing"),k&&(k.checked=!1),m&&(m.checked=!1),M&&(M.disabled=!0,M.textContent="\u5F00\u59CB\u5BFC\u5165")};e.querySelector("#btn-open-import")?.addEventListener("click",()=>{_(),p&&typeof p.showModal=="function"&&!p.open&&p.showModal()}),e.querySelector("#btn-close-import")?.addEventListener("click",()=>p?.close()),e.querySelector("#btn-cancel-import")?.addEventListener("click",()=>p?.close()),p?.addEventListener("click",f=>{f.target===p&&p.close()}),L?.addEventListener("change",async()=>{g=null,d&&(d.innerHTML=""),h&&(h.textContent=""),M&&(M.disabled=!0);let f=L.files&&L.files[0];if(f)try{let S=await f.text(),q=JSON.parse(S);if(!q||typeof q!="object"||q.format_version!==1)throw new Error("\u4EC5\u652F\u6301 format_version: 1 \u7684 TyPress \u5907\u4EFD\u6587\u4EF6");let B=Array.isArray(q.posts)?q.posts.length:0,K=Array.isArray(q.templates)?q.templates.length:0;g=q,d&&(d.innerHTML=`
          <div class="import-summary-card">
            <div><strong>\u5BFC\u51FA\u65F6\u95F4\uFF1A</strong>${i(q.exported_at?J(q.exported_at):"\u672A\u77E5")}</div>
            <div><strong>\u5305\u542B\u6587\u7AE0/\u9875\u9762\uFF1A</strong>${i(B)} \u7BC7</div>
            <div><strong>\u5305\u542B\u6A21\u677F\u7248\u672C\uFF1A</strong>${i(K)} \u4E2A</div>
            <div><strong>\u5305\u542B\u7AD9\u70B9\u8BBE\u7F6E\uFF1A</strong>${q.settings?"\u662F":"\u5426"}</div>
          </div>
        `),M&&(M.disabled=!1)}catch(S){h&&(h.textContent=`\u6587\u4EF6\u89E3\u6790\u5931\u8D25\uFF1A${S.message}`)}}),M?.addEventListener("click",async()=>{if(g){M.disabled=!0,M.textContent="\u5BFC\u5165\u4E2D\u2026",h&&(h.textContent="");try{let f=await A("/api/admin/import",{method:"POST",json:{mode:x?.value||"skip_existing",import_templates:!!k?.checked,import_settings:!!m?.checked,backup:g}}),S=Array.isArray(f?.warnings)?f.warnings:[],q=`\u5BFC\u5165\u5B8C\u6210\uFF1A\u65B0\u589E ${f?.created_posts??0}\uFF0C\u8986\u76D6 ${f?.updated_posts??0}\uFF0C\u8DF3\u8FC7 ${f?.skipped_posts??0}${S.length?`\uFF08${S.length} \u6761\u63D0\u793A\uFF09`:""}`;E(q,S.length?"warning":"success",S.length?6e3:3500),p?.open&&p.close(),await l()}catch(f){h&&(h.textContent=`\u5BFC\u5165\u5931\u8D25\uFF1A${f.message}`),E(`\u5BFC\u5165\u5931\u8D25\uFF1A${f.message}`,"error"),M.disabled=!1,M.textContent="\u5F00\u59CB\u5BFC\u5165"}}}),await l()}var qe=null,Ke=!1;async function bt(){if(Ke)return null;if(qe)return qe;qe=(async()=>{let t=new URL(import.meta.url).searchParams.get("v"),e="/static/admin/vendor/cm6-typst.js",r=await(t?import(`${e}?v=${encodeURIComponent(t)}`):import(e));return{cmState:r.cmState,cmView:r.cmView,cmCommands:r.cmCommands,bracketMatching:r.bracketMatching,typstLanguageExtension:r.typstLanguageExtension}})();try{return await qe}catch{return Ke=!0,qe=null,null}}function yt(t,e,r){let s=async b=>{if(b.length)for(let l of b){r?.(`\u6B63\u5728\u4E0A\u4F20 ${l.name||"\u56FE\u7247"}\u2026`);try{let u=await nt(l),p=u.snippet||`#pic("${u.url}", alt: "${l.name||"image"}")`;e.insertAtCursor(p+`
`),E("\u56FE\u7247\u5DF2\u4E0A\u4F20\u5E76\u63D2\u5165","success")}catch(u){E(`\u56FE\u7247\u4E0A\u4F20\u5931\u8D25\uFF1A${u.message}`,"error")}finally{r?.("")}}};return t.addEventListener("paste",b=>{let l=Ve(b.clipboardData);l.length&&(b.preventDefault(),s(l))}),t.addEventListener("dragover",b=>{b.dataTransfer&&Array.from(b.dataTransfer.types||[]).includes("Files")&&(b.preventDefault(),t.classList.add("is-drop-target"))}),t.addEventListener("dragleave",b=>{b.target===t&&t.classList.remove("is-drop-target")}),t.addEventListener("drop",b=>{t.classList.remove("is-drop-target");let l=Ve(b.dataTransfer);l.length&&(b.preventDefault(),s(l))}),s}function gt(t,{value:e,placeholder:r,onChange:s,onSave:b}){let l=document.createElement("textarea");l.className="textarea textarea-mono",l.value=e||"",l.spellcheck=!1,r&&(l.placeholder=r),t.innerHTML="",t.appendChild(l);let u=!1;return l.addEventListener("compositionstart",()=>{u=!0}),l.addEventListener("compositionend",()=>{u=!1}),l.addEventListener("input",()=>{s?.(l.value)}),l.addEventListener("keydown",p=>{if((p.ctrlKey||p.metaKey)&&p.key.toLowerCase()==="s"){p.preventDefault(),p.stopPropagation(),b?.();return}if(p.key==="Tab"){p.preventDefault();let L=l.selectionStart,d=l.selectionEnd,h=l.value;if(p.shiftKey){let x=h.lastIndexOf(`
`,L-1)+1;h.slice(x,x+2)==="  "&&(l.value=h.slice(0,x)+h.slice(x+2),l.selectionStart=Math.max(x,L-2),l.selectionEnd=Math.max(x,d-2),s?.(l.value))}else l.value=h.slice(0,L)+"  "+h.slice(d),l.selectionStart=l.selectionEnd=L+2,s?.(l.value)}}),{kind:"textarea",getValue:()=>l.value,setValue:p=>{l.value=p||""},getSelection:()=>({start:l.selectionStart??0,end:l.selectionEnd??0}),isFocused:()=>document.activeElement===l,getScrollTop:()=>l.scrollTop,isComposing:()=>u,onCompositionEnd:p=>l.addEventListener("compositionend",p,{once:!0}),insertAtCursor:p=>{let L=l.selectionStart??l.value.length,d=l.selectionEnd??l.value.length;l.value=l.value.slice(0,L)+p+l.value.slice(d);let h=L+p.length;l.selectionStart=l.selectionEnd=h,l.focus(),s?.(l.value)},jumpTo:(p,L=1)=>{let d=Math.max(1,Number(p)||1),h=Math.max(1,Number(L)||1),x=l.value.split(`
`),k=Math.min(d,x.length),m=0;for(let q=0;q<k-1;q++)m+=x[q].length+1;let M=x[k-1]||"",g=Math.min(h-1,M.length),_=m+g;l.focus(),l.setSelectionRange(_,_);let f=window.getComputedStyle(l),S=parseFloat(f.lineHeight)||20;l.scrollTop=Math.max(0,(k-1)*S-l.clientHeight*.35)},destroy:()=>{l.remove()}}}function dt(t,{value:e,placeholder:r,onChange:s,onSave:b,enableUpload:l,onUploadStatus:u,onEngineReady:p}){let L=!1,d=gt(t,{value:e,placeholder:r,onChange:s,onSave:b}),h={getValue:()=>d.getValue(),setValue:k=>d.setValue(k),insertAtCursor:k=>d.insertAtCursor(k),jumpTo:(k,m)=>d.jumpTo?.(k,m),destroy:()=>{L=!0,d.destroy()},get kind(){return d.kind}},x=null;return l&&(x=yt(t,h,u)),h.uploadFiles=k=>x?.(k),bt().then(k=>{if(!k||L||!t.isConnected)return;let m=()=>{if(!(L||!t.isConnected))try{let M=d.getValue(),g=typeof d.isFocused=="function"?d.isFocused():!1,_=typeof d.getSelection=="function"?d.getSelection():{start:0,end:0},f=typeof d.getScrollTop=="function"?d.getScrollTop():0,S=D=>Math.max(0,Math.min(D,M.length)),q=S(_.start),B=S(_.end),{cmState:K,cmView:H,cmCommands:j,bracketMatching:Y,typstLanguageExtension:$}=k,N=$?$():[],z=[H.lineNumbers(),H.highlightActiveLine(),H.highlightActiveLineGutter?.(),Y?.(),...N,H.EditorView.lineWrapping,j.history(),H.EditorView.domEventHandlers({keydown(D){return(D.ctrlKey||D.metaKey)&&D.key.toLowerCase()==="s"?(D.preventDefault(),D.stopPropagation(),b?.(),!0):!1}}),H.keymap.of([j.indentWithTab,...j.defaultKeymap,...j.historyKeymap]),H.EditorView.updateListener.of(D=>{D.docChanged&&s?.(D.state.doc.toString())}),H.EditorView.theme({"&":{height:"100%",backgroundColor:"transparent"},".cm-gutters":{backgroundColor:"var(--admin-surface-alt)",borderRight:"1px solid var(--admin-border)",color:"var(--admin-text-muted)"},".cm-content":{padding:"12px 0"}})].filter(Boolean),G=K.EditorState.create({doc:M,selection:{anchor:q,head:B},extensions:z});d.destroy();let P=new H.EditorView({state:G,parent:t});f>0&&P.scrollDOM&&(P.scrollDOM.scrollTop=f),g&&P.focus(),d={kind:"codemirror6",getValue:()=>P.state.doc.toString(),setValue:D=>{P.dispatch({changes:{from:0,to:P.state.doc.length,insert:D||""}})},insertAtCursor:D=>{let O=P.state.selection.main;P.dispatch({changes:{from:O.from,to:O.to,insert:D},selection:{anchor:O.from+D.length}}),P.focus()},jumpTo:(D,O=1)=>{let Z=P.state.doc,oe=Math.max(1,Math.min(Number(D)||1,Z.lines)),ee=Z.line(oe),ue=Math.max(0,Math.min((Number(O)||1)-1,ee.length)),X=ee.from+ue;P.dispatch({selection:{anchor:X},effects:H.EditorView.scrollIntoView(X,{y:"center"})}),P.focus()},destroy:()=>P.destroy()},p?.("codemirror6")}catch{Ke=!0}};typeof d.isComposing=="function"&&d.isComposing()?d.onCompositionEnd?.(m):m()}),h}var ht={callout:`
#callout(kind: "note", title: "\u63D0\u793A")[
  \u5728\u8FD9\u91CC\u7F16\u5199\u63D0\u793A\u5185\u5BB9\u3002
]
`,pic:`
#pic("https://example.com/image.png", alt: "\u56FE\u7247\u8BF4\u660E", caption: "\u56FE\u6CE8")
`,frame:`
#frame[
  #rect(width: 100%, inset: 12pt, radius: 6pt, stroke: 0.8pt + luma(160))[
    \u5728\u8FD9\u91CC\u7ED8\u5236 Typst \u77E2\u91CF\u56FE\u5F62
  ]
]
`,math:`
$
  f(x) = integral_(-infinity)^(infinity) hat(f)(xi) e^(2 pi i xi x) d xi
$
`,code:'\n```rust\nfn main() {\n  println!("Hello, TyPress!");\n}\n```\n',table:`
#table(
  columns: (auto, 1fr, 1fr),
  [*\u5217 1*], [*\u5217 2*], [*\u5217 3*],
  [\u5185\u5BB9 A], [\u5185\u5BB9 B], [\u5185\u5BB9 C],
)
`};async function ze(t=null){ne(),a.editingPostId=t;let e={title:"",slug:"",summary:"",source_typ:`\u5728\u8FD9\u91CC\u5F00\u59CB\u4F7F\u7528 Typst \u5199\u4F5C\uFF08\u4E3B\u6807\u9898\u4F1A\u81EA\u52A8\u5728\u7F51\u9875\u4E0E PDF \u9875\u9996\u6E32\u67D3\uFF0C\u6B63\u6587\u5EFA\u8BAE\u4ECE\u4E8C\u7EA7\u6807\u9898 \`==\` \u5F00\u59CB\uFF09\u3002

== \u5F15\u8A00

$ E = m c^2 $
`,status:"draft",kind:"post",pinned:!1,allow_pdf:!0,allow_source:!1,published_at:null,tags:[]};if(t){le("posts",'<div class="admin-loading" style="min-height:60vh;">\u6B63\u5728\u52A0\u8F7D\u6587\u7AE0\u2026</div>',{fullscreen:!0});try{let n=await A(`/api/admin/posts/${encodeURIComponent(t)}`);e={...e,...n,kind:n.kind==="page"?"page":"post",pinned:!!n.pinned,allow_pdf:n.allow_pdf!==!1&&n.allow_pdf!==0,allow_source:!!n.allow_source,published_at:n.published_at||null}}catch(n){n.message!=="Unauthorized"&&(E(`\u65E0\u6CD5\u52A0\u8F7D\u6587\u7AE0\uFF1A${n.message}`,"error"),ke("#/posts"));return}}let r=Array.isArray(e.tags)?e.tags.map(n=>typeof n=="string"?n:n.name).join(", "):"",s=le(t?"posts":"new",`
    <div class="editor-topbar">
      <div class="editor-topbar-left">
        <a class="btn btn-sm btn-ghost editor-back-btn" href="#/posts" aria-label="\u8FD4\u56DE\u5217\u8868">\u2190<span class="hide-sm"> \u8FD4\u56DE\u5217\u8868</span></a>
        <strong id="editor-heading" class="hide-sm">${t?e.kind==="page"?"\u7F16\u8F91\u72EC\u7ACB\u9875\u9762":"\u7F16\u8F91\u6587\u7AE0":"\u65B0\u5EFA\u6587\u7AE0"}</strong>
        <span class="editor-save-state hide-sm" id="save-state"></span>
      </div>
      <div class="editor-topbar-right">
        <button type="button" class="btn btn-sm btn-toggle-props editor-mobile-only" id="btn-toggle-props" aria-expanded="false" aria-controls="editor-meta-strip">\u5C5E\u6027</button>
        <div class="editor-desktop-actions editor-desktop-only" id="editor-desktop-actions">
          <button type="button" class="btn btn-sm" id="btn-revisions"${t?"":" hidden"}>\u5386\u53F2\u7248\u672C</button>
          <button type="button" class="btn btn-sm" id="btn-share-preview"${t?"":" hidden"}>\u79C1\u5BC6\u5206\u4EAB</button>
          <button type="button" class="btn btn-sm" id="btn-preview-pdf">\u9884\u89C8 PDF</button>
          ${t&&e.status==="published"&&e.slug?`<a class="btn btn-sm" id="btn-view-public" href="${Se(e.slug,e.kind)}" target="_blank" rel="noopener">\u67E5\u770B\u524D\u53F0 \u2197</a>`:""}
        </div>
        <div class="editor-more-wrap editor-mobile-only" id="editor-more-wrap">
          <button type="button" class="btn btn-sm" id="btn-editor-more" aria-expanded="false" aria-haspopup="menu" aria-controls="editor-more-menu">\u66F4\u591A \u25BE</button>
          <div class="editor-more-menu" id="editor-more-menu" role="menu" hidden>
            <button type="button" class="editor-more-item" role="menuitem" id="btn-revisions-mobile"${t?"":" hidden"}>\u5386\u53F2\u7248\u672C</button>
            <button type="button" class="editor-more-item" role="menuitem" id="btn-share-preview-mobile"${t?"":" hidden"}>\u79C1\u5BC6\u5206\u4EAB</button>
            <button type="button" class="editor-more-item" role="menuitem" id="btn-preview-pdf-mobile">\u9884\u89C8 PDF</button>
            <a class="editor-more-item" role="menuitem" id="btn-view-public-mobile" href="${t&&e.status==="published"&&e.slug?Se(e.slug,e.kind):"#"}" target="_blank" rel="noopener"${t&&e.status==="published"&&e.slug?"":" hidden"}>\u67E5\u770B\u524D\u53F0 \u2197</a>
          </div>
        </div>
        <button type="button" class="btn btn-primary btn-sm" id="btn-save-post">\u4FDD\u5B58<span class="hide-sm"> (Ctrl+S)</span></button>
      </div>
    </div>

    <div id="draft-recovery-slot"></div>

    <div class="editor-meta-strip" id="editor-meta-strip">
      <div class="field editor-title-field">
        <label for="post-title">\u6807\u9898</label>
        <input class="input" id="post-title" type="text" placeholder="\u6587\u7AE0\u6807\u9898" value="${i(e.title)}">
      </div>
      <div class="field editor-prop-field field-span-2">
        <label for="post-slug">Slug</label>
        <input class="input" id="post-slug" type="text" placeholder="url-friendly-slug" value="${i(e.slug)}">
      </div>
      <div class="field editor-prop-field field-span-2">
        <label for="post-tags">\u6807\u7B7E\uFF08\u9017\u53F7\u5206\u9694\uFF09</label>
        <input class="input" id="post-tags" type="text" placeholder="typst, rust, notes" value="${i(r)}">
      </div>
      <div class="field editor-prop-field">
        <label for="post-kind">\u7C7B\u578B</label>
        <select class="select" id="post-kind">
          <option value="post"${e.kind!=="page"?" selected":""}>\u6587\u7AE0</option>
          <option value="page"${e.kind==="page"?" selected":""}>\u72EC\u7ACB\u9875\u9762</option>
        </select>
      </div>
      <div class="field editor-prop-field">
        <label for="post-status">\u72B6\u6001</label>
        <select class="select" id="post-status">
          <option value="draft"${e.status==="draft"?" selected":""}>\u8349\u7A3F</option>
          <option value="published"${e.status==="published"?" selected":""}>\u5DF2\u53D1\u5E03</option>
        </select>
      </div>
      <div class="field editor-prop-field field-span-2">
        <label for="post-published-at" title="\u7559\u7A7A\u4F7F\u7528\u5F53\u524D\u65F6\u95F4\uFF1B\u8BBE\u4E3A\u672A\u6765\u65F6\u95F4\u53EF\u5B9A\u65F6\u53D1\u5E03">\u53D1\u5E03\u65F6\u95F4\uFF08\u53EF\u9009\uFF09</label>
        <input class="input" id="post-published-at" type="datetime-local" value="${i(Te(e.published_at))}">
      </div>
    </div>
    <div class="editor-summary-row editor-prop-field">
      <input class="input" id="post-summary" type="text" placeholder="\u7B80\u77ED\u6458\u8981\uFF08\u7528\u4E8E\u9996\u9875\u5217\u8868\u4E0E RSS \u63CF\u8FF0\uFF09" value="${i(e.summary||"")}">
      <div class="editor-flags">
        <label class="checkbox-label">
          <input type="checkbox" id="post-pinned"${e.pinned?" checked":""}>
          \u7F6E\u9876
        </label>
        <label class="checkbox-label">
          <input type="checkbox" id="post-allow-pdf"${e.allow_pdf?" checked":""}>
          \u5141\u8BB8\u5BFC\u51FA PDF
        </label>
        <label class="checkbox-label">
          <input type="checkbox" id="post-allow-source"${e.allow_source?" checked":""}>
          \u5141\u8BB8\u6E90\u7801 .typ
        </label>
      </div>
    </div>

    <div class="editor-mobile-tabs" role="tablist" aria-label="\u7F16\u8F91\u5668\u89C6\u56FE\u5207\u6362">
      <button type="button" class="editor-mobile-tab is-active" data-editor-tab="source" role="tab" aria-selected="true">\u6E90\u7801</button>
      <button type="button" class="editor-mobile-tab" data-editor-tab="preview" role="tab" aria-selected="false">\u9884\u89C8 <span class="editor-tab-status" id="preview-status-mobile"></span></button>
    </div>

    <div class="editor-split" id="editor-split" data-mobile-tab="source">
      <section class="editor-pane editor-pane-source">
        <div class="editor-pane-header">
          <span>Typst \u6E90\u7801 \xB7 <span id="editor-engine-label">textarea</span></span>
          <div class="editor-pane-tools">
            <span id="upload-status" style="color:var(--admin-accent);font-weight:500;"></span>
            <input type="file" id="typ-file-input" accept=".typ,text/plain" hidden>
            <input type="file" id="image-file-input" accept="image/*" multiple hidden>
            <button type="button" class="btn btn-sm" id="btn-import-typ">\u5BFC\u5165 .typ</button>
            <button type="button" class="btn btn-sm" id="btn-upload-image">\u4E0A\u4F20\u56FE\u7247</button>
          </div>
        </div>
        <div class="editor-quick-bar" aria-label="\u5FEB\u6377\u63D2\u5165">
          <button type="button" class="btn btn-xs" data-insert="callout">Callout</button>
          <button type="button" class="btn btn-xs" data-insert="pic">\u56FE\u7247</button>
          <button type="button" class="btn btn-xs" data-insert="frame">SVG \u6846</button>
          <button type="button" class="btn btn-xs" data-insert="math">\u516C\u5F0F\u5757</button>
          <button type="button" class="btn btn-xs" data-insert="code">\u4EE3\u7801\u5757</button>
          <button type="button" class="btn btn-xs" data-insert="table">\u8868\u683C</button>
          <span class="quick-bar-sep editor-mobile-only" aria-hidden="true"></span>
          <button type="button" class="btn btn-xs editor-mobile-only" id="btn-upload-image-mobile">\u4E0A\u4F20\u56FE\u7247</button>
          <button type="button" class="btn btn-xs editor-mobile-only" id="btn-import-typ-mobile">\u5BFC\u5165 .typ</button>
        </div>
        <div class="editor-host" id="source-editor-host"></div>
      </section>

      <section class="editor-pane editor-pane-preview">
        <div class="editor-pane-header">
          <span>\u5B9E\u65F6 HTML \u9884\u89C8</span>
          <span id="preview-status" style="color:var(--admin-text-muted);font-weight:400;">\u5C31\u7EEA</span>
        </div>
        <div class="preview-scroll">
          <div class="prose typ-content" id="preview-output"></div>
        </div>
      </section>
    </div>

    <div class="diagnostics-bar" id="diagnostics-bar">
      <div class="diagnostics-header">
        <span class="diag-ok">\u7F16\u8BD1\u6B63\u5E38</span>
      </div>
    </div>

    <dialog id="revisions-dialog" class="admin-modal admin-modal-wide" aria-label="\u5386\u53F2\u7248\u672C">
      <div class="admin-modal-box">
        <div class="admin-modal-header">
          <h2 class="admin-modal-title">\u6587\u7AE0\u5386\u53F2\u7248\u672C</h2>
          <button type="button" class="btn btn-sm btn-ghost" id="btn-close-revisions">\u5173\u95ED</button>
        </div>
        <div id="revisions-body" class="revisions-layout">
          <div class="empty-row">\u6B63\u5728\u52A0\u8F7D\u2026</div>
        </div>
      </div>
    </dialog>

    <dialog id="share-dialog" class="admin-modal" aria-label="\u79C1\u5BC6\u8349\u7A3F\u9884\u89C8\u5206\u4EAB">
      <div class="admin-modal-box">
        <div class="admin-modal-header">
          <h2 class="admin-modal-title">\u79C1\u5BC6\u9884\u89C8\u5206\u4EAB</h2>
          <button type="button" class="btn btn-sm btn-ghost" id="btn-close-share">\u5173\u95ED</button>
        </div>
        <div class="admin-modal-body" id="share-body">
          <p class="field-hint" style="margin:0 0 12px;">\u751F\u6210\u6709\u65F6\u6548\u7684\u79C1\u5BC6\u94FE\u63A5\uFF0C\u65E0\u9700\u767B\u5F55\u5373\u53EF\u9884\u89C8\u8349\u7A3F\u6216\u5B9A\u65F6\u53D1\u5E03\u7684\u6587\u7AE0\uFF08\u81EA\u52A8\u6807\u8BB0 noindex\uFF09\u3002</p>
          <div class="share-create-row">
            <select class="select" id="share-ttl" aria-label="\u6709\u6548\u671F">
              <option value="24">\u6709\u6548\u671F 24 \u5C0F\u65F6</option>
              <option value="72" selected>\u6709\u6548\u671F 72 \u5C0F\u65F6</option>
              <option value="168">\u6709\u6548\u671F 7 \u5929</option>
            </select>
            <button type="button" class="btn btn-primary btn-sm" id="btn-create-share-token">\u751F\u6210\u9884\u89C8\u94FE\u63A5</button>
          </div>
          <div id="share-new-link-slot"></div>
          <div style="font-size:12px;font-weight:600;color:var(--admin-text-secondary);margin-bottom:6px;">\u6709\u6548\u94FE\u63A5</div>
          <div id="share-tokens-slot" class="field-hint">\u6B63\u5728\u52A0\u8F7D\u2026</div>
        </div>
        <div class="admin-modal-footer">
          <button type="button" class="btn btn-sm btn-danger" id="btn-revoke-share-tokens">\u64A4\u9500\u5168\u90E8\u94FE\u63A5</button>
          <button type="button" class="btn btn-sm" id="btn-close-share-footer">\u5B8C\u6210</button>
        </div>
      </div>
    </dialog>
  `,{fullscreen:!0}),b=s.querySelector("#editor-heading"),l=s.querySelector("#editor-desktop-actions"),u=s.querySelector("#btn-toggle-props"),p=s.querySelector("#editor-more-wrap"),L=s.querySelector("#btn-editor-more"),d=s.querySelector("#editor-more-menu"),h=s.querySelector("#editor-split"),x=s.querySelector("#btn-save-post"),k=s.querySelector("#save-state"),m=s.querySelector("#draft-recovery-slot"),M=s.querySelector("#btn-revisions"),g=s.querySelector("#btn-revisions-mobile"),_=s.querySelector("#btn-share-preview"),f=s.querySelector("#btn-share-preview-mobile"),S=s.querySelector("#btn-view-public-mobile"),q=s.querySelector("#post-title"),B=s.querySelector("#post-slug"),K=s.querySelector("#post-tags"),H=s.querySelector("#post-kind"),j=s.querySelector("#post-status"),Y=s.querySelector("#post-published-at"),$=s.querySelector("#post-summary"),N=s.querySelector("#post-pinned"),z=s.querySelector("#post-allow-pdf"),G=s.querySelector("#post-allow-source"),P=s.querySelector("#preview-output"),D=s.querySelector("#preview-status"),O=s.querySelector("#preview-status-mobile"),Z=s.querySelector("#diagnostics-bar"),oe=s.querySelector("#upload-status"),ee=s.querySelector("#editor-engine-label"),ue=s.querySelector("#source-editor-host"),X=s.querySelector("#revisions-dialog"),be=s.querySelector("#revisions-body"),se=s.querySelector("#share-dialog"),pe=s.querySelector("#share-new-link-slot"),ye=s.querySelector("#share-tokens-slot");function Xe(n){let o=n==="preview"?"preview":"source";h&&(h.dataset.mobileTab=o),s.querySelectorAll("[data-editor-tab]").forEach(c=>{let y=c.getAttribute("data-editor-tab")===o;c.classList.toggle("is-active",y),c.setAttribute("aria-selected",y?"true":"false")})}let me=!1,ge=!!(t||e.slug);function Ie(n=a.editingPostId){return`typress-draft:${n||"new"}`}function Pe(n=a.editingPostId){try{localStorage.removeItem(Ie(n)),localStorage.removeItem("typress-draft:new")}catch{}m&&(m.innerHTML="")}function ut(){if(q.isConnected)try{let n={title:q.value,slug:B.value,summary:$.value,tags:K.value,kind:H.value==="page"?"page":"post",status:j.value,pinned:N.checked,allow_pdf:z.checked,allow_source:G.checked,published_at_local:Y.value,published_at_touched:me,source_typ:a.editorInstance?a.editorInstance.getValue():e.source_typ,savedAt:new Date().toISOString()};localStorage.setItem(Ie(),JSON.stringify(n))}catch{}}function pt(){a.draftSaveTimer&&window.clearTimeout(a.draftSaveTimer),a.draftSaveTimer=window.setTimeout(ut,800)}function Qe(n,o,c){let y=s.querySelector("#btn-view-public");if(!!(a.editingPostId&&n&&o==="published")){let C=Se(n,c);!y&&l&&(y=document.createElement("a"),y.id="btn-view-public",y.className="btn btn-sm",y.target="_blank",y.rel="noopener",y.textContent="\u67E5\u770B\u524D\u53F0 \u2197",l.appendChild(y)),y&&(y.href=C,y.hidden=!1),S&&(S.href=C,S.hidden=!1)}else y&&y.remove(),S&&(S.href="#",S.hidden=!0)}function De(){return me?ot(Y.value):e.published_at||null}function He(){return K.value.split(",").map(n=>n.trim()).filter(Boolean)}function re(){a.dirty=!0,k&&(k.textContent="\u672A\u4FDD\u5B58\u66F4\u6539"),pt()}B.addEventListener("input",()=>{ge=!0,re()}),q.addEventListener("input",()=>{ge||(B.value=Me(q.value)),re(),he()}),[K,$].forEach(n=>{n.addEventListener("input",()=>{re(),he()})}),Y.addEventListener("input",()=>{me=!0,re(),he()}),Y.addEventListener("change",()=>{me=!0,re(),he()}),[H,j,N,z,G].forEach(n=>{n.addEventListener("change",()=>{n===H&&b&&a.editingPostId&&(b.textContent=H.value==="page"?"\u7F16\u8F91\u72EC\u7ACB\u9875\u9762":"\u7F16\u8F91\u6587\u7AE0"),re()})});function $e(n=[],o=!0){if(!n.length){Z.innerHTML=`<div class="diagnostics-header"><span class="${o?"diag-ok":"diag-error"}">${o?"\u7F16\u8BD1\u6B63\u5E38 \xB7 \u65E0\u9519\u8BEF\u6216\u8B66\u544A":"\u7F16\u8BD1\u5931\u8D25"}</span></div>`;return}let c=n.filter(w=>w.severity==="error").length,y=n.length-c;Z.innerHTML=`
      <div class="diagnostics-header">
        <span class="${c?"diag-error":"diag-warning"}">
          ${c?`${c} \u4E2A\u9519\u8BEF`:""}${c&&y?" \xB7 ":""}${y?`${y} \u4E2A\u8B66\u544A`:""}
        </span>
      </div>
      <ul class="diag-list">
        ${n.map(w=>{let C=w.file||"post.typ",v=Number(w.line),F=Number(w.column)||1,U=C==="post.typ"&&Number.isInteger(v)&&v>=1;return`
            <li class="diag-item ${w.severity==="error"?"is-error":"is-warning"}${U?" is-clickable":""}"${U?` data-jump-line="${v}" data-jump-col="${F}" tabindex="0" role="button" title="\u70B9\u51FB\u8DF3\u8F6C\u5230\u7B2C ${v} \u884C\u7B2C ${F} \u5217"`:""}>
              <div>
                <strong>[${i(w.severity)}]</strong> ${i(C)}:${i(w.line??"?")}:${i(w.column??"?")} \u2014 ${i(w.message)}
                ${U?'<span class="diag-jump-hint">\u70B9\u51FB\u8DF3\u8F6C \u2197</span>':""}
              </div>
              ${Array.isArray(w.hints)&&w.hints.length?w.hints.map(V=>`<div class="diag-hint">\u63D0\u793A\uFF1A${i(V)}</div>`).join(""):""}
            </li>
          `}).join("")}
      </ul>
    `,Z.querySelectorAll(".diag-item.is-clickable").forEach(w=>{let C=()=>{let v=parseInt(w.getAttribute("data-jump-line"),10),F=parseInt(w.getAttribute("data-jump-col"),10)||1;Xe("source"),!Number.isNaN(v)&&a.editorInstance?.jumpTo&&a.editorInstance.jumpTo(v,F)};w.addEventListener("click",C),w.addEventListener("keydown",v=>{(v.key==="Enter"||v.key===" ")&&(v.preventDefault(),C())})})}let Ne=0;async function xe(){let n=++Ne,o=a.editorInstance?a.editorInstance.getValue():e.source_typ;D.textContent="\u7F16\u8BD1\u4E2D\u2026",O&&(O.textContent="\xB7 \u7F16\u8BD1\u4E2D");try{let c=await A("/api/admin/preview",{method:"POST",json:{title:q.value.trim()||"Untitled",summary:$.value.trim(),tags:He(),published_at:De(),source_typ:o,template_code:null}});if(n!==Ne||!P.isConnected)return;typeof c.custom_css=="string"&&Fe(c.custom_css),typeof c.html=="string"&&(P.innerHTML=c.html),$e(c.diagnostics||[],c.ok!==!1),D.textContent=c.ok===!1?"\u6709\u7F16\u8BD1\u9519\u8BEF":"\u5DF2\u66F4\u65B0",O&&(O.textContent=c.ok===!1?"\xB7 \u6709\u9519\u8BEF":"")}catch(c){if(n!==Ne||!P.isConnected)return;D.textContent="\u9884\u89C8\u5931\u8D25",O&&(O.textContent="\xB7 \u5931\u8D25"),$e([{severity:"error",file:"post.typ",line:1,column:1,message:c.message,hints:[]}],!1)}}function he(){a.previewTimer&&window.clearTimeout(a.previewTimer),a.previewTimer=window.setTimeout(xe,300)}let je=!1;async function Re(){if(je)return;let n=q.value.trim();if(!n){E("\u8BF7\u586B\u5199\u6587\u7AE0\u6807\u9898","error"),q.focus();return}let o=B.value.trim()||Me(n);B.value=o;let c=He(),y=H.value==="page"?"page":"post",w={title:n,slug:o,summary:$.value.trim(),source_typ:a.editorInstance?a.editorInstance.getValue():e.source_typ,status:j.value,kind:y,pinned:N.checked,allow_pdf:z.checked,allow_source:G.checked,published_at:De(),tags:c};je=!0,x.disabled=!0,k.textContent="\u4FDD\u5B58\u4E2D\u2026";try{let C;a.editingPostId?C=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}`,{method:"PUT",json:w}):C=await A("/api/admin/posts",{method:"POST",json:w});let v=C?.post||C;if(!a.editingPostId&&v&&v.id){a.editingPostId=v.id;let W=`#/posts/${encodeURIComponent(v.id)}`;window.history.replaceState(null,"",W),a.lastHash=W}a.editingPostId&&(b&&(b.textContent=y==="page"?"\u7F16\u8F91\u72EC\u7ACB\u9875\u9762":"\u7F16\u8F91\u6587\u7AE0"),M&&(M.hidden=!1),g&&(g.hidden=!1),_&&(_.hidden=!1),f&&(f.hidden=!1));let F=v&&typeof v.slug=="string"&&v.slug?v.slug:o;F&&(B.value=F,ge=!0),v&&"published_at"in v&&(e.published_at=v.published_at||null,Y.value=Te(e.published_at),me=!1),Qe(F,j.value,y),a.draftSaveTimer&&(window.clearTimeout(a.draftSaveTimer),a.draftSaveTimer=null),Pe(a.editingPostId);let U=Array.isArray(C?.diagnostics)?C.diagnostics:[],V=C?.compiled_ok!==!1&&!U.some(W=>W.severity==="error");a.dirty=!1,k.textContent=V?`\u5DF2\u4FDD\u5B58\u4E8E ${new Date().toLocaleTimeString()}`:`\u5DF2\u4FDD\u5B58\uFF08\u5B58\u5728\u7F16\u8BD1\u9519\u8BEF\uFF09\xB7 ${new Date().toLocaleTimeString()}`,V?E("\u5DF2\u4FDD\u5B58","success"):E("\u8349\u7A3F\u5DF2\u4FDD\u5B58\uFF08\u5B58\u5728\u7F16\u8BD1\u9519\u8BEF\uFF09","warning",4500),C&&(Array.isArray(C.diagnostics)||C.compiled_ok===!1)&&$e(U,V)}catch(C){k.textContent="\u4FDD\u5B58\u5931\u8D25",E(`\u4FDD\u5B58\u5931\u8D25\uFF1A${C.message}`,"error"),C.data&&Array.isArray(C.data.diagnostics)&&$e(C.data.diagnostics,!1)}finally{je=!1,x.disabled=!1}}function mt(n,o){let c=String(n??"").replace(/\r\n/g,`
`).split(`
`),y=String(o??"").replace(/\r\n/g,`
`).split(`
`);if(c.length===y.length&&c.every((T,I)=>T===y[I]))return{ops:[],added:0,removed:0,identical:!0};let w=0,C=Math.min(c.length,y.length);for(;w<C&&c[w]===y[w];)w+=1;let v=0;for(;v<C-w&&c[c.length-1-v]===y[y.length-1-v];)v+=1;let F=c.slice(w,c.length-v),U=y.slice(w,y.length-v),V=F.length,W=U.length,te=[];for(let T=0;T<w;T++)te.push({type:"ctx",text:c[T],oldNo:T+1,newNo:T+1});let fe=0,ve=0;if(V*W<=1e6){let T=Array.from({length:V+1},()=>new Uint32Array(W+1));for(let de=V-1;de>=0;de--)for(let ce=W-1;ce>=0;ce--)F[de]===U[ce]?T[de][ce]=T[de+1][ce+1]+1:T[de][ce]=Math.max(T[de+1][ce],T[de][ce+1]);let I=0,Q=0;for(;I<V&&Q<W;)F[I]===U[Q]?(te.push({type:"ctx",text:F[I],oldNo:w+I+1,newNo:w+Q+1}),I+=1,Q+=1):T[I+1][Q]>=T[I][Q+1]?(te.push({type:"del",text:F[I],oldNo:w+I+1,newNo:null}),ve+=1,I+=1):(te.push({type:"add",text:U[Q],oldNo:null,newNo:w+Q+1}),fe+=1,Q+=1);for(;I<V;)te.push({type:"del",text:F[I],oldNo:w+I+1,newNo:null}),ve+=1,I+=1;for(;Q<W;)te.push({type:"add",text:U[Q],oldNo:null,newNo:w+Q+1}),fe+=1,Q+=1}else{for(let T=0;T<V;T++)te.push({type:"del",text:F[T],oldNo:w+T+1,newNo:null}),ve+=1;for(let T=0;T<W;T++)te.push({type:"add",text:U[T],oldNo:null,newNo:w+T+1}),fe+=1}let R=c.length-v,ie=y.length-v;for(let T=0;T<v;T++)te.push({type:"ctx",text:c[R+T],oldNo:R+T+1,newNo:ie+T+1});return{ops:te,added:fe,removed:ve,identical:!1}}async function Ye(){let n=[s.querySelector("#btn-preview-pdf"),s.querySelector("#btn-preview-pdf-mobile")].filter(Boolean);n.forEach(o=>{o.disabled=!0,o.textContent="\u751F\u6210 PDF\u2026"});try{let o=await A("/api/admin/preview/pdf",{method:"POST",responseType:"blob",json:{title:q.value.trim()||"Untitled",summary:$.value.trim(),tags:He(),published_at:De(),source_typ:a.editorInstance?a.editorInstance.getValue():e.source_typ,template_code:null}}),c=URL.createObjectURL(o);window.open(c,"_blank","noopener"),window.setTimeout(()=>URL.revokeObjectURL(c),6e4)}catch(o){E(`PDF \u9884\u89C8\u5931\u8D25\uFF1A${o.message}`,"error")}finally{n.forEach(o=>{o.disabled=!1,o.textContent="\u9884\u89C8 PDF"})}}async function Ze(){if(!(!a.editingPostId||!X)){typeof X.showModal=="function"&&!X.open&&X.showModal(),be.innerHTML='<div class="empty-row" style="grid-column:1 / -1;">\u6B63\u5728\u52A0\u8F7D\u5386\u53F2\u7248\u672C\u2026</div>';try{let n=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}/revisions`),o=Array.isArray(n)?n:n?.revisions||[];if(!o.length){be.innerHTML='<div class="empty-row" style="grid-column:1 / -1;">\u6682\u65E0\u5386\u53F2\u7248\u672C\u5FEB\u7167\uFF08\u7F16\u8F91\u5E76\u4FDD\u5B58\u6B63\u6587\u3001\u6807\u9898\u6216\u6458\u8981\u540E\u4F1A\u81EA\u52A8\u751F\u6210\u5FEB\u7167\uFF09\u3002</div>';return}be.innerHTML=`
        <ul class="revisions-list" id="revisions-list">
          ${o.map((C,v)=>`
            <li>
              <button type="button" class="revision-item${v===0?" is-active":""}" data-rev-id="${i(C.id)}">
                <span class="revision-item-title">#${i(C.id)} \xB7 ${i(C.title||"\u65E0\u6807\u9898")}</span>
                <span class="revision-item-meta">${i(J(C.created_at))} \xB7 ${i(C.source_len??0)} \u5B57\u7B26</span>
              </button>
            </li>
          `).join("")}
        </ul>
        <div class="revision-preview-pane" id="revision-preview-pane">
          <div class="empty-row">\u8BF7\u9009\u62E9\u4E00\u4E2A\u5386\u53F2\u7248\u672C\u67E5\u770B\u5185\u5BB9</div>
        </div>
      `;let c=be.querySelector("#revisions-list"),y=be.querySelector("#revision-preview-pane");async function w(C){y.innerHTML='<div class="empty-row">\u6B63\u5728\u52A0\u8F7D\u7248\u672C\u8BE6\u60C5\u2026</div>';try{let v=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}/revisions/${encodeURIComponent(C)}`),F=a.editorInstance?a.editorInstance.getValue():e.source_typ,U=mt(v.source_typ||"",F||""),V=[];(v.title||"")!==q.value.trim()&&V.push("\u6807\u9898\u5DF2\u53D8\u66F4"),(v.summary||"")!==$.value.trim()&&V.push("\u6458\u8981\u5DF2\u53D8\u66F4"),(v.status||"")!==j.value&&V.push(`\u72B6\u6001\uFF1A${v.status} \u2192 ${j.value}`);let W=U.identical?"source":"diff",te=U.identical?'<div class="diff-empty-notice">\u6B64\u5386\u53F2\u7248\u672C\u6B63\u6587\u4E0E\u5F53\u524D\u7F16\u8F91\u5668\u5185\u5BB9\u5B8C\u5168\u4E00\u81F4\u3002</div>':U.ops.map(R=>{let ie=R.type==="add"?"diff-add":R.type==="del"?"diff-del":"diff-ctx",T=R.type==="add"?"+":R.type==="del"?"-":" ";return`<div class="diff-line ${ie}"><span class="diff-lineno diff-lineno-old">${R.oldNo??""}</span><span class="diff-lineno diff-lineno-new">${R.newNo??""}</span><span class="diff-lineno diff-lineno-single">${R.newNo??R.oldNo??""}</span><span class="diff-sign">${T}</span><span class="diff-text">${i(R.text)}</span></div>`}).join("");y.innerHTML=`
            <div class="revision-preview-meta">
              <div>
                <strong>#${i(v.id)} \xB7 ${i(v.title)}</strong>
                <div class="field-hint">Slug: ${i(v.slug)} \xB7 \u72B6\u6001: ${i(v.status)} \xB7 ${i(J(v.created_at))}</div>
                ${v.summary?`<div class="field-hint">\u6458\u8981: ${i(v.summary)}</div>`:""}
                ${V.length?`<div class="revision-meta-badges">${V.map(R=>`<span class="mini-badge mini-badge-page">${i(R)}</span>`).join("")}</div>`:""}
              </div>
              <button type="button" class="btn btn-primary btn-sm" id="btn-restore-revision" data-rev-id="${i(v.id)}">\u6062\u590D\u6B64\u7248\u672C</button>
            </div>
            <div class="revision-toolbar">
              <div class="revision-mode-tabs" role="tablist" aria-label="\u5386\u53F2\u7248\u672C\u89C6\u56FE">
                <button type="button" class="revision-mode-tab${W==="diff"?" is-active":""}" data-rev-tab="diff">\u4E0E\u5F53\u524D\u5BF9\u6BD4 (Diff)</button>
                <button type="button" class="revision-mode-tab${W==="source"?" is-active":""}" data-rev-tab="source">\u5B8C\u6574\u6E90\u7801</button>
              </div>
              <div class="diff-stats">
                <span class="diff-stat-add">+${i(U.added)}</span>
                <span class="diff-stat-del">-${i(U.removed)}</span>
                <span class="field-hint">\u884C</span>
              </div>
            </div>
            <div class="revision-diff-wrap" id="rev-panel-diff"${W==="diff"?"":" hidden"}>${te}</div>
            <pre class="revision-source-pre" id="rev-panel-source"${W==="source"?"":" hidden"}>${i(v.source_typ||"")}</pre>
          `;let fe=y.querySelector("#rev-panel-diff"),ve=y.querySelector("#rev-panel-source");y.querySelectorAll("[data-rev-tab]").forEach(R=>{R.addEventListener("click",()=>{let ie=R.getAttribute("data-rev-tab");y.querySelectorAll("[data-rev-tab]").forEach(T=>T.classList.toggle("is-active",T===R)),fe&&(fe.hidden=ie!=="diff"),ve&&(ve.hidden=ie!=="source")})}),y.querySelector("#btn-restore-revision")?.addEventListener("click",async R=>{let ie=R.currentTarget;if(window.confirm(`\u786E\u5B9A\u6062\u590D\u81F3\u7248\u672C #${v.id}\uFF1F\uFF08\u5F53\u524D\u5185\u5BB9\u4F1A\u81EA\u52A8\u4FDD\u5B58\u4E3A\u4E00\u6761\u65B0\u7684\u5386\u53F2\u5FEB\u7167\uFF09`)){ie.disabled=!0,ie.textContent="\u6062\u590D\u4E2D\u2026";try{let T=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}/revisions/${encodeURIComponent(v.id)}/restore`,{method:"POST"}),I=T?.post||T;I&&(q.value=I.title??q.value,I.slug&&(B.value=I.slug,ge=!0),$.value=I.summary??"",I.status&&(j.value=I.status),I.kind&&(H.value=I.kind==="page"?"page":"post"),typeof I.source_typ=="string"&&a.editorInstance&&a.editorInstance.setValue(I.source_typ),"published_at"in I&&(e.published_at=I.published_at||null,Y.value=Te(e.published_at),me=!1),Qe(B.value,j.value,H.value)),a.draftSaveTimer&&(window.clearTimeout(a.draftSaveTimer),a.draftSaveTimer=null),Pe(a.editingPostId),a.dirty=!1,k&&(k.textContent=`\u5DF2\u6062\u590D\u81EA\u7248\u672C #${v.id}`),Array.isArray(T?.diagnostics)&&$e(T.diagnostics,T.ok!==!1),X.open&&X.close(),E(`\u5DF2\u6062\u590D\u5386\u53F2\u7248\u672C #${v.id}`,"success"),xe()}catch(T){E(`\u6062\u590D\u7248\u672C\u5931\u8D25\uFF1A${T.message}`,"error"),ie.disabled=!1,ie.textContent="\u6062\u590D\u6B64\u7248\u672C"}}})}catch(v){y.innerHTML=`<div class="empty-row" style="color:var(--admin-danger);">\u52A0\u8F7D\u5931\u8D25\uFF1A${i(v.message)}</div>`}}c.querySelectorAll(".revision-item").forEach(C=>{C.addEventListener("click",()=>{c.querySelectorAll(".revision-item").forEach(v=>v.classList.remove("is-active")),C.classList.add("is-active"),w(C.getAttribute("data-rev-id"))})}),w(o[0].id)}catch(n){be.innerHTML=`<div class="empty-row" style="grid-column:1 / -1;color:var(--admin-danger);">\u52A0\u8F7D\u5931\u8D25\uFF1A${i(n.message)}</div>`}}}async function Be(){if(!(!a.editingPostId||!ye)){ye.innerHTML='<div class="field-hint">\u6B63\u5728\u52A0\u8F7D\u2026</div>';try{let n=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}/preview-token`),o=Array.isArray(n)?n:n?.tokens||[];if(!o.length){ye.innerHTML='<div class="field-hint">\u5F53\u524D\u6CA1\u6709\u6709\u6548\u7684\u79C1\u5BC6\u9884\u89C8\u94FE\u63A5\u3002</div>';return}ye.innerHTML=`
        <ul class="share-token-list">
          ${o.map(c=>{let y=`${window.location.origin}${c.url||`/preview/${c.token}`}`;return`
              <li class="share-token-item">
                <div style="min-width:0;flex:1;">
                  <div class="share-token-url">${i(y)}</div>
                  <div class="share-token-meta">\u5230\u671F\uFF1A${i(J(c.expires_at))}</div>
                </div>
                <button type="button" class="btn btn-sm" data-copy-url="${i(y)}">\u590D\u5236\u94FE\u63A5</button>
              </li>
            `}).join("")}
        </ul>
      `,ye.querySelectorAll("[data-copy-url]").forEach(c=>{c.addEventListener("click",async()=>{let y=await Ae(c.getAttribute("data-copy-url")||"");E(y?"\u9884\u89C8\u94FE\u63A5\u5DF2\u590D\u5236":"\u590D\u5236\u5931\u8D25\uFF0C\u8BF7\u624B\u52A8\u590D\u5236",y?"success":"error")})})}catch(n){ye.innerHTML=`<div style="color:var(--admin-danger);font-size:12.5px;">\u52A0\u8F7D\u5931\u8D25\uFF1A${i(n.message)}</div>`}}}async function et(){!a.editingPostId||!se||(pe&&(pe.innerHTML=""),typeof se.showModal=="function"&&!se.open&&se.showModal(),await Be())}let Ue=()=>{!d||d.hidden||(d.hidden=!0,L?.setAttribute("aria-expanded","false"))};L?.addEventListener("click",n=>{if(n.stopPropagation(),!d)return;let o=d.hidden;d.hidden=!o,L.setAttribute("aria-expanded",o?"true":"false")}),d?.querySelectorAll(".editor-more-item").forEach(n=>{n.addEventListener("click",Ue)});let tt=n=>{p&&!p.contains(n.target)&&Ue()};document.addEventListener("click",tt),u?.addEventListener("click",()=>{let n=!s.classList.contains("is-props-open");s.classList.toggle("is-props-open",n),u.classList.toggle("is-active",n),u.setAttribute("aria-expanded",n?"true":"false")}),s.querySelectorAll("[data-editor-tab]").forEach(n=>{n.addEventListener("click",()=>{let o=n.getAttribute("data-editor-tab");Xe(o),o==="preview"&&xe()})}),M?.addEventListener("click",Ze),g?.addEventListener("click",Ze),s.querySelector("#btn-close-revisions")?.addEventListener("click",()=>{X?.open&&X.close()}),X?.addEventListener("click",n=>{n.target===X&&X.close()}),_?.addEventListener("click",et),f?.addEventListener("click",et),s.querySelector("#btn-close-share")?.addEventListener("click",()=>{se?.open&&se.close()}),s.querySelector("#btn-close-share-footer")?.addEventListener("click",()=>{se?.open&&se.close()}),se?.addEventListener("click",n=>{n.target===se&&se.close()}),s.querySelector("#btn-create-share-token")?.addEventListener("click",async n=>{if(!a.editingPostId)return;let o=n.currentTarget,c=parseInt(s.querySelector("#share-ttl")?.value||"72",10)||72;o.disabled=!0;try{let y=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}/preview-token`,{method:"POST",json:{ttl_hours:c}}),w=`${window.location.origin}${y.url||`/preview/${y.token}`}`;pe&&(pe.innerHTML=`
          <div class="share-highlight-box">
            <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:4px;">
              <strong style="font-size:12.5px;color:var(--admin-success);">\u65B0\u9884\u89C8\u94FE\u63A5\u5DF2\u751F\u6210</strong>
              <button type="button" class="btn btn-sm" id="btn-copy-new-share">\u590D\u5236\u94FE\u63A5</button>
            </div>
            <div class="share-token-url">${i(w)}</div>
            <div class="share-token-meta">\u5230\u671F\uFF1A${i(J(y.expires_at))}</div>
          </div>
        `,pe.querySelector("#btn-copy-new-share")?.addEventListener("click",async()=>{let C=await Ae(w);E(C?"\u9884\u89C8\u94FE\u63A5\u5DF2\u590D\u5236":"\u590D\u5236\u5931\u8D25\uFF0C\u8BF7\u624B\u52A8\u590D\u5236",C?"success":"error")})),await Ae(w),E("\u9884\u89C8\u94FE\u63A5\u5DF2\u751F\u6210\u5E76\u590D\u5236\u5230\u526A\u8D34\u677F","success"),await Be()}catch(y){E(`\u751F\u6210\u5931\u8D25\uFF1A${y.message}`,"error")}finally{o.disabled=!1}}),s.querySelector("#btn-revoke-share-tokens")?.addEventListener("click",async n=>{if(!a.editingPostId||!window.confirm("\u786E\u5B9A\u64A4\u9500\u6B64\u6587\u7AE0\u7684\u6240\u6709\u79C1\u5BC6\u9884\u89C8\u94FE\u63A5\uFF1F\u64A4\u9500\u540E\u73B0\u6709\u94FE\u63A5\u5C06\u7ACB\u5373\u5931\u6548\u3002"))return;let o=n.currentTarget;o.disabled=!0;try{let c=await A(`/api/admin/posts/${encodeURIComponent(a.editingPostId)}/preview-token`,{method:"DELETE"});pe&&(pe.innerHTML=""),E(`\u5DF2\u64A4\u9500 ${c?.revoked??0} \u6761\u9884\u89C8\u94FE\u63A5`,"success"),await Be()}catch(c){E(`\u64A4\u9500\u5931\u8D25\uFF1A${c.message}`,"error")}finally{o.disabled=!1}}),x.addEventListener("click",Re),s.querySelector("#btn-preview-pdf")?.addEventListener("click",Ye),s.querySelector("#btn-preview-pdf-mobile")?.addEventListener("click",Ye),s.querySelectorAll("[data-insert]").forEach(n=>{n.addEventListener("click",()=>{let o=n.getAttribute("data-insert"),c=ht[o];c&&a.editorInstance&&a.editorInstance.insertAtCursor(c)})});let we=s.querySelector("#typ-file-input");s.querySelector("#btn-import-typ")?.addEventListener("click",()=>we?.click()),s.querySelector("#btn-import-typ-mobile")?.addEventListener("click",()=>we?.click()),we?.addEventListener("change",async()=>{let n=we.files&&we.files[0];if(we.value="",!!n&&!(a.dirty&&!window.confirm(`\u5BFC\u5165\u300C${n.name}\u300D\u5C06\u66FF\u6362\u5F53\u524D\u7F16\u8F91\u5668\u4E2D\u7684\u6E90\u7801\uFF0C\u662F\u5426\u7EE7\u7EED\uFF1F`)))try{let o=await n.text();if(a.editorInstance&&a.editorInstance.setValue(o),!q.value.trim()){let c=o.match(/^\s*=\s+(.+?)\s*$/m);c&&c[1]&&(q.value=c[1].trim(),ge||(B.value=Me(q.value)))}re(),he(),E(`\u5DF2\u5BFC\u5165 ${n.name}`,"success")}catch(o){E(`\u8BFB\u53D6\u6587\u4EF6\u5931\u8D25\uFF1A${o.message}`,"error")}});let _e=s.querySelector("#image-file-input");s.querySelector("#btn-upload-image")?.addEventListener("click",()=>_e?.click()),s.querySelector("#btn-upload-image-mobile")?.addEventListener("click",()=>_e?.click()),_e?.addEventListener("change",()=>{let n=Array.from(_e.files||[]);n.length&&a.editorInstance?.uploadFiles&&a.editorInstance.uploadFiles(n),_e.value=""});let st=n=>{(n.ctrlKey||n.metaKey)&&n.key.toLowerCase()==="s"?(n.preventDefault(),Re()):n.key==="Escape"&&Ue()};window.addEventListener("keydown",st),a.keydownCleanup=()=>{window.removeEventListener("keydown",st),document.removeEventListener("click",tt)},a.editorInstance=dt(ue,{value:e.source_typ,placeholder:"\u5728\u6B64\u8F93\u5165 Typst \u6B63\u6587\u2026\u652F\u6301\u76F4\u63A5\u7C98\u8D34\u622A\u56FE\u6216\u62D6\u62FD\u56FE\u7247\u4E0A\u4F20",onChange:()=>{re(),he()},onSave:Re,enableUpload:!0,onUploadStatus:n=>{oe.textContent=n},onEngineReady:n=>{ee.isConnected&&(ee.textContent=n==="codemirror6"?"CodeMirror 6":"\u589E\u5F3A\u7F16\u8F91\u5668")}}),ee.textContent=a.editorInstance.kind==="codemirror6"?"CodeMirror 6":"\u589E\u5F3A\u7F16\u8F91\u5668";try{let n=localStorage.getItem(Ie(t));if(n){let o=JSON.parse(n),c=Te(e.published_at);if(o&&typeof o=="object"&&(typeof o.title=="string"&&o.title!==e.title||typeof o.slug=="string"&&o.slug!==e.slug||typeof o.summary=="string"&&o.summary!==(e.summary||"")||typeof o.tags=="string"&&o.tags!==r||typeof o.kind=="string"&&o.kind!==e.kind||typeof o.status=="string"&&o.status!==e.status||typeof o.pinned=="boolean"&&o.pinned!==!!e.pinned||typeof o.allow_pdf=="boolean"&&o.allow_pdf!==!!e.allow_pdf||typeof o.allow_source=="boolean"&&o.allow_source!==!!e.allow_source||typeof o.published_at_local=="string"&&o.published_at_local!==c||typeof o.source_typ=="string"&&o.source_typ!==e.source_typ)&&m){let w=o.savedAt?J(o.savedAt):"\u521A\u521A";m.innerHTML=`
          <div class="draft-recovery-banner" role="status">
            <span>\u68C0\u6D4B\u5230\u672C\u5730\u672A\u4FDD\u5B58\u8349\u7A3F\uFF08${i(w)}\uFF09\uFF0C\u662F\u5426\u6062\u590D\uFF1F</span>
            <div class="draft-recovery-actions">
              <button type="button" class="btn btn-primary btn-sm" id="btn-restore-local-draft">\u6062\u590D</button>
              <button type="button" class="btn btn-sm" id="btn-discard-local-draft">\u4E22\u5F03</button>
            </div>
          </div>
        `,m.querySelector("#btn-restore-local-draft")?.addEventListener("click",()=>{typeof o.title=="string"&&(q.value=o.title),typeof o.slug=="string"&&(B.value=o.slug,o.slug&&(ge=!0)),typeof o.summary=="string"&&($.value=o.summary),typeof o.tags=="string"&&(K.value=o.tags),(o.kind==="page"||o.kind==="post")&&(H.value=o.kind,b&&a.editingPostId&&(b.textContent=o.kind==="page"?"\u7F16\u8F91\u72EC\u7ACB\u9875\u9762":"\u7F16\u8F91\u6587\u7AE0")),(o.status==="draft"||o.status==="published")&&(j.value=o.status),typeof o.pinned=="boolean"&&(N.checked=o.pinned),typeof o.allow_pdf=="boolean"&&(z.checked=o.allow_pdf),typeof o.allow_source=="boolean"&&(G.checked=o.allow_source),typeof o.published_at_local=="string"&&(Y.value=o.published_at_local,me=!!o.published_at_touched),typeof o.source_typ=="string"&&a.editorInstance&&a.editorInstance.setValue(o.source_typ),m.innerHTML="",re(),xe(),E("\u5DF2\u6062\u590D\u672C\u5730\u8349\u7A3F","success")}),m.querySelector("#btn-discard-local-draft")?.addEventListener("click",()=>{Pe(t),E("\u5DF2\u4E22\u5F03\u672C\u5730\u8349\u7A3F","info")})}}}catch{}await xe()}async function ct(){ne();let t=le("template",`
    <div class="view-header">
      <div>
        <h1 class="view-title">\u5168\u5C40\u6A21\u677F\u4E0E\u6837\u5F0F</h1>
        <p class="view-subtitle">\u7F16\u8F91\u5168\u5C40 Typst \u6A21\u677F\u4E0E\u524D\u53F0\u81EA\u5B9A\u4E49 CSS\uFF1B\u4FDD\u5B58\u524D\u81EA\u52A8\u8BD5\u7F16\u8BD1\u6821\u9A8C\u3002</p>
      </div>
    </div>
    <div id="recompile-status-slot"></div>
    <div id="template-body" class="panel panel-body">\u6B63\u5728\u52A0\u8F7D\u6A21\u677F\u2026</div>
  `),e=t.querySelector("#recompile-status-slot"),r=t.querySelector("#template-body");function s(u){if(!u||!u.running&&!u.in_progress&&!(u.failed&&u.failed.length)&&!(u.errors&&u.errors.length)){e.innerHTML="";return}let p=u.done??u.completed??0,L=u.total??0,d=!!(u.running||u.in_progress),h=L>0?Math.min(100,Math.round(p/L*100)):d?15:100,x=u.failed||u.errors||[];e.innerHTML=`
      <div class="recompile-banner">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:12px;">
          <strong>${d?"\u6B63\u5728\u6279\u91CF\u91CD\u7F16\u5DF2\u53D1\u5E03\u6587\u7AE0\u2026":"\u6700\u8FD1\u4E00\u6B21\u6279\u91CF\u91CD\u7F16\u5DF2\u5B8C\u6210"}</strong>
          <span style="font-variant-numeric:tabular-nums;">${i(p)} / ${i(L)}${x.length?`\uFF08\u5931\u8D25 ${x.length} \u7BC7\uFF09`:""}</span>
        </div>
        ${d?`<div class="progress-bar"><div class="progress-fill" style="width:${h}%"></div></div>`:""}
        ${x.length?`
          <ul style="margin:8px 0 0;padding-left:18px;color:var(--admin-danger);font-size:12.5px;">
            ${x.map(k=>`<li>${i(typeof k=="string"?k:`${k.slug||k.title||k.id}: ${k.error||k.message||""}`)}</li>`).join("")}
          </ul>
        `:""}
      </div>
    `}async function b(){if(e.isConnected)try{let u=await A("/api/admin/recompile/status");s(u),u&&(u.running||u.in_progress)&&(a.recompileTimer=window.setTimeout(b,1200))}catch{}}async function l(){try{let u=await A("/api/admin/template"),p=u.active||u.current||u,L=u.history||u.versions||[];r.className="template-layout",r.innerHTML=`
        <div class="panel panel-body">
          <div style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;margin-bottom:12px;">
            <div>
              <strong>\u5F53\u524D\u751F\u6548\u7248\u672C\uFF1A<span class="version-num">v${i(p.version??1)}</span></strong>
              <span class="field-hint" style="margin-left:10px;">${i(J(p.created_at))}</span>
            </div>
            <button type="button" class="btn btn-sm" id="btn-load-default-tpl">\u8F7D\u5165\u6700\u65B0\u9ED8\u8BA4\u6A21\u677F</button>
          </div>
          <div class="template-mobile-tabs" role="tablist" aria-label="\u6A21\u677F\u7F16\u8F91\u5207\u6362">
            <button type="button" class="editor-mobile-tab is-active" data-tpl-tab-btn="typst" role="tab" aria-selected="true">Typst \u6A21\u677F</button>
            <button type="button" class="editor-mobile-tab" data-tpl-tab-btn="css" role="tab" aria-selected="false">\u81EA\u5B9A\u4E49 CSS</button>
          </div>
          <div class="template-editors" id="template-editors" data-tpl-tab="typst">
            <div class="field" data-tpl-pane="typst">
              <label for="tpl-typst-code">\u5168\u5C40 Typst \u6A21\u677F (<code>/template.typ</code>)</label>
              <div class="template-code-box">
                <textarea class="textarea textarea-mono" id="tpl-typst-code" spellcheck="false">${i(p.typst_code||"")}</textarea>
              </div>
            </div>
            <div class="field" data-tpl-pane="css">
              <label for="tpl-custom-css">\u524D\u53F0\u81EA\u5B9A\u4E49 CSS</label>
              <div class="template-code-box">
                <textarea class="textarea textarea-mono" id="tpl-custom-css" spellcheck="false">${i(p.custom_css||"")}</textarea>
              </div>
            </div>
          </div>
          <div id="tpl-diagnostics"></div>
          <div class="template-controls">
            <div style="display:flex;flex-wrap:wrap;align-items:center;gap:12px;flex:1;">
              <input class="input" id="tpl-note" type="text" placeholder="\u53D8\u66F4\u5907\u6CE8\uFF08\u4F8B\u5982\uFF1A\u8C03\u6574 PDF \u9875\u8FB9\u8DDD\uFF09" style="max-width:300px;">
              <label class="checkbox-label">
                <input type="checkbox" id="tpl-recompile" checked>
                \u4FDD\u5B58\u540E\u91CD\u7F16\u5168\u90E8\u5DF2\u53D1\u5E03\u6587\u7AE0
              </label>
            </div>
            <button type="button" class="btn btn-primary" id="btn-save-template">\u6821\u9A8C\u5E76\u4FDD\u5B58\u65B0\u7248\u672C</button>
          </div>
        </div>

        <aside class="panel">
          <div class="panel-header">\u5386\u53F2\u7248\u672C</div>
          <ul class="version-list">
            ${L.length?L.map(g=>`
              <li class="version-item">
                <div class="version-item-top">
                  <span class="version-num">v${i(g.version)} ${g.is_active?'<span class="status-badge status-published">\u5F53\u524D</span>':""}</span>
                  ${g.is_active?"":`<button class="btn btn-sm" type="button" data-rollback="${i(g.version)}">\u56DE\u6EDA</button>`}
                </div>
                <div class="version-note">${i(g.note||"\u65E0\u5907\u6CE8")}</div>
                <div class="version-time">${i(J(g.created_at))}</div>
              </li>
            `).join(""):'<li class="empty-row">\u6682\u65E0\u5386\u53F2\u8BB0\u5F55</li>'}
          </ul>
        </aside>
      `;let d=r.querySelector("#tpl-typst-code"),h=r.querySelector("#tpl-custom-css"),x=r.querySelector("#tpl-note"),k=r.querySelector("#tpl-recompile"),m=r.querySelector("#tpl-diagnostics"),M=r.querySelector("#template-editors");r.querySelectorAll("[data-tpl-tab-btn]").forEach(g=>{g.addEventListener("click",()=>{let _=g.getAttribute("data-tpl-tab-btn");M&&(M.dataset.tplTab=_),r.querySelectorAll("[data-tpl-tab-btn]").forEach(f=>{let S=f===g;f.classList.toggle("is-active",S),f.setAttribute("aria-selected",S?"true":"false")})})}),r.querySelector("#btn-load-default-tpl")?.addEventListener("click",async g=>{if(!window.confirm("\u5C06\u7528\u7CFB\u7EDF\u5185\u7F6E\u7684\u6700\u65B0\u9ED8\u8BA4 Typst \u6A21\u677F\u4E0E\u81EA\u5B9A\u4E49 CSS \u66FF\u6362\u5F53\u524D\u7F16\u8F91\u6846\u5185\u5BB9\uFF08\u5C1A\u672A\u4FDD\u5B58\uFF0C\u4F60\u53EF\u4EE5\u68C0\u67E5\u540E\u518D\u4FDD\u5B58\u65B0\u7248\u672C\uFF09\u3002\u662F\u5426\u7EE7\u7EED\uFF1F"))return;let _=g.currentTarget;_.disabled=!0;try{let f=await A("/api/admin/template/default");typeof f?.typst_code=="string"&&(d.value=f.typst_code),typeof f?.custom_css=="string"&&(h.value=f.custom_css),x.value.trim()||(x.value="\u8F7D\u5165\u6700\u65B0\u5185\u7F6E\u9ED8\u8BA4\u6A21\u677F"),E("\u5DF2\u8F7D\u5165\u6700\u65B0\u9ED8\u8BA4\u6A21\u677F\uFF0C\u8BF7\u68C0\u67E5\u540E\u70B9\u51FB\u4FDD\u5B58","info")}catch(f){E(`\u8F7D\u5165\u9ED8\u8BA4\u6A21\u677F\u5931\u8D25\uFF1A${f.message}`,"error")}finally{_.disabled=!1}}),[d,h].forEach(g=>{g.addEventListener("keydown",_=>{if(_.key==="Tab"){_.preventDefault();let f=g.selectionStart,S=g.selectionEnd;g.value=g.value.slice(0,f)+"  "+g.value.slice(S),g.selectionStart=g.selectionEnd=f+2}})}),r.querySelector("#btn-save-template").addEventListener("click",async()=>{let g=r.querySelector("#btn-save-template");g.disabled=!0,m.innerHTML="";try{let _=await A("/api/admin/template",{method:"PUT",json:{typst_code:d.value,custom_css:h.value,note:x.value.trim(),recompile_all:k.checked}});E(`\u6A21\u677F\u5DF2\u4FDD\u5B58\u4E3A v${_.version}`,"success"),_.recompile_started&&b(),l()}catch(_){E(`\u6A21\u677F\u4FDD\u5B58\u5931\u8D25\uFF1A${_.message}`,"error");let f=_.data?.diagnostics;Array.isArray(f)&&f.length&&(m.innerHTML=`
              <ul class="diag-list" style="margin-top:12px;border:1px solid var(--admin-border);border-radius:6px;overflow:hidden;">
                ${f.map(S=>`
                  <li class="diag-item is-error">
                    <strong>[${i(S.severity)}]</strong> ${i(S.file||"template.typ")}:${i(S.line??"?")}:${i(S.column??"?")} \u2014 ${i(S.message)}
                  </li>
                `).join("")}
              </ul>
            `)}finally{g.disabled=!1}}),r.querySelectorAll("[data-rollback]").forEach(g=>{g.addEventListener("click",async()=>{let _=g.getAttribute("data-rollback");if(window.confirm(`\u786E\u5B9A\u56DE\u6EDA\u81F3\u7248\u672C v${_}\uFF1F\uFF08\u5C06\u57FA\u4E8E v${_} \u751F\u6210\u65B0\u7684\u9012\u589E\u7248\u672C\uFF09`)){g.disabled=!0;try{let f=await A(`/api/admin/template/rollback/${encodeURIComponent(_)}`,{method:"POST",json:{recompile_all:k.checked}});E(`\u5DF2\u56DE\u6EDA\u5E76\u751F\u6210\u65B0\u7248\u672C v${f.version??""}`,"success"),f.recompile_started&&b(),l()}catch(f){E(`\u56DE\u6EDA\u5931\u8D25\uFF1A${f.message}`,"error"),g.disabled=!1}}})}),b()}catch(u){u.message!=="Unauthorized"&&(r.innerHTML=`<div style="color:var(--admin-danger);">\u52A0\u8F7D\u5931\u8D25\uFF1A${i(u.message)}</div>`)}}await l()}async function We(){ne();let e=le("settings",`
    <div class="view-header">
      <div>
        <h1 class="view-title">\u7AD9\u70B9\u8BBE\u7F6E</h1>
        <p class="view-subtitle">\u914D\u7F6E\u7AD9\u70B9\u5143\u6570\u636E\u3001PDF \u56FE\u7247\u57DF\u540D\u767D\u540D\u5355\u4EE5\u53CA Cloudflare \u56FE\u5E8A\u4E0A\u4F20\u9002\u914D\u5668\u3002</p>
      </div>
    </div>
    <div id="settings-body" class="panel panel-body">\u6B63\u5728\u52A0\u8F7D\u8BBE\u7F6E\u2026</div>
  `).querySelector("#settings-body");try{let L=function(){let m={};try{let M=e.querySelector("#u-custom-headers").value.trim();if(m=M?JSON.parse(M):{},!m||typeof m!="object"||Array.isArray(m))throw new Error("not object")}catch{throw new Error("\u81EA\u5B9A\u4E49\u8BF7\u6C42\u5934\u5FC5\u987B\u662F\u5408\u6CD5\u7684 JSON \u5BF9\u8C61")}return{site_title:e.querySelector("#s-site-title").value.trim(),site_subtitle:e.querySelector("#s-site-subtitle").value.trim(),site_url:e.querySelector("#s-site-url").value.trim(),author_name:e.querySelector("#s-author-name").value.trim(),pdf_allowed_image_hosts:e.querySelector("#s-pdf-hosts").value.trim(),giscus_repo:e.querySelector("#s-giscus-repo").value.trim(),giscus_repo_id:e.querySelector("#s-giscus-repo-id").value.trim(),giscus_category:e.querySelector("#s-giscus-category").value.trim(),giscus_category_id:e.querySelector("#s-giscus-category-id").value.trim(),uploader_config:{mode:u.value,base_url:e.querySelector("#u-base-url").value.trim(),upload_path:e.querySelector("#u-upload-path").value.trim(),upload_folder:e.querySelector("#u-upload-folder").value.trim(),upload_channel:e.querySelector("#u-upload-channel").value.trim(),auth_code:e.querySelector("#u-auth-code").value.trim(),api_token:e.querySelector("#u-api-token").value.trim(),custom_endpoint:e.querySelector("#u-custom-endpoint").value.trim(),custom_file_field:e.querySelector("#u-custom-field").value.trim()||"file",custom_response_path:e.querySelector("#u-custom-path").value.trim(),custom_url_prefix:e.querySelector("#u-custom-prefix").value.trim(),custom_headers:m,r2_account_id:e.querySelector("#u-r2-account").value.trim(),r2_bucket:e.querySelector("#u-r2-bucket").value.trim(),r2_access_key_id:e.querySelector("#u-r2-access-key").value.trim(),r2_secret_access_key:e.querySelector("#u-r2-secret-key").value.trim(),r2_public_base_url:e.querySelector("#u-r2-public-url").value.trim(),r2_prefix:e.querySelector("#u-r2-prefix").value.trim()}}},r=await A("/api/admin/settings"),s=r.uploader_config||{},b=s.mode||"cloudflare_imgbed",l=s.custom_headers?typeof s.custom_headers=="string"?s.custom_headers:JSON.stringify(s.custom_headers,null,2):"{}";e.className="",e.innerHTML=`
      <form id="settings-form">
        <section class="panel settings-section">
          <div class="panel-header">\u7AD9\u70B9\u57FA\u672C\u4FE1\u606F</div>
          <div class="panel-body settings-grid">
            <div class="field">
              <label for="s-site-title">\u7AD9\u70B9\u6807\u9898</label>
              <input class="input" id="s-site-title" type="text" value="${i(r.site_title||"TyPress")}">
            </div>
            <div class="field">
              <label for="s-author-name">\u4F5C\u8005\u540D\u79F0</label>
              <input class="input" id="s-author-name" type="text" value="${i(r.author_name||"")}">
            </div>
            <div class="field span-2">
              <label for="s-site-subtitle">\u7AD9\u70B9\u526F\u6807\u9898</label>
              <input class="input" id="s-site-subtitle" type="text" value="${i(r.site_subtitle||"")}">
            </div>
            <div class="field">
              <label for="s-site-url">\u7AD9\u70B9 URL\uFF08\u7528\u4E8E RSS \u94FE\u63A5\uFF09</label>
              <input class="input" id="s-site-url" type="url" placeholder="https://blog.example.com" value="${i(r.site_url||"")}">
            </div>
            <div class="field">
              <label for="s-pdf-hosts">PDF \u5141\u8BB8\u62C9\u53D6\u7684\u56FE\u7247\u57DF\u540D\u767D\u540D\u5355\uFF08\u9017\u53F7\u5206\u9694\uFF09</label>
              <input class="input" id="s-pdf-hosts" type="text" placeholder="img.saulchen.com" value="${i(Array.isArray(r.pdf_allowed_image_hosts)?r.pdf_allowed_image_hosts.join(", "):r.pdf_allowed_image_hosts||"img.saulchen.com")}">
            </div>
          </div>
        </section>

        <section class="panel settings-section">
          <div class="panel-header">
            <span>\u56FE\u5E8A\u4E0A\u4F20\u914D\u7F6E</span>
            <button type="button" class="btn btn-sm" id="btn-test-uploader">\u6D4B\u8BD5\u8FDE\u901A\u6027</button>
          </div>
          <div class="panel-body">
            <div class="field" style="max-width:320px;margin-bottom:14px;">
              <label for="u-mode">\u4E0A\u4F20\u6A21\u5F0F</label>
              <select class="select" id="u-mode">
                <option value="cloudflare_imgbed"${b==="cloudflare_imgbed"?" selected":""}>Cloudflare ImgBed\uFF08\u9ED8\u8BA4\uFF09</option>
                <option value="custom_http"${b==="custom_http"?" selected":""}>\u81EA\u5B9A\u4E49 HTTP \u4E0A\u4F20</option>
                <option value="cloudflare_r2"${b==="cloudflare_r2"?" selected":""}>Cloudflare R2\uFF08SigV4 \u76F4\u4F20\uFF09</option>
                <option value="disabled"${b==="disabled"?" selected":""}>\u7981\u7528\u4E0A\u4F20\uFF08\u7EAF\u5916\u94FE\u6A21\u5F0F\uFF09</option>
              </select>
            </div>

            <div class="settings-grid mode-panel" data-mode="cloudflare_imgbed">
              <div class="field">
                <label for="u-base-url">\u56FE\u5E8A Base URL</label>
                <input class="input" id="u-base-url" type="url" placeholder="https://img.saulchen.com" value="${i(s.base_url||"https://img.saulchen.com")}">
              </div>
              <div class="field">
                <label for="u-upload-path">\u4E0A\u4F20\u8DEF\u5F84</label>
                <input class="input" id="u-upload-path" type="text" placeholder="/upload" value="${i(s.upload_path||"/upload")}">
              </div>
              <div class="field">
                <label for="u-upload-folder">\u4E0A\u4F20\u76EE\u5F55 (uploadFolder)</label>
                <input class="input" id="u-upload-folder" type="text" placeholder="blog" value="${i(s.upload_folder||"blog")}">
              </div>
              <div class="field">
                <label for="u-upload-channel">\u4E0A\u4F20\u6E20\u9053 (uploadChannel\uFF0C\u53EF\u9009)</label>
                <input class="input" id="u-upload-channel" type="text" placeholder="cfr2 / telegram" value="${i(s.upload_channel||"")}">
              </div>
              <div class="field">
                <label for="u-auth-code">Auth Code\uFF08\u7559\u7A7A\u6216\u4FDD\u6301 ${Ee} \u5219\u4FDD\u7559\u539F\u503C\uFF09</label>
                <input class="input" id="u-auth-code" type="password" placeholder="${Ee}" value="${i(s.auth_code||"")}">
              </div>
              <div class="field">
                <label for="u-api-token">API Token\uFF08Bearer\uFF0C\u53EF\u9009\uFF09</label>
                <input class="input" id="u-api-token" type="password" placeholder="${Ee}" value="${i(s.api_token||"")}">
              </div>
            </div>

            <div class="settings-grid mode-panel" data-mode="custom_http">
              <div class="field span-2">
                <label for="u-custom-endpoint">\u4E0A\u4F20 Endpoint URL</label>
                <input class="input" id="u-custom-endpoint" type="url" placeholder="https://example.com/upload" value="${i(s.custom_endpoint||"")}">
              </div>
              <div class="field">
                <label for="u-custom-field">\u6587\u4EF6\u5B57\u6BB5\u540D</label>
                <input class="input" id="u-custom-field" type="text" placeholder="file" value="${i(s.custom_file_field||"file")}">
              </div>
              <div class="field">
                <label for="u-custom-path">JSON \u8DEF\u5F84\u63D0\u53D6\u5668</label>
                <input class="input" id="u-custom-path" type="text" placeholder="0.src \u6216 data.url" value="${i(s.custom_response_path||"0.src")}">
              </div>
              <div class="field span-2">
                <label for="u-custom-prefix">URL \u524D\u7F00\uFF08\u8FD4\u56DE\u76F8\u5BF9\u8DEF\u5F84\u65F6\u62FC\u63A5\uFF09</label>
                <input class="input" id="u-custom-prefix" type="text" placeholder="https://img.example.com" value="${i(s.custom_url_prefix||"")}">
              </div>
              <div class="field span-2">
                <label for="u-custom-headers">\u81EA\u5B9A\u4E49\u8BF7\u6C42\u5934 JSON</label>
                <textarea class="textarea textarea-mono" id="u-custom-headers" rows="3">${i(l)}</textarea>
              </div>
            </div>

            <div class="settings-grid mode-panel" data-mode="cloudflare_r2">
              <div class="field">
                <label for="u-r2-account">Account ID</label>
                <input class="input" id="u-r2-account" type="text" value="${i(s.r2_account_id||"")}">
              </div>
              <div class="field">
                <label for="u-r2-bucket">Bucket \u540D\u79F0</label>
                <input class="input" id="u-r2-bucket" type="text" value="${i(s.r2_bucket||"")}">
              </div>
              <div class="field">
                <label for="u-r2-access-key">Access Key ID</label>
                <input class="input" id="u-r2-access-key" type="text" value="${i(s.r2_access_key_id||"")}">
              </div>
              <div class="field">
                <label for="u-r2-secret-key">Secret Access Key</label>
                <input class="input" id="u-r2-secret-key" type="password" placeholder="${Ee}" value="${i(s.r2_secret_access_key||"")}">
              </div>
              <div class="field">
                <label for="u-r2-public-url">\u516C\u5F00\u8BBF\u95EE Base URL</label>
                <input class="input" id="u-r2-public-url" type="url" placeholder="https://img.saulchen.com" value="${i(s.r2_public_base_url||"")}">
              </div>
              <div class="field">
                <label for="u-r2-prefix">\u5BF9\u8C61\u952E\u524D\u7F00</label>
                <input class="input" id="u-r2-prefix" type="text" placeholder="blog" value="${i(s.r2_prefix||"blog")}">
              </div>
            </div>

            <div class="mode-panel field-hint" data-mode="disabled">
              \u5DF2\u7981\u7528\u540E\u53F0\u56FE\u7247\u4E0A\u4F20\uFF0C\u4F60\u4ECD\u53EF\u5728 Typst \u6587\u7AE0\u4E2D\u624B\u52A8\u4F7F\u7528 <code>#pic("https://...")</code> \u63D2\u5165\u5916\u90E8\u56FE\u7247\u94FE\u63A5\u3002
            </div>

            <div id="test-uploader-result"></div>
          </div>
        </section>

        <section class="panel settings-section">
          <div class="panel-header">Giscus \u8BC4\u8BBA\u914D\u7F6E\uFF08\u53EF\u9009\uFF09</div>
          <div class="panel-body">
            <p class="field-hint" style="margin:0 0 14px;">\u586B\u5199 GitHub Discussions \u7684 Giscus \u53C2\u6570\u540E\uFF0C\u516C\u5F00\u6587\u7AE0\u5E95\u90E8\u5C06\u663E\u793A\u8BC4\u8BBA\u533A\u5E76\u81EA\u52A8\u540C\u6B65\u6DF1\u6D45\u4E3B\u9898\uFF1B\u7559\u7A7A\u5219\u5173\u95ED\u8BC4\u8BBA\u3002</p>
            <div class="settings-grid">
              <div class="field">
                <label for="s-giscus-repo">\u4ED3\u5E93 (repo)</label>
                <input class="input" id="s-giscus-repo" type="text" placeholder="owner/repo" value="${i(r.giscus_repo||"")}">
              </div>
              <div class="field">
                <label for="s-giscus-repo-id">\u4ED3\u5E93 ID (repo-id)</label>
                <input class="input" id="s-giscus-repo-id" type="text" placeholder="R_kgDO..." value="${i(r.giscus_repo_id||"")}">
              </div>
              <div class="field">
                <label for="s-giscus-category">\u5206\u7C7B\u540D\u79F0 (category)</label>
                <input class="input" id="s-giscus-category" type="text" placeholder="Announcements" value="${i(r.giscus_category||"")}">
              </div>
              <div class="field">
                <label for="s-giscus-category-id">\u5206\u7C7B ID (category-id)</label>
                <input class="input" id="s-giscus-category-id" type="text" placeholder="DIC_kwDO..." value="${i(r.giscus_category_id||"")}">
              </div>
            </div>
          </div>
        </section>

        <div style="display:flex;justify-content:flex-end;gap:10px;">
          <button type="submit" class="btn btn-primary" id="btn-save-settings">\u4FDD\u5B58\u8BBE\u7F6E</button>
        </div>
      </form>

      <hr class="security-divider">

      <div id="account-security-section">
        <section class="panel settings-section">
          <div class="panel-header">
            <span>\u8D26\u53F7\u5B89\u5168\u4E0E\u4F1A\u8BDD\u7BA1\u7406</span>
            <button type="button" class="btn btn-sm btn-danger" id="btn-revoke-other-sessions" disabled>\u4E0B\u7EBF\u5176\u4ED6\u8BBE\u5907</button>
          </div>
          <div class="panel-body">
            <div style="font-size:12.5px;font-weight:600;color:var(--admin-text-secondary);margin-bottom:8px;">\u5F53\u524D\u6D3B\u8DC3\u4F1A\u8BDD</div>
            <div id="sessions-list-slot" class="field-hint">\u6B63\u5728\u52A0\u8F7D\u4F1A\u8BDD\u5217\u8868\u2026</div>
          </div>
        </section>

        <section class="panel settings-section">
          <div class="panel-header">\u4FEE\u6539\u7BA1\u7406\u5458\u5BC6\u7801</div>
          <div class="panel-body" id="password-section-slot">
            <div class="field-hint">\u6B63\u5728\u68C0\u6D4B\u8D26\u53F7\u914D\u7F6E\u2026</div>
          </div>
        </section>
      </div>
    `;let u=e.querySelector("#u-mode"),p=()=>{let m=u.value;e.querySelectorAll(".mode-panel").forEach(M=>{M.style.display=M.getAttribute("data-mode")===m?"":"none"})};u.addEventListener("change",p),p(),e.querySelector("#btn-test-uploader").addEventListener("click",async()=>{let m=e.querySelector("#btn-test-uploader"),M=e.querySelector("#test-uploader-result");m.disabled=!0,m.textContent="\u68C0\u6D4B\u4E2D\u2026",M.innerHTML="";try{let{uploader_config:g}=L(),_=await A("/api/admin/settings/test-uploader",{method:"POST",json:{uploader_config:g}});M.innerHTML=`<div class="test-result ${_.ok?"is-ok":"is-fail"}">${i(_.message||(_.ok?"\u8FDE\u901A\u6027\u6B63\u5E38":"\u8FDE\u63A5\u5931\u8D25"))}${_.status?` (HTTP ${i(_.status)})`:""}</div>`}catch(g){M.innerHTML=`<div class="test-result is-fail">\u6D4B\u8BD5\u5931\u8D25\uFF1A${i(g.message)}</div>`}finally{m.disabled=!1,m.textContent="\u6D4B\u8BD5\u8FDE\u901A\u6027"}}),e.querySelector("#settings-form").addEventListener("submit",async m=>{m.preventDefault();let M=e.querySelector("#btn-save-settings");M.disabled=!0;try{let g=L();await A("/api/admin/settings",{method:"PUT",json:g}),E("\u8BBE\u7F6E\u5DF2\u4FDD\u5B58","success"),We()}catch(g){E(`\u4FDD\u5B58\u5931\u8D25\uFF1A${g.message}`,"error"),M.disabled=!1}});let d=e.querySelector("#sessions-list-slot"),h=e.querySelector("#password-section-slot"),x=e.querySelector("#btn-revoke-other-sessions");async function k(){if(!(!d||!h))try{let m=await A("/api/admin/account/sessions"),M=Array.isArray(m?.sessions)?m.sessions:[],g=M.filter(_=>!_.is_current).length;if(x&&(x.disabled=g===0),M.length?d.innerHTML=`
            <ul class="session-list">
              ${M.map(_=>`
                <li class="session-item">
                  <div class="session-item-main">
                    <code>${i(_.id_prefix||"session")}\u2026</code>
                    ${_.is_current?'<span class="status-badge status-published">\u5F53\u524D\u8BBE\u5907</span>':'<span class="mini-badge mini-badge-page">\u5176\u4ED6\u8BBE\u5907</span>'}
                  </div>
                  <div class="session-item-meta">
                    \u767B\u5F55\uFF1A${i(J(_.created_at))} \xB7 \u8FC7\u671F\uFF1A${i(J(_.expires_at))}
                  </div>
                </li>
              `).join("")}
            </ul>
          `:d.innerHTML='<div class="field-hint">\u6682\u65E0\u6D3B\u8DC3\u4F1A\u8BDD\u8BB0\u5F55\u3002</div>',m?.password_managed_by_env)h.innerHTML=`
            <div class="info-banner">
              \u5F53\u524D\u7BA1\u7406\u5458\u5BC6\u7801\u7531\u73AF\u5883\u53D8\u91CF\uFF08<code>ADMIN_PASSWORD</code> \u6216 <code>ADMIN_PASSWORD_HASH</code>\uFF09\u63A5\u7BA1\uFF0C\u65E0\u6CD5\u5728\u7F51\u9875\u540E\u53F0\u76F4\u63A5\u4FEE\u6539\u3002\u5982\u9700\u66F4\u6362\u5BC6\u7801\uFF0C\u8BF7\u66F4\u65B0\u670D\u52A1\u5668\u73AF\u5883\u53D8\u91CF\u5E76\u91CD\u542F TyPress \u670D\u52A1\u3002
            </div>
          `;else{h.innerHTML=`
            <form id="password-change-form" class="settings-grid">
              <div class="field span-2" style="max-width:380px;">
                <label for="pw-current">\u5F53\u524D\u5BC6\u7801</label>
                <input class="input" id="pw-current" type="password" autocomplete="current-password" required>
              </div>
              <div class="field">
                <label for="pw-new">\u65B0\u5BC6\u7801\uFF08\u81F3\u5C11 8 \u4F4D\uFF09</label>
                <input class="input" id="pw-new" type="password" autocomplete="new-password" minlength="8" required>
              </div>
              <div class="field">
                <label for="pw-confirm">\u786E\u8BA4\u65B0\u5BC6\u7801</label>
                <input class="input" id="pw-confirm" type="password" autocomplete="new-password" minlength="8" required>
              </div>
              <div class="span-2" style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;">
                <label class="checkbox-label">
                  <input type="checkbox" id="pw-revoke-others" checked>
                  \u4FEE\u6539\u5BC6\u7801\u540E\u540C\u65F6\u4E0B\u7EBF\u5176\u4ED6\u8BBE\u5907
                </label>
                <button type="submit" class="btn btn-primary" id="btn-change-password">\u4FEE\u6539\u5BC6\u7801</button>
              </div>
            </form>
          `;let _=h.querySelector("#password-change-form");_?.addEventListener("submit",async f=>{f.preventDefault();let S=h.querySelector("#pw-current").value,q=h.querySelector("#pw-new").value,B=h.querySelector("#pw-confirm").value,K=h.querySelector("#pw-revoke-others").checked;if(q.length<8){E("\u65B0\u5BC6\u7801\u957F\u5EA6\u81F3\u5C11\u4E3A 8 \u4F4D","error");return}if(q!==B){E("\u4E24\u6B21\u8F93\u5165\u7684\u65B0\u5BC6\u7801\u4E0D\u4E00\u81F4","error");return}let H=h.querySelector("#btn-change-password");H.disabled=!0,H.textContent="\u63D0\u4EA4\u4E2D\u2026";try{await A("/api/admin/account/password",{method:"PUT",json:{current_password:S,new_password:q,revoke_other_sessions:K}}),_.reset(),h.querySelector("#pw-revoke-others").checked=!0,E("\u7BA1\u7406\u5458\u5BC6\u7801\u5DF2\u66F4\u65B0","success"),k()}catch(j){E(`\u4FEE\u6539\u5BC6\u7801\u5931\u8D25\uFF1A${j.message}`,"error")}finally{H.disabled=!1,H.textContent="\u4FEE\u6539\u5BC6\u7801"}})}}catch(m){m.message!=="Unauthorized"&&(d.innerHTML=`<div style="color:var(--admin-danger);">\u52A0\u8F7D\u4F1A\u8BDD\u4FE1\u606F\u5931\u8D25\uFF1A${i(m.message)}</div>`,h.innerHTML=`<div style="color:var(--admin-danger);">\u65E0\u6CD5\u68C0\u6D4B\u5BC6\u7801\u914D\u7F6E\uFF1A${i(m.message)}</div>`)}}x?.addEventListener("click",async()=>{if(window.confirm("\u786E\u5B9A\u4E0B\u7EBF\u9664\u5F53\u524D\u8BBE\u5907\u5916\u7684\u6240\u6709\u5176\u4ED6\u767B\u5F55\u4F1A\u8BDD\uFF1F")){x.disabled=!0;try{let m=await A("/api/admin/account/sessions/others",{method:"DELETE"});E(`\u5DF2\u4E0B\u7EBF ${m?.revoked??0} \u4E2A\u5176\u4ED6\u8BBE\u5907\u4F1A\u8BDD`,"success"),await k()}catch(m){E(`\u64CD\u4F5C\u5931\u8D25\uFF1A${m.message}`,"error"),x.disabled=!1}}}),await k()}catch(r){r.message!=="Unauthorized"&&(e.innerHTML=`<div style="color:var(--admin-danger);">\u52A0\u8F7D\u8BBE\u7F6E\u5931\u8D25\uFF1A${i(r.message)}</div>`)}}async function Ge(){if(!a.user){Le();return}let t=window.location.hash||"#/posts";if(a.lastHash=t,t==="#/posts/new"){await ze(null);return}let e=t.match(/^#\/posts\/([^/]+)$/);if(e){await ze(decodeURIComponent(e[1]));return}if(t==="#/template"){await ct();return}if(t==="#/settings"){await We();return}await lt()}ae.onRoute=Ge;ae.onLogin=Le;async function wt(){window.addEventListener("beforeunload",t=>{a.dirty&&(t.preventDefault(),t.returnValue="")}),window.addEventListener("hashchange",()=>{let t=window.location.hash||"#/posts";if(t!==a.lastHash){if(a.dirty){if(!window.confirm("\u5F53\u524D\u6709\u672A\u4FDD\u5B58\u7684\u66F4\u6539\uFF0C\u786E\u5B9A\u8981\u79BB\u5F00\u5417\uFF1F")){window.history.replaceState(null,"",a.lastHash);return}a.dirty=!1}a.lastHash=t,Ge()}});try{let t=await A("/api/auth/me");if(t&&t.authenticated!==!1&&t.username){a.user={username:t.username},a.csrfToken=t.csrf_token||null,await Ge();return}}catch{}Le()}wt();
