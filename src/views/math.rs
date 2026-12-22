//! Background-cached RaTeX formula rendering for the Markdown viewer.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::thread;

use crabot::lock;
use futures::stream::BoxStream;
use iced::Color;
use iced::widget::svg;
use tokio::sync::broadcast;

const MAX_CACHED_FORMULAS: usize = 256;
const WORKER_THREADS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MathKey {
    source: String,
    display: bool,
    font_size_bits: u32,
    rgba: [u8; 4],
}

/// A cached, self-contained SVG formula.
#[derive(Debug, Clone)]
pub(crate) struct MathImage {
    pub handle: svg::Handle,
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}

#[derive(Debug, Clone)]
enum CacheState {
    Pending,
    Ready(Option<MathImage>),
}

#[derive(Debug)]
struct CacheEntry {
    state: CacheState,
    generation: u64,
    last_used: u64,
}

#[derive(Debug, Default)]
struct Cache {
    entries: HashMap<MathKey, CacheEntry>,
    clock: u64,
    generation: u64,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));
static JOBS: LazyLock<Mutex<Option<mpsc::Sender<MathKey>>>> = LazyLock::new(|| Mutex::new(None));
static RENDERED: LazyLock<broadcast::Sender<()>> = LazyLock::new(|| broadcast::channel(16).0);

/// Emits whenever a background formula render completes.
pub(crate) fn events() -> BoxStream<'static, ()> {
    crabot::broadcast_ticks(&RENDERED)
}

/// Starts a view pass so off-screen formulas can be swept without evicting
/// the active working set.
pub(crate) fn begin_frame() {
    let mut cache = lock(&CACHE);
    cache.generation = cache.generation.wrapping_add(1);
    let current = cache.generation;
    cache
        .entries
        .retain(|_, entry| entry.generation.saturating_add(1) >= current);
}

/// Return a cached formula, or queue a background render and return `None`.
pub(crate) fn formula(
    source: &str,
    display: bool,
    font_size: f32,
    color: Color,
) -> Option<MathImage> {
    let key = MathKey {
        source: source.to_owned(),
        display,
        font_size_bits: font_size.to_bits(),
        rgba: color_rgba(color),
    };
    {
        let mut cache = lock(&CACHE);
        cache.clock += 1;
        let now = cache.clock;
        let generation = cache.generation;
        if let Some(entry) = cache.entries.get_mut(&key) {
            entry.last_used = now;
            entry.generation = generation;
            return match &entry.state {
                CacheState::Pending => None,
                CacheState::Ready(image) => image.clone(),
            };
        }
        evict_cold(&mut cache);
        cache.entries.insert(
            key.clone(),
            CacheEntry {
                state: CacheState::Pending,
                generation,
                last_used: now,
            },
        );
    }

    if !queue_job(&key) {
        let mut cache = lock(&CACHE);
        if cache
            .entries
            .get(&key)
            .is_some_and(|entry| matches!(entry.state, CacheState::Pending))
        {
            cache.entries.remove(&key);
        }
        drop(cache);
        tracing::warn!(source = %key.source, "formula worker unavailable; will retry");
    }
    None
}

fn evict_cold(cache: &mut Cache) {
    while cache.entries.len() >= MAX_CACHED_FORMULAS {
        let generation = cache.generation;
        let candidate = cache
            .entries
            .iter()
            .filter(|(_, entry)| {
                matches!(entry.state, CacheState::Ready(_))
                    && entry.generation.saturating_add(1) < generation
            })
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| key.clone());
        let Some(candidate) = candidate else {
            break;
        };
        cache.entries.remove(&candidate);
    }
}

fn finish_job(key: &MathKey, image: Option<MathImage>) {
    let notify = {
        let mut cache = lock(&CACHE);
        let current = cache.generation;
        match cache.entries.get_mut(key) {
            Some(entry) if matches!(entry.state, CacheState::Pending) => {
                entry.state = CacheState::Ready(image);
                entry.generation.saturating_add(2) >= current
            }
            _ => false,
        }
    };
    if notify {
        let _ = RENDERED.send(());
    }
}

fn queue_job(key: &MathKey) -> bool {
    let sender = jobs();
    if sender.send(key.clone()).is_ok() {
        return true;
    }
    {
        *lock(&JOBS) = None;
    }
    jobs().send(key.clone()).is_ok()
}

fn jobs() -> mpsc::Sender<MathKey> {
    let mut guard = lock(&JOBS);
    if let Some(sender) = guard.as_ref() {
        return sender.clone();
    }
    let (sender, receiver) = mpsc::channel::<MathKey>();
    let receiver = Arc::new(Mutex::new(receiver));
    for index in 0..WORKER_THREADS {
        let receiver = Arc::clone(&receiver);
        thread::Builder::new()
            .name(format!("crabot-math-{index}"))
            .spawn(move || worker(receiver))
            .expect("failed to start formula worker");
    }
    *guard = Some(sender.clone());
    sender
}

fn worker(receiver: Arc<Mutex<mpsc::Receiver<MathKey>>>) {
    loop {
        let key = {
            let receiver = lock(&receiver);
            match receiver.recv() {
                Ok(key) => key,
                Err(_) => return,
            }
        };
        if !still_pending(&key) {
            continue;
        }
        let rendered =
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render_image(&key))) {
                Ok(Ok(image)) => Some(image),
                Ok(Err(error)) => {
                    tracing::debug!(source = %key.source, %error, "formula render failed");
                    None
                }
                Err(_) => {
                    tracing::warn!(source = %key.source, "formula renderer panicked");
                    None
                }
            };
        finish_job(&key, rendered);
    }
}

fn still_pending(key: &MathKey) -> bool {
    let cache = lock(&CACHE);
    cache
        .entries
        .get(key)
        .is_some_and(|entry| matches!(entry.state, CacheState::Pending))
}

fn render_image(key: &MathKey) -> Result<MathImage, String> {
    let rendered = crabot::math::render_formula(
        &key.source,
        key.display,
        f32::from_bits(key.font_size_bits),
        key.rgba,
    )?;
    Ok(MathImage {
        handle: svg::Handle::from_memory(rendered.svg.into_bytes()),
        width: rendered.width,
        height: rendered.height,
        baseline: rendered.baseline,
    })
}

pub(crate) fn color_rgba(color: Color) -> [u8; 4] {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        channel(color.r),
        channel(color.g),
        channel(color.b),
        channel(color.a),
    ]
}
