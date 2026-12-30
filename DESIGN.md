# TyPress 项目设计文档

> **TyPress**（*Typst + Press*）—— 基于 **Rust + 内嵌 Typst 0.15.1** 的自建动态博客与个人出版服务。

---

## 1. 项目概述与命名

### 1.1 命名释义
* **项目名称**：**TyPress**（包名 / 二进制名：`typress`）
* **含义**：结合 *Typst*（现代标记排版引擎）与 *Press*（出版 / 印刷 / 博客平台），寓意“用 Typst 写作，一键出版为网页与 PDF”。
* **备选名称**（如需更名）：`TypMark`、`Typlog`、`FolioTyp`。

### 1.2 核心设计原则
1. **写时编译，读时直出**：文章只在保存、发布或全局模板更新时编译一次并缓存 HTML；读者端直接读取 SQLite 缓存，低延迟、低 CPU 占用。
2. **HTML 零图片带宽**：所有博客配图托管于外部 Cloudflare 图床（默认对接 `https://img.saulchen.com`），HTML 导出直接生成原生 `<img>` 标签，Typst 编译期不联网、不将图片转为 Base64。
3. **一稿两用（HTML + PDF）**：同一份 `.typ` 源码同时支持高质量 Web 阅读（原生 MathML 公式）与可下载的排版 PDF（PDF 导出时按白名单安全拉取并缓存配图）。
4. **单二进制 + 单目录持久化**：Rust 单体服务内嵌 Typst 0.15.1 与前端静态资源（`rust-embed`），所有运行状态收敛于 `/data` 目录，备份迁移只需打包一个目录。
5. **零 Node.js 构建链**：管理后台采用原生 ES Modules + CodeMirror 6（CDN 动态加载，离线自动降级为增强型 `<textarea>`），单次 `cargo build` 完成全部构建。

### 1.3 功能边界

| 类别 | MVP 包含功能 | 暂不包含（非目标） |
| :--- | :--- | :--- |
| **内容管理** | 文章 CRUD、草稿/发布状态、Slug 管理、标签与分类筛选、搜索 | 多用户/多租户、协作编辑、文章历史 diff |
| **写作与预览** | 分屏实时 HTML 预览（300ms 防抖）、报错文件与行号高亮、即时 PDF 预览 | 富文本所见即所得（WYSIWYG）编辑器 |
| **读者端** | 首页分页、文章详情 + 吸顶 TOC、归档时间线、标签页、RSS 2.0、浅/深色主题 | 评论系统、点赞/打赏、会员付费、全文检索引擎 |
| **模板与样式** | 后台在线编辑全局 Typst 模板与自定义 CSS、试编译校验、版本历史与一键回滚、批量重编 | 可视化拖拽建站、多套主题市场 |
| **图床集成** | 手动粘贴 `#pic("URL")`、后台粘贴/拖拽图片经后端代理上传至 Cloudflare 图床 | 本地长期托管博客配图 |
| **部署运维** | 多阶段 `Dockerfile`、`docker-compose.yml`、`/healthz` 健康检查 | Kubernetes 集群编排、分布式数据库 |

---

## 2. 总体架构与技术栈

### 2.1 系统架构图

```mermaid
flowchart LR
    subgraph Client["浏览器"]
        Reader["读者端 (SSR HTML / RSS / PDF)"]
        AdminUI["Web 管理后台 (零 Node.js SPA)"]
    end

    subgraph Server["TyPress 单体服务 (Rust / Axum 0.8)"]
        Router["HTTP 路由 & 会话/CSRF 中间件"]
        SSR["Askama SSR 模板引擎"]
        Engine["TypstEngine (内嵌 typst 0.15.1)"]
        Uploader["Cloudflare 图床上传代理"]
        Cache["PDF / 远程图缓存管理器"]
    end

    subgraph Storage["持久化目录 (/data)"]
        DB[("SQLite (WAL 模式)")]
        PkgCache["typst-packages 缓存"]
        PdfCache["pdf-cache"]
        ImgCache["img-cache (LRU <= 200MB)"]
    end

    CF["Cloudflare 图床\nhttps://img.saulchen.com"]

    Reader --> Router --> SSR --> DB
    Reader -- "下载 PDF" --> Cache --> Engine
    AdminUI -- "防抖预览 / 保存" --> Router --> Engine
    AdminUI -- "粘贴/拖拽上传" --> Uploader --> CF
    Engine --> PkgCache
    Engine -- "仅 PDF 模式按需拉图" --> Cache
    Cache -. "SSRF 白名单校验" .-> CF
```

### 2.2 技术栈与实测依赖说明

| 模块 | 选型与版本 | 关键工程说明 |
| :--- | :--- | :--- |
| **Web 框架** | `axum = "0.8"`（启用 `multipart`） | **注意**：Axum 0.8 路由参数使用 `{slug}` / `{id}` / `{version}`，不可使用 `:param` 旧语法 |
| **异步运行时** | `tokio = "1"`（`full`） | 配合 `spawn_blocking` 与 `Semaphore` 隔离 CPU 密集的 Typst 编译 |
| **中间件** | `tower = "0.5"`, `tower-http = "0.6"` | 请求追踪（`trace`）、Gzip 压缩、请求体大小限制 |
| **数据库** | `sqlx = "0.8"`（`runtime-tokio`, `sqlite`, `migrate`） | 使用运行时 `sqlx::query` / `query_as`，避免编译期强依赖 `DATABASE_URL` |
| **SSR 模板** | `askama = "0.13"` | 编译期类型检查，手动渲染为 `axum::response::Html` 规避扩展包版本耦合 |
| **静态资源嵌入** | `rust-embed = "8"`, `mime_guess = "2"` | 将 `static/` 打包进二进制文件 |
| **Typst 引擎** | `typst = "=0.15.1"`, `typst-html = "=0.15.1"`, `typst-pdf = "=0.15.1"`, `typst-kit = "=0.15.1"` | 锁定精确版本 `=0.15.1`（见下方实测特征说明） |
| **HTTP 客户端** | `reqwest = "0.12"`（`default-features = false`, `rustls-tls`, `json`, `multipart`） | 纯 Rust TLS，Docker 无需安装 OpenSSL 开发包 |
| **安全与加密** | `argon2 = "0.5"`, `rand = "0.8"`, `sha2 = "0.10"`, `hmac = "0.12"`, `hex = "0.4"`, `base64 = "0.22"` | Argon2id 密码哈希、Session 哈希存储、R2 AWS SigV4 签名 |
| **工具库** | `serde`, `serde_json`, `chrono`, `regex`, `url`, `thiserror`, `anyhow`, `tracing`, `tracing-subscriber`, `dotenvy` | 序列化、时间处理、正则、URL 校验、结构化日志 |

> **Typst 0.15.1 实测依赖特征备忘（已核对 crates.io 源码）**：
> * `typst-kit = "=0.15.1"` 的真实 feature 名称为：
>   * `embedded-fonts`（内置基础字体，来自 `typst-assets`）
>   * `scan-fonts`（扫描系统字体，依赖 `fontdb` 与 `dirs`）
>   * `system-packages`（本地/Universe 包缓存，依赖 `dirs` 与 `universe-packages`）
>   * `datetime`（可选，用于系统日期支持）
>   * **避免启用** `system-downloader`（其在 Linux 上会引入 `native-tls` + `openssl` 编译依赖）。
> * 字体管理使用 `typst_kit::fonts::FontStore`（支持 `push` / `extend` / `book()` / `font(index)`）。
> * HTML 导出需通过 `Library::builder().with_features([Feature::Html].into_iter().collect()).build()` 显式开启 `Feature::Html`。

---

## 3. 核心子系统设计

### 3.1 内嵌 Typst 0.15.1 编译引擎（`src/typst_engine/`）

#### 核心抽象：`TypstEngine`
在服务启动时初始化一次并放入 `Arc<AppState>` 全局复用，避免每次请求重复扫描字体与构建标准库：
* `font_store: Arc<FontStore>`（启动时加载 `embedded-fonts` 与系统/中文字体）
* `library: Arc<Library>`（开启 `Feature::Html`）
* `compile_semaphore: Arc<Semaphore>`（默认最大并发数 `MAX_CONCURRENT_COMPILES=2`）
* `pdf_cache_dir: PathBuf` / `img_cache_dir: PathBuf` / `packages_dir: PathBuf`
* `http_client: reqwest::Client`

#### 内存虚拟文件系统：`BlogWorld`（实现 `typst::World`）
编译完全在内存虚拟路径中进行，天然实现文件沙箱隔离：

| 虚拟路径 | 用途 | 说明 |
| :--- | :--- | :--- |
| `/template.typ` | 当前生效的全局 Typst 模板 | 从数据库读取或由后台预览传入 |
| `/main.typ` | 文章编译入口 | 固定在顶部拼接 `#import "/template.typ": *\n` + 文章正文 |
| `/_remote/manifest.json` | 远程图床 URL → 虚拟路径映射 | HTML 模式为空对象 `{}`；PDF 模式填入已拉取图片映射 |
| `/_remote/<sha256>.<ext>` | PDF 渲染时注入的远程图片字节 | 仅 PDF 编译时存在 |
| `@preview/...` | 可选的 Typst Universe 包缓存 | 严格限定在 `/data/typst-packages` 内只读访问 |
| 其他任意路径 | 拒绝访问 | 统一返回 `Err(FileError::NotFound(...))`，杜绝路径穿越 |

#### 诊断行号修正
由于 `/main.typ` 顶部自动拼接了 `MAIN_HEADER_LINES = 1` 行（`#import "/template.typ": *\n`），返回给管理后台编辑器的诊断信息需做修正：
* 来源为 `/main.typ`：报告 `file: "post.typ"`，并将 `line` 减 `1`（最小为 `1`），与编辑器行号严格对齐。
* 来源为 `/template.typ`：报告 `file: "template.typ"`，保留原始行号，方便用户判断错误在正文还是全局模板。

#### HTML 后处理（`html_post.rs`）
`typst_html::html(&doc, &HtmlOptions::default())` 输出完整 HTML 文档后执行：
1. 提取 `<head>` 中的 `<style>...</style>`（若有）与 `<body>...</body>` 内部片段。
2. 扫描 `<h1>`～`<h4>` 标签：若无 `id` 属性，则生成唯一且确定性的锚点 ID（如 `h-intro`、`h-math-code`，冲突时追加 `-2`、`-3`）。
3. 同步提取结构化目录 `Vec<TocItem { level, id, text }>` 并序列化为 `toc_json` 存入数据库。

#### 并发与性能保障
* 编译逻辑统一放入 `tokio::task::spawn_blocking`，并通过 `Semaphore` 限流，防止密集预览或 PDF 编译拖垮读者端请求。
* 缓存哈希：`content_hash = SHA256(source_typ + "\n---tpl---\n" + template_version)`，同时用于 PDF 文件缓存命名与 HTTP `ETag`。

---

### 3.2 全局 Typst 模板与双目标（HTML / PDF）规范

默认模板（`templates/default_global.typ`）同时兼容 `html` 与 `paged`（PDF）两个目标，包含三个核心宏：

```typst
// 1. 图床图片宏：HTML 零带宽外链 <img>，PDF 读取 /_remote/manifest.json 内嵌真图或优雅降级
#let pic(url, alt: "", caption: none, width: auto) = context {
  if target() == "html" {
    html.elem("figure", attrs: (class: "typ-figure"), {
      html.elem("img", attrs: (
        src: url,
        alt: alt,
        loading: "lazy",
        decoding: "async",
      ))
      if caption != none {
        html.elem("figcaption", caption)
      }
    })
  } else {
    let manifest = json("/_remote/manifest.json")
    if url in manifest {
      let local_path = manifest.at(url)
      let img_el = if width == auto {
        image(local_path, width: 100%)
      } else {
        image(local_path, width: width)
      }
      if caption != none { figure(img_el, caption: caption) } else { align(center, img_el) }
    } else {
      block(width: 100%, inset: 10pt, radius: 4pt, stroke: 0.6pt + luma(180), fill: luma(248))[
        #text(size: 8.5pt, fill: luma(90))[
          *Image:* #(if alt != "" { alt } else { url }) \
          #text(size: 7.5pt, fill: luma(130))[#url]
        ]
      ]
    }
  }
}

// 2. 提示框宏：kind 支持 "note" | "tip" | "warning" | "important"
#let callout(kind: "note", title: none, body) = context {
  let label = if title != none { title } else if kind == "tip" { "Tip" }
    else if kind == "warning" { "Warning" } else if kind == "important" { "Important" }
    else { "Note" }
  if target() == "html" {
    html.elem("aside", attrs: (class: "typ-callout typ-callout-" + kind), {
      html.elem("div", attrs: (class: "typ-callout-title"), label)
      html.elem("div", attrs: (class: "typ-callout-body"), body)
    })
  } else {
    let accent = if kind == "tip" { rgb("#0f766e") }
      else if kind == "warning" { rgb("#b45309") }
      else if kind == "important" { rgb("#b91c1c") }
      else { rgb("#2563eb") }
    let bg = if kind == "tip" { rgb("#f0fdfa") }
      else if kind == "warning" { rgb("#fffbeb") }
      else if kind == "important" { rgb("#fef2f2") }
      else { rgb("#eff6ff") }
    block(width: 100%, inset: (x: 12pt, y: 10pt), radius: (right: 4pt),
          fill: bg, stroke: (left: 3pt + accent), breakable: true)[
      #text(weight: "bold", fill: accent)[#label]
      #v(4pt)
      #body
    ]
  }
}

// 3. 矢量图表封装：HTML 模式渲染为内联 SVG，PDF 模式保持原生矢量
#let frame(body) = context {
  if target() == "html" {
    html.elem("div", attrs: (class: "typ-frame"), html.frame(body))
  } else {
    body
  }
}

// 中文字体回退链与 PDF 专属页面规则（避免在 HTML 导出模式下触发页面属性警告）
#set text(
  font: ("Libertinus Serif", "Noto Serif CJK SC", "Source Han Serif SC", "Microsoft YaHei", "SimSun"),
  lang: "zh",
)

#show: doc => context if target() == "paged" {
  set page(paper: "a4", margin: (x: 2.2cm, y: 2.4cm), numbering: "1 / 1")
  set par(leading: 0.72em, justify: true)
  set text(size: 10.5pt)
  show raw.where(block: true): block.with(
    fill: luma(246), inset: 10pt, radius: 4pt, width: 100%, stroke: 0.5pt + luma(222),
  )
  show link: set text(fill: rgb("#1d4ed8"))
  doc
} else {
  doc
}
```

#### 全局模板防改坏与版本机制
* **试编译校验**：保存新模板前先用最小测试正文执行一次 HTML 编译；存在编译错误则拒绝入库并返回精确诊断信息。
* **单调递增版本号**：每次保存（包括“回滚到 vN”）都会**插入一条新记录**并生成更大的 `version` 号，保证所有文章的 `content_hash` 一定变化、缓存不会产生版本碰撞。
* **后台异步重编**：用户勾选“重编全部已发布文章”时，触发后台 Tokio 任务逐篇重编；失败的文章保留旧 `rendered_html` 缓存并在管理后台记录错误信息，绝不导致前台白屏。

---

### 3.3 Cloudflare 图床集成（`src/uploader/`）

#### 已核实的线上图床信息
通过 Cloudflare 核实，`https://img.saulchen.com/` 部署于 Cloudflare Pages：
* **项目名**：`cloudflare-imgbed`（`cloudflare-imgbed-66f.pages.dev`）
* **绑定资源**：KV `img_url`、R2 `img_r2`
* **鉴权环境变量**：`AUTH_CODE` / `BASIC_USER` / `BASIC_PASS`
* **上传接口约定**：
  * `POST https://img.saulchen.com/upload`（`multipart/form-data`，文件字段 `file`）
  * 鉴权：`?authCode=<AUTH_CODE>` 或 `Authorization: Bearer <API_TOKEN>`
  * 可选查询参数：`uploadChannel`、`uploadFolder`
  * 响应格式：兼容数组 `[{"src": "/file/xxx.png"}]` 与对象 `{"src": "..."}`；若 `src` 为相对路径则自动拼接 `base_url`

> 安全约束：任何 `AUTH_CODE` / `API_TOKEN` 绝不硬编码入源码，仅通过环境变量或管理后台设置持久化到 SQLite。

#### 双模式与 4 种上传适配器
* **使用方式**：
  1. 手动粘贴外链：直接在 `.typ` 中书写 `#pic("https://img.saulchen.com/file/...")`。
  2. 后台粘贴 / 拖拽上传：前端将文件提交至本服务 `POST /api/admin/upload-image`，由 Rust 后端代理转发至图床（**隐藏密钥、避免浏览器 CORS**），成功后自动在光标处插入 `#pic("<url>", alt: "<filename>")`。
* **适配器模式（`UploaderMode`）**：
  1. `cloudflare_imgbed`（**默认**，预填 `base_url = "https://img.saulchen.com"`、`upload_path = "/upload"`、`upload_folder = "blog"`）
  2. `custom_http`（自定义 Endpoint、文件字段名、请求头、点路径 JSON 提取器如 `0.src` / `data.url`、URL 前缀）
  3. `cloudflare_r2`（纯 Rust AWS Signature V4 直传 S3 兼容接口，按 `{prefix}/{yyyy}/{mm}/{hash16}.{ext}` 归档）
  4. `disabled`（纯外链模式，关闭上传接口）
* **密钥脱敏策略**：`GET /api/admin/settings` 返回时将 `auth_code`、`api_token`、`r2_secret_access_key` 及自定义请求头值脱敏为 `"••••••••"`；`PUT` 保存时若字段为空或包含 `"••••"`，自动保留数据库中的原值。

---

### 3.4 一稿两用 PDF 导出与 SSRF 防护

* **缓存策略**：
  * PDF 落盘路径：`/data/pdf-cache/{slug}-{content_hash}.pdf`。
  * 响应携带 `ETag: "{content_hash}"`，支持 `If-None-Match` 返回 `304 Not Modified`。
  * 文章修改、删除或重命名 `slug` 时自动清理旧缓存文件。
* **远程图片拉取 SSRF 防护规则（`remote_images.rs`）**：
  1. 仅扫描 `#pic("https://...")` 匹配到的 URL，强制要求 `https://` 协议。
  2. 主机名必须命中 `pdf_allowed_image_hosts` 白名单（默认 `img.saulchen.com`，支持精确匹配、子域名及 `*.` 通配）。
  3. 通过 DNS 解析检查目标 IP，严格拦截回环（`127.0.0.0/8`, `::1`）、RFC1918 私网、链路本地（`169.254.0.0/16`, `fe80::/10`）、CGNAT（`100.64.0.0/10`）、组播、未指定、IPv6 ULA（`fc00::/7`）及 IPv4-mapped IPv6 中的私有地址。
  4. 限制：单篇最多 30 张图、单图上限 10MB、单次请求超时 5 秒。
  5. 磁盘缓存：`/data/img-cache/{sha256}.{ext}`，总容量超过 200MB 时按修改时间 LRU 淘汰至 100MB。
  6. 任一图片被拦截或拉取失败时记录日志并优雅降级为占位框，绝不阻塞 PDF 生成。

---

### 3.5 单管理员鉴权与安全模型

* **密码存储**：使用 **Argon2id** 哈希；支持通过 `ADMIN_PASSWORD_HASH` 或 `ADMIN_PASSWORD` 环境变量配置；若两者均未提供且数据库无记录，首次启动自动生成 16 位随机密码并仅在日志中输出一次。
* **会话管理**：生成 32 字节加密随机 token（Base64URL 无填充），数据库仅存 `SHA-256(token)`；Cookie 配置 `HttpOnly; SameSite=Lax; Path=/`（HTTPS 部署开启 `COOKIE_SECURE=true` 时附加 `Secure`）。
* **CSRF 防护**：所有 `/api/admin/*` 非 `GET/HEAD/OPTIONS` 写请求强制校验 `X-Requested-With: typress` 请求头。
* **XSS 与输出安全**：Askama 前台模板默认自动转义元数据与标题；仅已编译的受信任 `rendered_html` 原样输出（单管理员自用模型）。

---

## 4. 数据库设计（SQLite WAL）

### 4.1 实体关系图

```mermaid
erDiagram
    POSTS ||--o{ POST_TAGS : has
    TAGS  ||--o{ POST_TAGS : labels
    TEMPLATES ||--o{ POSTS : "compiled_with (version)"

    POSTS {
        integer id PK
        text slug UK
        text title
        text summary
        text source_typ
        text rendered_html
        text toc_json
        text status "draft | published"
        integer allow_pdf "0 | 1"
        integer template_version
        text content_hash
        text published_at
        text created_at
        text updated_at
    }
    TAGS {
        integer id PK
        text name UK
        text slug UK
    }
    POST_TAGS {
        integer post_id PK,FK
        integer tag_id PK,FK
    }
    TEMPLATES {
        integer version PK
        text typst_code
        text custom_css
        text note
        integer is_active "0 | 1"
        text created_at
    }
    SETTINGS {
        text key PK
        text value
        text updated_at
    }
    SESSIONS {
        text token_hash PK
        text expires_at
        text created_at
    }
```

### 4.2 初始化建表 SQL（`migrations/0001_init.sql`）

```sql
CREATE TABLE IF NOT EXISTS posts (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    slug             TEXT    NOT NULL UNIQUE,
    title            TEXT    NOT NULL,
    summary          TEXT    NOT NULL DEFAULT '',
    source_typ       TEXT    NOT NULL,
    rendered_html    TEXT    NOT NULL DEFAULT '',
    toc_json         TEXT    NOT NULL DEFAULT '[]',
    status           TEXT    NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'published')),
    allow_pdf        INTEGER NOT NULL DEFAULT 1,
    template_version INTEGER NOT NULL DEFAULT 0,
    content_hash     TEXT    NOT NULL DEFAULT '',
    published_at     TEXT,
    created_at       TEXT    NOT NULL,
    updated_at       TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_posts_status_pub
    ON posts (status, published_at DESC);

CREATE TABLE IF NOT EXISTS tags (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    slug TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS post_tags (
    post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
    tag_id  INTEGER NOT NULL REFERENCES tags(id)  ON DELETE CASCADE,
    PRIMARY KEY (post_id, tag_id)
);

CREATE INDEX IF NOT EXISTS idx_post_tags_tag
    ON post_tags (tag_id);

CREATE TABLE IF NOT EXISTS templates (
    version    INTEGER PRIMARY KEY AUTOINCREMENT,
    typst_code TEXT    NOT NULL,
    custom_css TEXT    NOT NULL DEFAULT '',
    note       TEXT    NOT NULL DEFAULT '',
    is_active  INTEGER NOT NULL DEFAULT 0,
    created_at TEXT    NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sessions_expires
    ON sessions (expires_at);
```

### 4.3 首启幂等 Seed 数据
1. `templates`：写入 `v1` 默认全局 Typst 模板与自定义 CSS。
2. `settings`：`site_title`（`TyPress`）、`site_subtitle`、`site_url`、`author_name`、`pdf_allowed_image_hosts`（`img.saulchen.com`）、`uploader_config`（JSON，默认 `cloudflare_imgbed` + `https://img.saulchen.com`）。
3. `posts`：若表为空，自动编译并发布一篇欢迎示例文章（演示标题、MathML 公式、代码块、`#callout` 与 `#pic` 用法）。

---

## 5. HTTP 路由与 REST API 规范

### 5.1 前台公开路由（SSR / Feeds / 健康检查）

| 方法与路径 | 说明 |
| :--- | :--- |
| `GET /` | 首页（已发布文章分页列表 + 标签侧栏） |
| `GET /posts/{slug}` | 文章详情页（直出 `rendered_html` + 目录 TOC + 标签 + PDF 入口） |
| `GET /posts/{slug}/pdf` | 下载/预览文章 PDF（支持 `ETag` 协商缓存） |
| `GET /archives` | 按年 / 月分组的时间线归档 |
| `GET /tags` | 标签总览与文章计数 |
| `GET /tags/{slug}` | 指定标签下的已发布文章列表 |
| `GET /rss.xml` / `GET /feed.xml` | 标准 RSS 2.0 订阅源（最新 20 篇已发布文章） |
| `GET /admin` / `GET /admin/{*path}` | 嵌入式 Web 管理后台入口 |
| `GET /static/{*path}` | 嵌入式静态资源（CSS/JS） |
| `GET /healthz` | 容器健康检查（返回 `{"status":"ok"}`） |

### 5.2 鉴权 API

| 方法与路径 | 说明 |
| :--- | :--- |
| `POST /api/auth/login` | 登录（JSON `{ username, password }`，下发 `HttpOnly` Cookie） |
| `POST /api/auth/logout` | 退出登录（删除服务端 Session 并清除 Cookie） |
| `GET /api/auth/me` | 查询当前登录状态与管理员用户名 |

### 5.3 管理后台 API（全部需 Session Cookie；写操作需 `X-Requested-With: typress`）

| 方法与路径 | 说明 |
| :--- | :--- |
| `GET /api/admin/posts` | 文章列表（支持 `?status=&tag=&q=&page=&per_page=`） |
| `GET /api/admin/posts/{id}` | 获取单篇文章详情与 Typst 源码 |
| `POST /api/admin/posts` | 新建文章并编译缓存 HTML |
| `PUT /api/admin/posts/{id}` | 更新文章、切换草稿/发布、更新标签、刷新缓存 |
| `DELETE /api/admin/posts/{id}` | 删除文章并清理对应 PDF 缓存 |
| `POST /api/admin/preview` | 分屏实时预览（不落库，返回 HTML、TOC 与精准诊断） |
| `POST /api/admin/preview/pdf` | 预览当前未保存源码的 PDF 流 |
| `GET /api/admin/template` | 获取当前生效模板、CSS 及历史版本列表（最近 50 条） |
| `PUT /api/admin/template` | 试编译校验并保存新版本，可选触发全量后台重编 |
| `POST /api/admin/template/rollback/{version}` | 基于历史版本生成新的递增版本并生效 |
| `GET /api/admin/recompile/status` | 查询全局模板变更后的批量重编进度与失败清单 |
| `POST /api/admin/upload-image` | 上传图片至 Cloudflare 图床（校验类型与大小） |
| `GET /api/admin/settings` | 读取站点信息与图床配置（密钥脱敏） |
| `PUT /api/admin/settings` | 保存站点信息与图床配置（保留未修改密钥） |
| `POST /api/admin/settings/test-uploader` | 非破坏性连通性检测 |

### 5.4 关键接口 JSON 示例

**实时预览：`POST /api/admin/preview`**
```json
// Request
{
  "title": "Demo Post",
  "source_typ": "= Hello\n$ E = m c^2 $",
  "template_code": null
}
// Response
{
  "ok": true,
  "html": "<h1 id=\"h-hello\">Hello</h1><p><math>...</math></p>",
  "toc": [{ "level": 1, "id": "h-hello", "text": "Hello" }],
  "diagnostics": [
    {
      "severity": "error",
      "file": "post.typ",
      "line": 12,
      "column": 5,
      "message": "unknown variable: foo",
      "hints": []
    }
  ]
}
```

**图床上传：`POST /api/admin/upload-image`（`multipart/form-data`，字段 `file`）**
```json
{
  "url": "https://img.saulchen.com/file/abc123.webp",
  "snippet": "#pic(\"https://img.saulchen.com/file/abc123.webp\", alt: \"abc123\")"
}
```

**模板保存：`PUT /api/admin/template`**
```json
// Request
{
  "typst_code": "...",
  "custom_css": "...",
  "note": "Adjust PDF margin",
  "recompile_all": true
}
// Response
{
  "version": 4,
  "recompile_started": true
}
```

---

## 6. 前台读者端与零 Node.js 管理后台设计

### 6.1 前台读者端（Askama SSR + `static/css/blog.css`）
* **模板文件**：`base.html`、`index.html`、`post.html`、`archives.html`、`tags.html`、`tag_detail.html`、`not_found.html`。
* **视觉与交互**：
  * 浅色 / 深色主题切换（`data-theme` 持久化至 `localStorage`）。
  * 优雅的学术阅读排版：正文最大宽度约 `72ch`，宽屏右侧吸顶 TOC 目录，MathML 公式字号与行高优化，`.typ-figure` 图片居中圆角与图注，`.typ-callout` 左侧色条提示框。
  * 注入当前激活的 `custom_css`，便于在线微调视觉样式。

### 6.2 嵌入式 Web 管理后台（`static/admin/`）
* **文件结构**：`index.html`、`admin.css`、`admin.js`（零打包工具，由 `rust-embed` 内嵌）。
* **核心视图**：
  1. **登录页**：用户名 + 密码登录。
  2. **文章列表页**：按状态（全部 / 已发布 / 草稿）、标签、关键词筛选；快速新建、编辑、跳转前台、删除。
  3. **分屏写作编辑器**：
     * 编辑器内核通过动态 ESM 加载 **CodeMirror 6**，若浏览器处于离线或 CDN 不可达环境则**自动无缝降级为支持 Tab 缩进的增强型 `<textarea>`**。
     * 300ms 防抖调用 `POST /api/admin/preview` 更新右侧实时渲染预览。
     * 底部/顶部诊断栏显示报错来源（`post.typ` / `template.typ`）、行号、列号与 hints。
     * 支持 `Ctrl+S` 快捷保存、一键新标签页预览 PDF。
     * 支持在编辑器内**直接粘贴截图或拖拽图片**上传至 Cloudflare 图床，并自动在光标位置插入 `#pic(...)`。
  4. **全局模板页**：分栏编辑 `typst_code` 与 `custom_css`，保存时填写变更备注、勾选全量重编，右侧展示历史版本列表与一键回滚按钮及重编进度。
  5. **设置页**：编辑站点标题、副标题、作者、站点 URL、PDF 图床域名白名单，以及图床上传模式切换与“测试连通性”按钮。

---

## 7. 项目目录结构、环境变量与 Docker 部署

### 7.1 推荐目录结构

```text
typress/
├── Cargo.toml
├── Dockerfile
├── docker-compose.yml
├── .env.example
├── .gitignore
├── DESIGN.md
├── README.md
├── migrations/
│   └── 0001_init.sql
├── templates/
│   ├── default_global.typ
│   ├── default_custom.css
│   ├── base.html
│   ├── index.html
│   ├── post.html
│   ├── archives.html
│   ├── tags.html
│   ├── tag_detail.html
│   └── not_found.html
├── static/
│   ├── css/
│   │   └── blog.css
│   └── admin/
│       ├── index.html
│       ├── admin.css
│       └── admin.js
└── src/
    ├── main.rs
    ├── config.rs
    ├── auth/
    │   └── mod.rs
    ├── db/
    │   ├── mod.rs
    │   ├── models.rs
    │   └── queries.rs
    ├── typst_engine/
    │   ├── mod.rs
    │   ├── world.rs
    │   ├── html_post.rs
    │   └── remote_images.rs
    ├── uploader/
    │   └── mod.rs
    └── routes/
        ├── mod.rs
        ├── public.rs
        ├── auth.rs
        ├── admin.rs
        └── static_assets.rs
```

### 7.2 环境变量清单（`.env.example`）

```env
BIND_ADDR=0.0.0.0:3000
DATA_DIR=/data

ADMIN_USERNAME=admin
# 生产环境建议使用 Argon2id 哈希（ADMIN_PASSWORD_HASH），或直接设置 ADMIN_PASSWORD
ADMIN_PASSWORD=change-me-please
# ADMIN_PASSWORD_HASH=

COOKIE_SECURE=false
SESSION_TTL_HOURS=168
MAX_CONCURRENT_COMPILES=2
MAX_UPLOAD_MB=15

# Cloudflare ImgBed 预设（留空也可在后台设置页配置）
CF_IMGBED_BASE_URL=https://img.saulchen.com
CF_IMGBED_AUTH_CODE=
# CF_IMGBED_API_TOKEN=
```

### 7.3 Docker 部署方案

**`Dockerfile`（多阶段构建要点）**
* **Builder 阶段**：`rust:1-slim-bookworm`，拷贝源码并执行 `cargo build --release`。
* **Runtime 阶段**：`debian:bookworm-slim`：
  * 安装 `ca-certificates`、`fontconfig`、`fonts-noto-cjk`、`fonts-noto-color-emoji` 并执行 `fc-cache -fv`（保证 PDF 与 `html.frame()` 内联 SVG 中的中文正常渲染）。
  * 创建非 root 用户 `typress`，创建 `/data` 并授权。
  * `VOLUME ["/data"]`、`EXPOSE 3000`。
  * `HEALTHCHECK` 探测 `http://127.0.0.1:3000/healthz`。

**`docker-compose.yml` 要点**
```yaml
services:
  typress:
    build: .
    container_name: typress
    restart: unless-stopped
    ports:
      - "3000:3000"
    env_file:
      - .env
    volumes:
      - ./data:/data
```

---

## 8. 测试验证方案与关键避坑清单

### 8.1 分层验证计划
1. **单元测试**：
   * `typst_engine`：MathML 公式导出、`#pic("https://img.saulchen.com/file/demo.png")` 生成原生 `<img src=...>` 且不含 Base64、标题 TOC 注入、语法错误诊断行号精确偏移、PDF 导出 `%PDF-` 文件头校验与无图降级。
   * `uploader`：CloudFlare-ImgBed 数组/对象响应解析、相对路径 `/file/...` 补全、脱敏字段合并保留原密钥。
   * `remote_images`：URL 提取去重、域名白名单匹配、私网/回环/保留 IPv4 & IPv6 拦截。
2. **集成测试**：
   * 未登录访问 `/api/admin/*` 返回 `401`，缺少 CSRF 头写操作返回 `403`。
   * 完整闭环：登录 → 新建/编辑/发布文章 → 实时预览 → 修改模板与回滚 → 验证前台 SSR 页面、`/rss.xml`、`/posts/{slug}/pdf`（含 `ETag` 304）。
3. **端到端冒烟测试**：
   * 使用临时 `DATA_DIR` 启动真实二进制，通过 HTTP 探测 `/healthz`、`/`、`/rss.xml`、`/admin`、登录、预览、发文、PDF 下载并清理临时目录。

### 8.2 关键工程避坑清单
1. **Axum 0.8 路径语法**：动态参数必须写成 `{slug}` / `{id}` / `{version}`，写成 `:slug` 会在启动时 panic。
2. **Typst 0.15.1 锁定版本**：因 HTML 导出仍为实验性特性，必须在 `Cargo.toml` 中精确锁定 `=0.15.1`，升级前先在独立分支验证导出兼容性。
3. **`typst-kit 0.15.1` features**：使用 `embedded-fonts`、`scan-fonts`、`system-packages`；不要开启 `system-downloader`，以免在 Linux 容器内引入 OpenSSL 编译依赖。
4. **诊断行号偏移**：向编辑器返回 `/main.typ` 诊断时，务必减去自动拼接的头部行数。
5. **PDF 中文字体**：Docker 运行镜像必须预装 `fonts-noto-cjk` 并刷新字体缓存，否则中文在 PDF 和内联 SVG 中会缺字或回退异常。
6. **图床隐私与安全**：`img.saulchen.com` 的 `AUTH_CODE` 或 `API_TOKEN` 只保留在服务端（环境变量或 SQLite），绝不下发至浏览器前端。

### 8.3 后续可选扩展路线
* 文章内链与双链索引（基于 Typst label/ref）。
* 基于 SQLite FTS5 的轻量全文搜索（支持中文分词或 bigram）。
* Cloudflare R2 自动备份 `/data/blog.db` 的定时任务。
* 接入 Giscus / Waline 等外部评论组件（按需在模板中开关）。
* 跟踪 Typst 上游 HTML 导出稳定化（如 0.16+）并平滑升级 `TypstEngine` 实现。
