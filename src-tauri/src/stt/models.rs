//! Downloads, verifies and deletes local models. Owned by `offline-stt`.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use aws_lc_rs::digest::{Context as HashContext, SHA256};
use futures_util::StreamExt;
use tokio::sync::Notify;

use crate::contracts::{AppError, AppResult, ModelId, ModelInfo, ModelProgress, ModelState};

const DEFAULT_BASE_URL: &str = "https://huggingface.co";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// A connection that sends nothing for this long is given up.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
const FILE_BUFFER_BYTES: usize = 64 * 1024;
const TEMP_PREFIX: &str = ".tmp-";
const OLD_PREFIX: &str = ".old-";

const WHISPER_REPO: &str = "ggerganov/whisper.cpp";
const WHISPER_REV: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";
const WHISPER_ATTRIBUTION: &str = "whisper.cpp / OpenAI Whisper (MIT)";

const VOICE_REPO: &str = "FluidInference/speaker-diarization-coreml";
const VOICE_REV: &str = "7eab74f3463c736418d0eb10296261ae581146c9";
const VOICE_FOLDER: &str = "wespeaker_v2.mlmodelc";
const VOICE_ATTRIBUTION: &str =
    "WeSpeaker ResNet34 by the WeSpeaker and pyannote authors, CC-BY-4.0";

struct FileSpec {
    /// Path relative to the model's folder (for folder models) or file name (for single files).
    rel_path: &'static str,
    /// Path inside the Hugging Face repo at the pinned revision.
    repo_path: &'static str,
    size_bytes: u64,
    sha256: &'static str,
}

#[derive(Clone, Copy)]
struct ModelSpec {
    id: ModelId,
    slug: &'static str,
    name: &'static str,
    description: &'static str,
    attribution: &'static str,
    repo: &'static str,
    revision: &'static str,
    /// `Some(folder)` for multi-file `.mlmodelc` bundles; `None` for single `.bin` files.
    folder: Option<&'static str>,
    files: &'static [FileSpec],
}

impl ModelSpec {
    fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size_bytes).sum()
    }

    fn install_path(&self, dir: &Path) -> PathBuf {
        match self.folder {
            Some(folder) => dir.join(folder),
            None => dir.join(self.files[0].rel_path),
        }
    }

    fn temp_path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{TEMP_PREFIX}{}", self.slug))
    }

    fn old_path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{OLD_PREFIX}{}", self.slug))
    }

    fn url(&self, base_url: &str, file: &FileSpec) -> String {
        let base = base_url.trim_end_matches('/');
        format!(
            "{base}/{}/resolve/{}/{}",
            self.repo, self.revision, file.repo_path
        )
    }
}

const WHISPER_BASE_FILES: &[FileSpec] = &[FileSpec {
    rel_path: "ggml-base-q5_1.bin",
    repo_path: "ggml-base-q5_1.bin",
    size_bytes: 59_707_625,
    sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
}];

const WHISPER_SMALL_FILES: &[FileSpec] = &[FileSpec {
    rel_path: "ggml-small-q5_1.bin",
    repo_path: "ggml-small-q5_1.bin",
    size_bytes: 190_085_487,
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
}];

const WHISPER_TURBO_FILES: &[FileSpec] = &[FileSpec {
    rel_path: "ggml-large-v3-turbo-q5_0.bin",
    repo_path: "ggml-large-v3-turbo-q5_0.bin",
    size_bytes: 574_041_195,
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
}];

const VOICE_FILES: &[FileSpec] = &[
    FileSpec {
        rel_path: "coremldata.bin",
        repo_path: "wespeaker_v2.mlmodelc/coremldata.bin",
        size_bytes: 359,
        sha256: "6feb2472a71fa9d8a84020c85206138a4f6261c565c9884bf518d59dd5838da7",
    },
    FileSpec {
        rel_path: "metadata.json",
        repo_path: "wespeaker_v2.mlmodelc/metadata.json",
        size_bytes: 2_738,
        sha256: "ddc4858b4051254098015cd0b97080149839d697faf7b036f933190e70b26758",
    },
    FileSpec {
        rel_path: "model.mil",
        repo_path: "wespeaker_v2.mlmodelc/model.mil",
        size_bytes: 706_900,
        sha256: "2850f775d6ba659f01f616fed77ce6a45a25de3eb7e4bf3a4b07b658be4e13dd",
    },
    FileSpec {
        rel_path: "analytics/coremldata.bin",
        repo_path: "wespeaker_v2.mlmodelc/analytics/coremldata.bin",
        size_bytes: 243,
        sha256: "d2b1fcde6121aea3ff0e14c1dc50d09dacb0314a2e89156353c31804230a422f",
    },
    FileSpec {
        rel_path: "weights/weight.bin",
        repo_path: "wespeaker_v2.mlmodelc/weights/weight.bin",
        size_bytes: 7_243_904,
        sha256: "34004f6798d35cad7071e2fdc67e63faaa782f53697e1cb49bcb452cf81ae151",
    },
];

const CATALOGUE: &[ModelSpec] = &[
    ModelSpec {
        id: ModelId::WhisperBase,
        slug: "whisper-base",
        name: "Whisper Base",
        description: "Fastest offline transcription with good accuracy for clear speech.",
        attribution: WHISPER_ATTRIBUTION,
        repo: WHISPER_REPO,
        revision: WHISPER_REV,
        folder: None,
        files: WHISPER_BASE_FILES,
    },
    ModelSpec {
        id: ModelId::WhisperSmall,
        slug: "whisper-small",
        name: "Whisper Small",
        description: "Balanced speed and accuracy for everyday meetings.",
        attribution: WHISPER_ATTRIBUTION,
        repo: WHISPER_REPO,
        revision: WHISPER_REV,
        folder: None,
        files: WHISPER_SMALL_FILES,
    },
    ModelSpec {
        id: ModelId::WhisperTurbo,
        slug: "whisper-turbo",
        name: "Whisper Large v3 Turbo",
        description: "Highest offline accuracy, with slower transcription and more disk space.",
        attribution: WHISPER_ATTRIBUTION,
        repo: WHISPER_REPO,
        revision: WHISPER_REV,
        folder: None,
        files: WHISPER_TURBO_FILES,
    },
    ModelSpec {
        id: ModelId::VoiceEmbedding,
        slug: "voice-embedding",
        name: "Voice Embeddings (WeSpeaker)",
        description: "Recognizes returning speakers on this Mac; small and fast with Core ML.",
        attribution: VOICE_ATTRIBUTION,
        repo: VOICE_REPO,
        revision: VOICE_REV,
        folder: Some(VOICE_FOLDER),
        files: VOICE_FILES,
    },
];

fn spec_for(id: ModelId) -> &'static ModelSpec {
    CATALOGUE
        .iter()
        .find(|spec| spec.id == id)
        .unwrap_or(&CATALOGUE[0])
}

struct ActiveDownload {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
    received_bytes: Arc<AtomicU64>,
}

struct DownloadGuard<'a> {
    active: &'a Mutex<HashMap<ModelId, ActiveDownload>>,
    id: ModelId,
    temp_path: PathBuf,
}

impl Drop for DownloadGuard<'_> {
    fn drop(&mut self) {
        lock(self.active).remove(&self.id);
        let _ = remove_path(&self.temp_path);
    }
}

pub struct ModelStore {
    dir: PathBuf,
    base_url: String,
    active: Mutex<HashMap<ModelId, ActiveDownload>>,
}

impl ModelStore {
    /// `dir` is in Application Support: outside the vault, iCloud and the app bundle.
    pub fn new(dir: PathBuf) -> Self {
        Self::create(dir, DEFAULT_BASE_URL.to_owned())
    }

    #[cfg(test)]
    fn with_base_url(dir: PathBuf, base_url: String) -> Self {
        Self::create(dir, base_url)
    }

    fn create(dir: PathBuf, base_url: String) -> Self {
        Self {
            dir,
            base_url,
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every model in the catalogue with its current state.
    pub fn list(&self) -> AppResult<Vec<ModelInfo>> {
        let active = lock(&self.active);
        Ok(CATALOGUE
            .iter()
            .map(|spec| {
                let status = if let Some(dl) = active.get(&spec.id) {
                    ModelState::Downloading {
                        received_bytes: dl.received_bytes.load(Ordering::Acquire),
                    }
                } else if is_installed(&self.dir, spec) {
                    ModelState::Installed
                } else {
                    ModelState::NotInstalled
                };
                ModelInfo {
                    id: spec.id,
                    name: spec.name.to_owned(),
                    description: spec.description.to_owned(),
                    size_bytes: spec.total_bytes(),
                    attribution: spec.attribution.to_owned(),
                    status,
                }
            })
            .collect())
    }

    /// The `.bin` for Whisper, or the `.mlmodelc` folder for the voice model. `None` unless
    /// every file was verified.
    pub fn installed_path(&self, id: ModelId) -> Option<PathBuf> {
        let spec = spec_for(id);
        is_installed(&self.dir, spec).then(|| spec.install_path(&self.dir))
    }

    /// Downloads to a temporary place, checks SHA-256, then moves into position. Returns
    /// when finished; an interrupted or wrong download leaves nothing behind.
    /// `on_progress` is called at most about 10 times a second.
    pub async fn download(
        &self,
        id: ModelId,
        on_progress: Box<dyn Fn(ModelProgress) + Send + Sync>,
    ) -> AppResult<()> {
        let spec = spec_for(id);
        let total_bytes = spec.total_bytes();
        let cancelled = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let received_bytes = Arc::new(AtomicU64::new(0));

        {
            let mut active = lock(&self.active);
            if active.contains_key(&id) {
                return Err(AppError::Busy(format!(
                    "{} is already downloading.",
                    spec.name
                )));
            }
            active.insert(
                id,
                ActiveDownload {
                    cancelled: Arc::clone(&cancelled),
                    notify: Arc::clone(&notify),
                    received_bytes: Arc::clone(&received_bytes),
                },
            );
        }

        let temp_path = spec.temp_path(&self.dir);
        let _guard = DownloadGuard {
            active: &self.active,
            id,
            temp_path: temp_path.clone(),
        };

        fs::create_dir_all(&self.dir).map_err(|error| {
            AppError::Storage(format!("Could not create the models folder: {error}"))
        })?;
        // Clean leftovers from a previous crash before starting.
        cleanup_leftovers(&self.dir, spec);

        on_progress(ModelProgress {
            id,
            received_bytes: 0,
            total_bytes,
            status: ModelState::Downloading { received_bytes: 0 },
            message: None,
        });

        let client = build_http_client()?;
        let outcome = self
            .download_spec(
                &client,
                spec,
                &temp_path,
                &cancelled,
                &notify,
                &received_bytes,
                &*on_progress,
            )
            .await;

        match outcome {
            Ok(DownloadOutcome::Installed) => {
                on_progress(ModelProgress {
                    id,
                    received_bytes: total_bytes,
                    total_bytes,
                    status: ModelState::Installed,
                    message: None,
                });
                Ok(())
            }
            Ok(DownloadOutcome::Cancelled) => {
                let _ = remove_path(&temp_path);
                on_progress(ModelProgress {
                    id,
                    received_bytes: 0,
                    total_bytes,
                    status: ModelState::NotInstalled,
                    message: None,
                });
                Ok(())
            }
            Err(error) => {
                let _ = remove_path(&temp_path);
                on_progress(ModelProgress {
                    id,
                    received_bytes: 0,
                    total_bytes,
                    status: ModelState::NotInstalled,
                    message: Some(error.to_string()),
                });
                Err(error)
            }
        }
    }

    /// Stops a running download. Does nothing when there is none.
    pub fn cancel(&self, id: ModelId) {
        if let Some(dl) = lock(&self.active).get(&id) {
            dl.cancelled.store(true, Ordering::Release);
            dl.notify.notify_waiters();
        }
    }

    pub fn delete(&self, id: ModelId) -> AppResult<()> {
        let spec = spec_for(id);
        if lock(&self.active).contains_key(&id) {
            return Err(AppError::Busy(format!(
                "Cancel the {} download before deleting it.",
                spec.name
            )));
        }
        cleanup_leftovers(&self.dir, spec);
        let install_path = spec.install_path(&self.dir);
        remove_path(&install_path).map_err(|error| {
            AppError::Storage(format!("Could not delete {}: {error}", spec.name))
        })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_spec(
        &self,
        client: &reqwest::Client,
        spec: &ModelSpec,
        temp_path: &Path,
        cancelled: &AtomicBool,
        notify: &Notify,
        received_bytes: &AtomicU64,
        on_progress: &(dyn Fn(ModelProgress) + Send + Sync),
    ) -> AppResult<DownloadOutcome> {
        let total_bytes = spec.total_bytes();
        let mut last_emit = Instant::now();
        let mut cumulative = 0_u64;

        for file in spec.files {
            if cancelled.load(Ordering::Acquire) {
                return Ok(DownloadOutcome::Cancelled);
            }
            let dest = match spec.folder {
                Some(_) => temp_path.join(file.rel_path),
                None => temp_path.to_path_buf(),
            };
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    AppError::Storage(format!("Could not prepare model directory: {error}"))
                })?;
            }
            let url = spec.url(&self.base_url, file);
            let outcome = download_file(
                client,
                &url,
                &dest,
                file,
                spec.id,
                total_bytes,
                &mut cumulative,
                cancelled,
                notify,
                received_bytes,
                &mut last_emit,
                on_progress,
            )
            .await?;
            if outcome == DownloadOutcome::Cancelled {
                return Ok(DownloadOutcome::Cancelled);
            }
        }

        if cancelled.load(Ordering::Acquire) {
            return Ok(DownloadOutcome::Cancelled);
        }

        install_atomically(
            temp_path,
            &spec.install_path(&self.dir),
            &spec.old_path(&self.dir),
        )?;
        Ok(DownloadOutcome::Installed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadOutcome {
    Installed,
    Cancelled,
}

fn build_http_client() -> AppResult<reqwest::Client> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    // Send no custom headers so a download reveals nothing about the user.
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(STALL_TIMEOUT)
        .build()
        .map_err(|error| AppError::Network(format!("Could not start the download client: {error}")))
}

#[allow(clippy::too_many_arguments)]
async fn download_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    file: &FileSpec,
    model_id: ModelId,
    total_bytes: u64,
    cumulative: &mut u64,
    cancelled: &AtomicBool,
    notify: &Notify,
    received_bytes: &AtomicU64,
    last_emit: &mut Instant,
    on_progress: &(dyn Fn(ModelProgress) + Send + Sync),
) -> AppResult<DownloadOutcome> {
    let response = tokio::select! {
        biased;
        () = notify.notified() => return Ok(DownloadOutcome::Cancelled),
        res = client.get(url).send() => res.map_err(|error| {
            AppError::Network(format!("Could not download model file: {}", error.without_url()))
        })?,
    };

    if cancelled.load(Ordering::Acquire) {
        return Ok(DownloadOutcome::Cancelled);
    }

    if !response.status().is_success() {
        return Err(AppError::Network(format!(
            "Model download failed (HTTP {}).",
            response.status().as_u16()
        )));
    }

    if let Some(len) = response.content_length()
        && len > file.size_bytes
    {
        return Err(AppError::Network(
            "Model file was larger than expected and was rejected.".into(),
        ));
    }

    let handle = File::create(dest)
        .map_err(|error| AppError::Storage(format!("Could not create temporary file: {error}")))?;
    let mut writer = BufWriter::with_capacity(FILE_BUFFER_BYTES, handle);
    let mut hasher = HashContext::new(&SHA256);
    let mut file_received = 0_u64;
    let mut stream = response.bytes_stream();

    loop {
        if cancelled.load(Ordering::Acquire) {
            return Ok(DownloadOutcome::Cancelled);
        }
        let next = tokio::select! {
            biased;
            () = notify.notified() => return Ok(DownloadOutcome::Cancelled),
            chunk = stream.next() => chunk,
        };
        let Some(chunk) = next else {
            break;
        };
        let bytes = chunk.map_err(|error| {
            AppError::Network(format!(
                "Model download interrupted: {}",
                error.without_url()
            ))
        })?;
        let next_file_received = file_received
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| AppError::Network("Model download size overflowed.".into()))?;
        if next_file_received > file.size_bytes {
            return Err(AppError::Network(
                "Model file was larger than expected and was stopped.".into(),
            ));
        }
        writer.write_all(&bytes).map_err(|error| {
            AppError::Storage(format!("Could not write downloaded model: {error}"))
        })?;
        hasher.update(&bytes);
        file_received = next_file_received;
        *cumulative = cumulative.saturating_add(bytes.len() as u64);
        received_bytes.store(*cumulative, Ordering::Release);

        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            *last_emit = Instant::now();
            on_progress(ModelProgress {
                id: model_id,
                received_bytes: *cumulative,
                total_bytes,
                status: ModelState::Downloading {
                    received_bytes: *cumulative,
                },
                message: None,
            });
        }
    }

    writer
        .flush()
        // Without this, a power cut after the rename could leave the right size but no data.
        .and_then(|()| writer.get_ref().sync_all())
        .map_err(|error| AppError::Storage(format!("Could not flush downloaded model: {error}")))?;
    drop(writer);

    if file_received != file.size_bytes {
        return Err(AppError::Network(format!(
            "Model file was incomplete ({file_received} of {} bytes).",
            file.size_bytes
        )));
    }

    let digest = hasher.finish();
    let actual_hex = encode_hex(digest.as_ref());
    if !actual_hex.eq_ignore_ascii_case(file.sha256) {
        return Err(AppError::LocalModel(
            "Downloaded model failed integrity verification (SHA-256 mismatch).".into(),
        ));
    }

    Ok(DownloadOutcome::Installed)
}

fn install_atomically(temp_path: &Path, install_path: &Path, old_path: &Path) -> AppResult<()> {
    let _ = remove_path(old_path);
    let had_existing = install_path.exists();
    if had_existing {
        fs::rename(install_path, old_path).map_err(|error| {
            AppError::Storage(format!("Could not replace existing model: {error}"))
        })?;
    }
    if let Err(error) = fs::rename(temp_path, install_path) {
        if had_existing {
            let _ = fs::rename(old_path, install_path);
        }
        return Err(AppError::Storage(format!(
            "Could not install downloaded model: {error}"
        )));
    }
    if had_existing {
        let _ = remove_path(old_path);
    }
    Ok(())
}

fn cleanup_leftovers(dir: &Path, spec: &ModelSpec) {
    let _ = remove_path(&spec.temp_path(dir));
    let _ = remove_path(&spec.old_path(dir));
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn is_installed(dir: &Path, spec: &ModelSpec) -> bool {
    let root = spec.install_path(dir);
    match spec.folder {
        None => file_matches_size(&root, spec.files[0].size_bytes),
        Some(_) => {
            if !root.is_dir() {
                return false;
            }
            spec.files
                .iter()
                .all(|file| file_matches_size(&root.join(file.rel_path), file.size_bytes))
        }
    }
}

fn file_matches_size(path: &Path, expected_bytes: u64) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == expected_bytes)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::digest;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::AtomicUsize,
        thread,
    };

    fn sha256_hex(data: &[u8]) -> String {
        encode_hex(digest::digest(&SHA256, data).as_ref())
    }

    #[derive(Clone)]
    struct MockRoute {
        status: u16,
        body: Vec<u8>,
        content_length: Option<u64>,
        delay_between_chunks: Option<(usize, Duration)>,
    }

    impl MockRoute {
        fn ok(body: Vec<u8>) -> Self {
            Self {
                status: 200,
                body,
                content_length: None,
                delay_between_chunks: None,
            }
        }
    }

    fn spawn_http_server(
        routes: HashMap<String, MockRoute>,
        max_requests: usize,
    ) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);

        let handle = thread::spawn(move || {
            for _ in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                hits_bg.fetch_add(1, Ordering::AcqRel);
                let routes = routes.clone();
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf = Vec::new();
                    let mut chunk = [0_u8; 2048];
                    let header_end = loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    break pos + 4;
                                }
                            }
                        }
                    };
                    let header = String::from_utf8_lossy(&buf[..header_end]);
                    let path = header
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_owned();

                    let route = routes.get(&path).cloned().unwrap_or(MockRoute {
                        status: 404,
                        body: b"not found".to_vec(),
                        content_length: None,
                        delay_between_chunks: None,
                    });
                    let len = route.content_length.unwrap_or(route.body.len() as u64);
                    let resp_head = format!(
                        "HTTP/1.1 {} Test\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
                        route.status
                    );
                    if stream.write_all(resp_head.as_bytes()).is_err() {
                        return;
                    }
                    if let Some((chunk_size, delay)) = route.delay_between_chunks {
                        for piece in route.body.chunks(chunk_size.max(1)) {
                            if stream.write_all(piece).is_err() {
                                return;
                            }
                            let _ = stream.flush();
                            thread::sleep(delay);
                        }
                    } else {
                        let _ = stream.write_all(&route.body);
                        let _ = stream.flush();
                    }
                });
            }
        });

        (format!("http://{addr}"), hits, handle)
    }

    fn leaked_str(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    fn leaked_files(items: Vec<(&'static str, Vec<u8>)>) -> &'static [FileSpec] {
        let specs: Vec<FileSpec> = items
            .into_iter()
            .map(|(rel, data)| FileSpec {
                rel_path: rel,
                repo_path: rel,
                size_bytes: data.len() as u64,
                sha256: leaked_str(sha256_hex(&data)),
            })
            .collect();
        Box::leak(specs.into_boxed_slice())
    }

    fn test_spec(
        id: ModelId,
        slug: &'static str,
        folder: Option<&'static str>,
        files: &'static [FileSpec],
    ) -> ModelSpec {
        ModelSpec {
            id,
            slug,
            name: "Test Model",
            description: "Test",
            attribution: "Test",
            repo: "test/repo",
            revision: "rev1",
            folder,
            files,
        }
    }

    async fn run_custom_download(
        store: &ModelStore,
        spec: &ModelSpec,
        on_progress: impl Fn(ModelProgress) + Send + Sync,
    ) -> AppResult<()> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let received_bytes = Arc::new(AtomicU64::new(0));
        {
            let mut active = lock(&store.active);
            if active.contains_key(&spec.id) {
                return Err(AppError::Busy("busy".into()));
            }
            active.insert(
                spec.id,
                ActiveDownload {
                    cancelled: Arc::clone(&cancelled),
                    notify: Arc::clone(&notify),
                    received_bytes: Arc::clone(&received_bytes),
                },
            );
        }
        let temp_path = spec.temp_path(&store.dir);
        let _guard = DownloadGuard {
            active: &store.active,
            id: spec.id,
            temp_path: temp_path.clone(),
        };
        fs::create_dir_all(&store.dir).unwrap();
        cleanup_leftovers(&store.dir, spec);
        let client = build_http_client().unwrap();
        let outcome = store
            .download_spec(
                &client,
                spec,
                &temp_path,
                &cancelled,
                &notify,
                &received_bytes,
                &on_progress,
            )
            .await;
        match outcome {
            Ok(DownloadOutcome::Installed) => {
                on_progress(ModelProgress {
                    id: spec.id,
                    received_bytes: spec.total_bytes(),
                    total_bytes: spec.total_bytes(),
                    status: ModelState::Installed,
                    message: None,
                });
                Ok(())
            }
            Ok(DownloadOutcome::Cancelled) => {
                let _ = remove_path(&temp_path);
                on_progress(ModelProgress {
                    id: spec.id,
                    received_bytes: 0,
                    total_bytes: spec.total_bytes(),
                    status: ModelState::NotInstalled,
                    message: None,
                });
                Ok(())
            }
            Err(error) => {
                let _ = remove_path(&temp_path);
                on_progress(ModelProgress {
                    id: spec.id,
                    received_bytes: 0,
                    total_bytes: spec.total_bytes(),
                    status: ModelState::NotInstalled,
                    message: Some(error.to_string()),
                });
                Err(error)
            }
        }
    }

    #[test]
    fn catalogue_matches_pinned_values() {
        let base = spec_for(ModelId::WhisperBase);
        assert_eq!(base.files[0].rel_path, "ggml-base-q5_1.bin");
        assert_eq!(base.total_bytes(), 59_707_625);
        assert_eq!(
            base.files[0].sha256,
            "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898"
        );
        assert_eq!(
            base.url(DEFAULT_BASE_URL, &base.files[0]),
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin"
        );

        let small = spec_for(ModelId::WhisperSmall);
        assert_eq!(small.files[0].rel_path, "ggml-small-q5_1.bin");
        assert_eq!(small.total_bytes(), 190_085_487);
        assert_eq!(
            small.files[0].sha256,
            "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"
        );

        let turbo = spec_for(ModelId::WhisperTurbo);
        assert_eq!(turbo.files[0].rel_path, "ggml-large-v3-turbo-q5_0.bin");
        assert_eq!(turbo.total_bytes(), 574_041_195);
        assert_eq!(
            turbo.files[0].sha256,
            "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"
        );

        let voice = spec_for(ModelId::VoiceEmbedding);
        assert_eq!(voice.folder, Some("wespeaker_v2.mlmodelc"));
        assert_eq!(voice.files.len(), 5);
        assert_eq!(voice.total_bytes(), 359 + 2_738 + 706_900 + 243 + 7_243_904);
        assert!(voice.attribution.contains("CC-BY-4.0"));
        assert_eq!(
            voice.url(DEFAULT_BASE_URL, &voice.files[4]),
            "https://huggingface.co/FluidInference/speaker-diarization-coreml/resolve/7eab74f3463c736418d0eb10296261ae581146c9/wespeaker_v2.mlmodelc/weights/weight.bin"
        );

        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path().to_path_buf());
        let list = store.list().unwrap();
        assert_eq!(list.len(), 4);
        assert!(list.iter().all(|m| !m.description.is_empty()));
        assert!(list.iter().all(|m| m.status == ModelState::NotInstalled));
    }

    #[tokio::test]
    async fn single_file_download_success_and_leftovers_cleaned() {
        let payload = b"hello verified whisper model bytes!".to_vec();
        let files = leaked_files(vec![("model.bin", payload.clone())]);
        let spec = test_spec(ModelId::WhisperBase, "t-ok", None, files);

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/model.bin".to_owned(),
            MockRoute::ok(payload.clone()),
        );
        let (base_url, _, _) = spawn_http_server(routes, 1);

        let dir = tempfile::tempdir().unwrap();
        fs::write(spec.temp_path(dir.path()), b"stale leftover").unwrap();
        fs::write(spec.old_path(dir.path()), b"stale backup").unwrap();

        let store = ModelStore::with_base_url(dir.path().to_path_buf(), base_url);
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        run_custom_download(&store, &spec, move |p| lock(&events_cb).push(p))
            .await
            .unwrap();

        assert!(is_installed(dir.path(), &spec));
        assert!(!spec.temp_path(dir.path()).exists());
        assert!(!spec.old_path(dir.path()).exists());
        assert_eq!(fs::read(spec.install_path(dir.path())).unwrap(), payload);
        let last = lock(&events).last().unwrap().clone();
        assert_eq!(last.status, ModelState::Installed);
        assert_eq!(last.message, None);
    }

    #[tokio::test]
    async fn wrong_hash_too_short_too_long_and_404_leave_nothing_behind() {
        let good = b"0123456789abcdef".to_vec();
        let files = leaked_files(vec![("model.bin", good.clone())]);
        let spec = test_spec(ModelId::WhisperBase, "t-fail", None, files);

        // Wrong hash (same size).
        let wrong_hash = b"fedcba9876543210".to_vec();
        // Too short.
        let too_short = b"0123".to_vec();
        // Too long (sent with matching Content-Length to test streaming stop too).
        let too_long = b"0123456789abcdefEXTRA".to_vec();

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/model.bin".to_owned(),
            MockRoute::ok(wrong_hash),
        );
        let (url1, _, _) = spawn_http_server(routes, 1);
        let dir = tempfile::tempdir().unwrap();
        let store1 = ModelStore::with_base_url(dir.path().to_path_buf(), url1);
        assert!(run_custom_download(&store1, &spec, |_| {}).await.is_err());
        assert!(!is_installed(dir.path(), &spec));
        assert!(!spec.temp_path(dir.path()).exists());

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/model.bin".to_owned(),
            MockRoute::ok(too_short),
        );
        let (url2, _, _) = spawn_http_server(routes, 1);
        let store2 = ModelStore::with_base_url(dir.path().to_path_buf(), url2);
        assert!(run_custom_download(&store2, &spec, |_| {}).await.is_err());
        assert!(!spec.install_path(dir.path()).exists());
        assert!(!spec.temp_path(dir.path()).exists());

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/model.bin".to_owned(),
            MockRoute::ok(too_long),
        );
        let (url3, _, _) = spawn_http_server(routes, 1);
        let store3 = ModelStore::with_base_url(dir.path().to_path_buf(), url3);
        assert!(run_custom_download(&store3, &spec, |_| {}).await.is_err());
        assert!(!spec.install_path(dir.path()).exists());
        assert!(!spec.temp_path(dir.path()).exists());

        // 404.
        let (url4, _, _) = spawn_http_server(HashMap::new(), 1);
        let store4 = ModelStore::with_base_url(dir.path().to_path_buf(), url4);
        let err = run_custom_download(&store4, &spec, |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("404"), "unexpected error: {err}");
        assert!(!spec.temp_path(dir.path()).exists());
    }

    #[tokio::test]
    async fn multi_file_install_creates_nested_folder_atomically() {
        let a = b"root file".to_vec();
        let b = b"nested weight bytes".to_vec();
        let files = leaked_files(vec![
            ("coremldata.bin", a.clone()),
            ("weights/weight.bin", b.clone()),
        ]);
        let spec = test_spec(
            ModelId::VoiceEmbedding,
            "t-voice",
            Some("wespeaker_v2.mlmodelc"),
            files,
        );

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/coremldata.bin".to_owned(),
            MockRoute::ok(a.clone()),
        );
        routes.insert(
            "/test/repo/resolve/rev1/weights/weight.bin".to_owned(),
            MockRoute::ok(b.clone()),
        );
        let (base_url, _, _) = spawn_http_server(routes, 2);

        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::with_base_url(dir.path().to_path_buf(), base_url);
        run_custom_download(&store, &spec, |_| {}).await.unwrap();

        assert!(is_installed(dir.path(), &spec));
        assert!(!spec.temp_path(dir.path()).exists());
        assert_eq!(
            fs::read(spec.install_path(dir.path()).join("weights/weight.bin")).unwrap(),
            b
        );
    }

    #[tokio::test]
    async fn cancel_ends_promptly_with_ok_and_not_installed_event() {
        let body = vec![42_u8; 256];
        let files = leaked_files(vec![("slow.bin", body.clone())]);
        let spec = test_spec(ModelId::WhisperSmall, "t-cancel", None, files);

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/slow.bin".to_owned(),
            MockRoute {
                status: 200,
                body,
                content_length: None,
                delay_between_chunks: Some((4, Duration::from_millis(80))),
            },
        );
        let (base_url, _, _) = spawn_http_server(routes, 1);

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ModelStore::with_base_url(
            dir.path().to_path_buf(),
            base_url,
        ));
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);

        let store_dl = Arc::clone(&store);
        let task = tokio::spawn(async move {
            run_custom_download(&store_dl, &spec, move |p| lock(&events_cb).push(p)).await
        });

        // Wait until download registers as active.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !lock(&store.active).contains_key(&spec.id) {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Second download and delete must report Busy while active.
        let second = store.download(spec.id, Box::new(|_| {})).await;
        assert!(matches!(second, Err(AppError::Busy(_))));
        assert!(matches!(store.delete(spec.id), Err(AppError::Busy(_))));

        // list() reflects the running download.
        let listed = store.list().unwrap();
        let entry = listed.iter().find(|m| m.id == spec.id).unwrap();
        assert!(matches!(entry.status, ModelState::Downloading { .. }));

        store.cancel(spec.id);
        let res = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancel did not finish promptly")
            .unwrap();
        assert!(res.is_ok());
        assert!(!spec.temp_path(dir.path()).exists());
        assert!(!spec.install_path(dir.path()).exists());

        let last = lock(&events).last().unwrap().clone();
        assert_eq!(last.status, ModelState::NotInstalled);
        assert_eq!(last.message, None);
    }

    #[tokio::test]
    async fn dropping_download_future_cleans_up_temp_and_busy_lock() {
        let body = vec![7_u8; 256];
        let files = leaked_files(vec![("drop.bin", body.clone())]);
        let spec = test_spec(ModelId::WhisperTurbo, "t-drop", None, files);

        let mut routes = HashMap::new();
        routes.insert(
            "/test/repo/resolve/rev1/drop.bin".to_owned(),
            MockRoute {
                status: 200,
                body,
                content_length: None,
                delay_between_chunks: Some((4, Duration::from_millis(80))),
            },
        );
        let (base_url, _, _) = spawn_http_server(routes, 1);

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ModelStore::with_base_url(
            dir.path().to_path_buf(),
            base_url,
        ));
        let store_dl = Arc::clone(&store);
        let task = tokio::spawn(async move { run_custom_download(&store_dl, &spec, |_| {}).await });

        let deadline = Instant::now() + Duration::from_secs(2);
        while !lock(&store.active).contains_key(&spec.id) {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        task.abort();
        let _ = task.await;

        assert!(!lock(&store.active).contains_key(&spec.id));
        assert!(!spec.temp_path(dir.path()).exists());
        assert!(!spec.install_path(dir.path()).exists());
    }

    #[test]
    fn installed_path_checks_existence_and_exact_sizes_without_hashing() {
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path().to_path_buf());
        let voice = spec_for(ModelId::VoiceEmbedding);
        assert!(store.installed_path(ModelId::VoiceEmbedding).is_none());

        let root = voice.install_path(dir.path());
        for file in voice.files {
            let path = root.join(file.rel_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let f = File::create(&path).unwrap();
            f.set_len(file.size_bytes).unwrap();
        }
        assert_eq!(
            store.installed_path(ModelId::VoiceEmbedding),
            Some(root.clone())
        );

        // Altering one nested file's size invalidates the installation.
        let nested = root.join(voice.files[4].rel_path);
        File::create(&nested).unwrap().set_len(10).unwrap();
        assert!(store.installed_path(ModelId::VoiceEmbedding).is_none());
    }

    #[test]
    fn delete_removes_installed_model_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path().to_path_buf());
        let spec = spec_for(ModelId::WhisperBase);
        let path = spec.install_path(dir.path());
        fs::write(&path, b"dummy").unwrap();
        assert!(path.exists());

        store.delete(ModelId::WhisperBase).unwrap();
        assert!(!path.exists());

        // Deleting an already-absent model succeeds.
        store.delete(ModelId::WhisperBase).unwrap();
    }
}
