use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use typst::foundations::Bytes;
use typst::utils::LazyHash;
use typst::{Feature, Library, LibraryExt};
use typst_kit::fonts::FontStore;

use super::{
    DiagnosticItem, HtmlCompileOutput, PdfCompileOutput, TocItem, compile_html_blocking,
    compile_pdf_blocking, internal_error_diag,
};

const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
const MAX_RESPONSE_FRAME_BYTES: usize = 64 * 1024 * 1024;
const WORKER_IDLE_TIMEOUT_MS: i32 = 60_000;
const MIN_RLIMIT_AS_BYTES: u64 = 1536 * 1024 * 1024;
const MAX_RECYCLE_THRESHOLD_BYTES: u64 = 256 * 1024 * 1024;
const RSS_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Serialize, Deserialize)]
enum WorkerRequest {
    Html {
        source_typ: String,
        template_code: String,
        meta_json: String,
        packages_dir: Option<PathBuf>,
        timeout_secs: u64,
    },
    Pdf {
        source_typ: String,
        template_code: String,
        meta_json: String,
        manifest_json: String,
        remote_files_b64: Vec<(String, String)>,
        packages_dir: Option<PathBuf>,
        timeout_secs: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
enum WorkerResponseMeta {
    Html {
        ok: bool,
        html: String,
        toc: Vec<TocItem>,
        diagnostics: Vec<DiagnosticItem>,
        rss_bytes: u64,
    },
    Pdf {
        ok: bool,
        diagnostics: Vec<DiagnosticItem>,
        rss_bytes: u64,
        has_pdf_frame: bool,
    },
}

fn recycle_threshold_bytes(memory_limit_mb: usize) -> u64 {
    if memory_limit_mb == 0 {
        return u64::MAX;
    }
    let limit_bytes = (memory_limit_mb as u64).saturating_mul(1024 * 1024);
    (limit_bytes / 2).min(MAX_RECYCLE_THRESHOLD_BYTES)
}

#[cfg(unix)]
fn read_proc_rss_bytes(pid: Option<u32>) -> u64 {
    let path = match pid {
        Some(p) => format!("/proc/{p}/statm"),
        None => "/proc/self/statm".to_string(),
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let Some(resident_pages) = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return 0;
    };
    // SAFETY: `sysconf(_SC_PAGESIZE)` has no preconditions and cannot cause UB.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page_size = if page_size > 0 {
        page_size as u64
    } else {
        4096
    };
    resident_pages.saturating_mul(page_size)
}

#[cfg(not(unix))]
fn read_proc_rss_bytes(_pid: Option<u32>) -> u64 {
    0
}

#[cfg(unix)]
fn read_self_vmsize_bytes() -> u64 {
    let Ok(text) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmSize:")
            && let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
        {
            return kb.saturating_mul(1024);
        }
    }
    0
}

#[cfg(unix)]
fn apply_memory_rlimit(memory_limit_mb: usize) {
    if memory_limit_mb == 0 {
        return;
    }
    let current_vmsize = read_self_vmsize_bytes();
    let limit_bytes = (memory_limit_mb as u64).saturating_mul(1024 * 1024);
    let desired = current_vmsize
        .saturating_add(limit_bytes.saturating_mul(2))
        .max(MIN_RLIMIT_AS_BYTES);

    let mut rl = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `rl` is a valid initialized `libc::rlimit` pointer.
    let rc = unsafe { libc::getrlimit(libc::RLIMIT_AS, &mut rl) };
    if rc != 0 {
        return;
    }

    let capped = if rl.rlim_max == libc::RLIM_INFINITY {
        desired
    } else {
        desired.min(rl.rlim_max)
    };
    rl.rlim_cur = capped;

    // SAFETY: `rl` is a valid `libc::rlimit` with `rlim_cur <= rlim_max`.
    let _ = unsafe { libc::setrlimit(libc::RLIMIT_AS, &rl) };
}

#[cfg(unix)]
fn wait_stdin_ready(timeout_ms: i32) -> io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` is a valid pointer to a single initialized `pollfd`.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc > 0 {
            return Ok(true);
        }
        if rc == 0 {
            return Ok(false);
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

#[cfg(not(unix))]
fn wait_stdin_ready(_timeout_ms: i32) -> io::Result<bool> {
    Ok(true)
}

fn read_frame_sync<R: Read>(reader: &mut R, max_bytes: usize) -> io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    let mut read_total = 0usize;
    while read_total < 4 {
        match reader.read(&mut len_buf[read_total..]) {
            Ok(0) => {
                if read_total == 0 {
                    return Ok(None);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated frame length",
                ));
            }
            Ok(n) => read_total += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame too large: {len} bytes"),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(buf))
}

fn write_frame_sync<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame exceeds u32 max"))?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(payload)?;
    Ok(())
}

/// Entry point for the isolated `--compile-worker` subprocess (runs before Tokio startup).
pub fn run_compile_worker_main() -> i32 {
    let memory_limit_mb = std::env::var("TYPRESS_WORKER_MEMORY_LIMIT_MB")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(384);

    let mut store = FontStore::new();
    store.extend(typst_kit::fonts::embedded());
    store.extend(typst_kit::fonts::system());
    let font_store = Arc::new(store);

    let library = Arc::new(LazyHash::new(
        Library::builder()
            .with_features([Feature::Html].into_iter().collect())
            .build(),
    ));

    #[cfg(unix)]
    apply_memory_rlimit(memory_limit_mb);

    let recycle_bytes = recycle_threshold_bytes(memory_limit_mb);
    let stdin_handle = io::stdin();
    let stdout_handle = io::stdout();
    let mut stdin = stdin_handle.lock();
    let mut stdout = stdout_handle.lock();

    loop {
        match wait_stdin_ready(WORKER_IDLE_TIMEOUT_MS) {
            Ok(true) => {}
            Ok(false) => return 0,
            Err(_) => return 1,
        }

        let req_bytes = match read_frame_sync(&mut stdin, MAX_REQUEST_BYTES) {
            Ok(Some(b)) => b,
            Ok(None) => return 0,
            Err(_) => return 1,
        };

        let Ok(req) = serde_json::from_slice::<WorkerRequest>(&req_bytes) else {
            return 1;
        };

        let (meta_bytes, pdf_bytes_opt, rss_bytes) = match req {
            WorkerRequest::Html {
                source_typ,
                template_code,
                meta_json,
                packages_dir,
                timeout_secs,
            } => {
                let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
                let lib = Arc::clone(&library);
                let fonts = Arc::clone(&font_store);
                let out = match catch_unwind(AssertUnwindSafe(|| {
                    compile_html_blocking(
                        lib,
                        fonts,
                        &source_typ,
                        &template_code,
                        meta_json,
                        packages_dir,
                        Some(deadline),
                    )
                })) {
                    Ok(o) => o,
                    Err(_) => HtmlCompileOutput {
                        ok: false,
                        html: String::new(),
                        toc: Vec::new(),
                        diagnostics: vec![internal_error_diag("compilation task panicked")],
                    },
                };
                let rss = read_proc_rss_bytes(None);
                let meta = WorkerResponseMeta::Html {
                    ok: out.ok,
                    html: out.html,
                    toc: out.toc,
                    diagnostics: out.diagnostics,
                    rss_bytes: rss,
                };
                match serde_json::to_vec(&meta) {
                    Ok(b) => (b, None, rss),
                    Err(_) => return 1,
                }
            }
            WorkerRequest::Pdf {
                source_typ,
                template_code,
                meta_json,
                manifest_json,
                remote_files_b64,
                packages_dir,
                timeout_secs,
            } => {
                let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
                let mut remote_files = HashMap::with_capacity(remote_files_b64.len());
                for (path, b64) in remote_files_b64 {
                    if let Ok(decoded) = BASE64_STANDARD.decode(b64.as_bytes()) {
                        remote_files.insert(path, Bytes::new(decoded));
                    }
                }
                let lib = Arc::clone(&library);
                let fonts = Arc::clone(&font_store);
                let out = match catch_unwind(AssertUnwindSafe(|| {
                    compile_pdf_blocking(
                        lib,
                        fonts,
                        &source_typ,
                        &template_code,
                        meta_json,
                        manifest_json,
                        remote_files,
                        packages_dir,
                        Some(deadline),
                    )
                })) {
                    Ok(o) => o,
                    Err(_) => PdfCompileOutput {
                        ok: false,
                        pdf: Vec::new(),
                        diagnostics: vec![internal_error_diag("PDF compilation task panicked")],
                    },
                };
                let rss = read_proc_rss_bytes(None);
                let has_pdf = out.ok && !out.pdf.is_empty();
                let meta = WorkerResponseMeta::Pdf {
                    ok: out.ok,
                    diagnostics: out.diagnostics,
                    rss_bytes: rss,
                    has_pdf_frame: has_pdf,
                };
                match serde_json::to_vec(&meta) {
                    Ok(b) => (b, if has_pdf { Some(out.pdf) } else { None }, rss),
                    Err(_) => return 1,
                }
            }
        };

        if write_frame_sync(&mut stdout, &meta_bytes).is_err() {
            return 1;
        }
        if let Some(pdf_bytes) = pdf_bytes_opt
            && write_frame_sync(&mut stdout, &pdf_bytes).is_err()
        {
            return 1;
        }
        if stdout.flush().is_err() {
            return 1;
        }

        if memory_limit_mb > 0 && rss_bytes > recycle_bytes {
            return 0;
        }
    }
}

struct WorkerProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl WorkerProcess {
    fn spawn(exe: &PathBuf, memory_limit_mb: usize) -> io::Result<Self> {
        let mut child = Command::new(exe)
            .arg("--compile-worker")
            .env("RAYON_NUM_THREADS", "2")
            .env(
                "TYPRESS_WORKER_MEMORY_LIMIT_MB",
                memory_limit_mb.to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("worker stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("worker stdout unavailable"))?;

        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    async fn kill_and_reap(mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

async fn write_frame_async(stdin: &mut ChildStdin, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "request exceeds u32 max"))?;
    stdin.write_all(&len.to_be_bytes()).await?;
    stdin.write_all(payload).await?;
    stdin.flush().await?;
    Ok(())
}

async fn read_frame_async(stdout: &mut ChildStdout, max_bytes: usize) -> io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    stdout.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("response frame too large: {len} bytes"),
        ));
    }
    let mut buf = vec![0u8; len];
    stdout.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn roundtrip(
    worker: &mut WorkerProcess,
    req_bytes: &[u8],
) -> io::Result<(WorkerResponseMeta, Vec<u8>)> {
    write_frame_async(&mut worker.stdin, req_bytes).await?;
    let meta_bytes = read_frame_async(&mut worker.stdout, MAX_RESPONSE_FRAME_BYTES).await?;
    let meta: WorkerResponseMeta = serde_json::from_slice(&meta_bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let pdf_bytes = match &meta {
        WorkerResponseMeta::Pdf {
            has_pdf_frame: true,
            ..
        } => read_frame_async(&mut worker.stdout, MAX_RESPONSE_FRAME_BYTES).await?,
        _ => Vec::new(),
    };
    Ok((meta, pdf_bytes))
}

async fn watch_child_rss(pid: Option<u32>, limit_bytes: u64) {
    if limit_bytes == 0 {
        std::future::pending::<()>().await;
        return;
    }
    let Some(pid) = pid else {
        std::future::pending::<()>().await;
        return;
    };
    loop {
        tokio::time::sleep(RSS_POLL_INTERVAL).await;
        if read_proc_rss_bytes(Some(pid)) > limit_bytes {
            return;
        }
    }
}

enum RoundtripOutcome {
    Success(WorkerResponseMeta, Vec<u8>),
    Timeout,
    MemoryExceeded,
    IoFailed,
}

pub struct WorkerPool {
    exe: PathBuf,
    compile_timeout: Duration,
    memory_limit_mb: usize,
    max_idle: usize,
    idle_workers: Mutex<Vec<WorkerProcess>>,
}

impl WorkerPool {
    pub fn new(
        exe: PathBuf,
        compile_timeout: Duration,
        memory_limit_mb: usize,
        max_idle: usize,
    ) -> Self {
        Self {
            exe,
            compile_timeout: compile_timeout.max(Duration::from_secs(1)),
            memory_limit_mb,
            max_idle: max_idle.max(1),
            idle_workers: Mutex::new(Vec::new()),
        }
    }

    pub fn compile_timeout(&self) -> Duration {
        self.compile_timeout
    }

    fn take_idle(&self) -> Option<WorkerProcess> {
        let mut guard = self.idle_workers.lock();
        while let Some(mut worker) = guard.pop() {
            if worker.is_alive() {
                return Some(worker);
            }
        }
        None
    }

    fn return_idle(&self, mut worker: WorkerProcess, rss_bytes: u64) {
        if self.memory_limit_mb > 0 && rss_bytes > recycle_threshold_bytes(self.memory_limit_mb) {
            drop(worker);
            return;
        }
        if !worker.is_alive() {
            drop(worker);
            return;
        }
        let mut guard = self.idle_workers.lock();
        if guard.len() < self.max_idle {
            guard.push(worker);
        }
    }

    async fn execute(&self, req: &WorkerRequest) -> Result<(WorkerResponseMeta, Vec<u8>), String> {
        let req_bytes = serde_json::to_vec(req)
            .map_err(|e| format!("failed to serialize compile request: {e}"))?;
        if req_bytes.len() > MAX_REQUEST_BYTES {
            return Err("compile request exceeds maximum allowed size".to_string());
        }

        let limit_bytes = (self.memory_limit_mb as u64).saturating_mul(1024 * 1024);

        for attempt in 0..2 {
            let (mut worker, reused) = if attempt == 0 {
                if let Some(w) = self.take_idle() {
                    (w, true)
                } else {
                    match WorkerProcess::spawn(&self.exe, self.memory_limit_mb) {
                        Ok(w) => (w, false),
                        Err(e) => return Err(format!("failed to spawn compile worker: {e}")),
                    }
                }
            } else {
                match WorkerProcess::spawn(&self.exe, self.memory_limit_mb) {
                    Ok(w) => (w, false),
                    Err(e) => return Err(format!("failed to spawn compile worker: {e}")),
                }
            };

            let pid = worker.child.id();
            let outcome = tokio::select! {
                res = roundtrip(&mut worker, &req_bytes) => match res {
                    Ok((meta, pdf)) => RoundtripOutcome::Success(meta, pdf),
                    Err(_) => RoundtripOutcome::IoFailed,
                },
                () = tokio::time::sleep(self.compile_timeout) => RoundtripOutcome::Timeout,
                () = watch_child_rss(pid, limit_bytes) => RoundtripOutcome::MemoryExceeded,
            };

            match outcome {
                RoundtripOutcome::Success(meta, pdf) => {
                    let rss = match &meta {
                        WorkerResponseMeta::Html { rss_bytes, .. }
                        | WorkerResponseMeta::Pdf { rss_bytes, .. } => *rss_bytes,
                    };
                    self.return_idle(worker, rss);
                    return Ok((meta, pdf));
                }
                RoundtripOutcome::Timeout => {
                    worker.kill_and_reap().await;
                    return Err(format!(
                        "compilation timed out after {}s",
                        self.compile_timeout.as_secs()
                    ));
                }
                RoundtripOutcome::MemoryExceeded => {
                    worker.kill_and_reap().await;
                    return Err(format!(
                        "compilation exceeded memory limit ({} MiB)",
                        self.memory_limit_mb
                    ));
                }
                RoundtripOutcome::IoFailed => {
                    worker.kill_and_reap().await;
                    if reused && attempt == 0 {
                        // Idle worker may have exited due to idle timeout; retry once on fresh worker.
                        continue;
                    }
                    return Err(
                        "compilation aborted (memory limit exceeded or worker crashed)".to_string(),
                    );
                }
            }
        }

        Err("compilation aborted (memory limit exceeded or worker crashed)".to_string())
    }

    pub async fn compile_html(
        &self,
        source_typ: &str,
        template_code: &str,
        meta_json: String,
        packages_dir: Option<PathBuf>,
    ) -> HtmlCompileOutput {
        let req = WorkerRequest::Html {
            source_typ: source_typ.to_owned(),
            template_code: template_code.to_owned(),
            meta_json,
            packages_dir,
            timeout_secs: self.compile_timeout.as_secs().max(1),
        };
        match self.execute(&req).await {
            Ok((
                WorkerResponseMeta::Html {
                    ok,
                    html,
                    toc,
                    diagnostics,
                    ..
                },
                _,
            )) => HtmlCompileOutput {
                ok,
                html,
                toc,
                diagnostics,
            },
            Ok(_) => HtmlCompileOutput {
                ok: false,
                html: String::new(),
                toc: Vec::new(),
                diagnostics: vec![internal_error_diag("unexpected compile worker response")],
            },
            Err(msg) => HtmlCompileOutput {
                ok: false,
                html: String::new(),
                toc: Vec::new(),
                diagnostics: vec![internal_error_diag(&msg)],
            },
        }
    }

    pub async fn compile_pdf(
        &self,
        source_typ: &str,
        template_code: &str,
        meta_json: String,
        manifest_json: String,
        remote_files: HashMap<String, Bytes>,
        packages_dir: Option<PathBuf>,
    ) -> PdfCompileOutput {
        let remote_files_b64 = remote_files
            .into_iter()
            .map(|(k, v)| (k, BASE64_STANDARD.encode(v.as_slice())))
            .collect();
        let req = WorkerRequest::Pdf {
            source_typ: source_typ.to_owned(),
            template_code: template_code.to_owned(),
            meta_json,
            manifest_json,
            remote_files_b64,
            packages_dir,
            timeout_secs: self.compile_timeout.as_secs().max(1),
        };
        match self.execute(&req).await {
            Ok((
                WorkerResponseMeta::Pdf {
                    ok, diagnostics, ..
                },
                pdf,
            )) => PdfCompileOutput {
                ok,
                pdf,
                diagnostics,
            },
            Ok(_) => PdfCompileOutput {
                ok: false,
                pdf: Vec::new(),
                diagnostics: vec![internal_error_diag("unexpected compile worker response")],
            },
            Err(msg) => PdfCompileOutput {
                ok: false,
                pdf: Vec::new(),
                diagnostics: vec![internal_error_diag(&msg)],
            },
        }
    }
}
