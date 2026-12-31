//! Toolkit-neutral domain tasks bridging handlers, Tokio and GPUI.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context as TaskContext, Poll};

use futures::future::{BoxFuture, FutureExt as _};
use gpui_kit::{AnyWindowHandle, App as GpuiApp, AsyncApp, WeakEntity, Window};
use tokio::sync::mpsc;
use tokio::task::JoinError;
use tokio::task::JoinHandle;

use super::Message;
use super::attention::AttentionCommand;
use crate::ui::app_view::AppView;

static TOKIO_HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();

/// Store the process Tokio runtime handle used for blocking/network futures.
pub(crate) fn set_tokio_handle(handle: tokio::runtime::Handle) {
    let _ = TOKIO_HANDLE.set(handle);
}

/// Runtime handle for Tokio work.
pub(crate) fn tokio_handle() -> tokio::runtime::Handle {
    TOKIO_HANDLE
        .get()
        .cloned()
        .or_else(|| tokio::runtime::Handle::try_current().ok())
        .expect("Tokio runtime handle must be initialized before tasks run")
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ScrollTarget {
    Start,
    End,
    By(f32),
    PageUp,
    PageDown,
    /// Reveal a dialog's header row by dialog index.
    RevealDialog(usize),
    /// Reveal the visible list row for a flat turn index (`SearchHit::flat_idx`).
    RevealTurn(usize),
    /// Reveal a turn's content block by flat turn index (skipping reasoning).
    RevealTurnContent(usize),
    /// Scroll to the pending `ask` tool row (its controls are pinned above the status bar).
    RevealAsk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputFocus {
    Search,
    AskAnswer,
    Composer,
    NewLabel,
    NewModelId,
    NewProviderName,
}

#[derive(Debug, Clone)]
pub(crate) enum UiCommand {
    ScrollConversation {
        tab_number: usize,
        target: ScrollTarget,
    },
    FocusInput {
        focus: InputFocus,
        tab_number: Option<usize>,
    },
    CopyText(String),
    RemeasureAll,
    Attention(AttentionCommand),
}

impl UiCommand {
    pub fn scroll(tab_number: usize, target: ScrollTarget) -> Self {
        Self::ScrollConversation { tab_number, target }
    }

    pub fn focus(focus: InputFocus, tab_number: Option<usize>) -> Self {
        Self::FocusInput { focus, tab_number }
    }
}

type WindowFutureBuilder = Box<dyn FnOnce(&mut Window) -> BoxFuture<'static, Message>>;
type WindowSilentBuilder = Box<dyn FnOnce(&mut Window) -> BoxFuture<'static, ()>>;

enum Node {
    None,
    Done(Box<Message>),
    Async(BoxFuture<'static, Message>),
    WindowAsync(WindowFutureBuilder),
    WindowSilent(WindowSilentBuilder),
    Ui(UiCommand),
    Stream {
        rx: mpsc::Receiver<Message>,
        producer: JoinHandle<()>,
    },
    Batch(Vec<AppTask>),
    Chain(Vec<AppTask>),
}

/// A composable domain task with concurrent `Batch` and sequential `Chain` semantics.
pub(crate) struct AppTask {
    node: Node,
}

/// Awaits a Tokio `JoinHandle` and aborts the Tokio task if the runner is cancelled.
struct AbortOnJoin<T>(JoinHandle<T>);

impl<T> Future for AbortOnJoin<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl<T> Drop for AbortOnJoin<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Default for AppTask {
    fn default() -> Self {
        Self::none()
    }
}

impl AppTask {
    pub fn none() -> Self {
        Self { node: Node::None }
    }

    pub fn done(message: Message) -> Self {
        Self {
            node: Node::Done(Box::new(message)),
        }
    }

    /// Run all children concurrently.
    pub fn batch(tasks: impl IntoIterator<Item = Self>) -> Self {
        Self {
            node: Node::Batch(tasks.into_iter().collect()),
        }
    }

    /// Run `self`, then `next` after every node in `self` has finished.
    pub fn chain(self, next: Self) -> Self {
        Self {
            node: Node::Chain(vec![self, next]),
        }
    }

    pub fn ui(cmd: UiCommand) -> Self {
        Self {
            node: Node::Ui(cmd),
        }
    }

    /// Await a Tokio future and emit the mapped `Message`.
    pub fn perform<Fut, T, F>(future: Fut, map: F) -> Self
    where
        Fut: Future<Output = T> + Send + 'static,
        T: Send + 'static,
        F: FnOnce(T) -> Message + Send + 'static,
    {
        Self {
            node: Node::Async(Box::pin(async move { map(future.await) })),
        }
    }

    /// Build a window-parented future on the UI thread, then await it on Tokio.
    pub fn perform_window<F, Fut>(build: F) -> Self
    where
        F: FnOnce(&mut Window) -> Fut + 'static,
        Fut: Future<Output = Message> + Send + 'static,
    {
        Self {
            node: Node::WindowAsync(Box::new(move |window| build(window).boxed())),
        }
    }

    /// Build a window-parented future on the UI thread and await it without emitting.
    pub fn perform_window_silent<F, Fut>(build: F) -> Self
    where
        F: FnOnce(&mut Window) -> Fut + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self {
            node: Node::WindowSilent(Box::new(move |window| build(window).boxed())),
        }
    }

    /// Emit messages from a bounded channel fed by a Tokio producer task.
    pub fn stream(rx: mpsc::Receiver<Message>, producer: JoinHandle<()>) -> Self {
        Self {
            node: Node::Stream { rx, producer },
        }
    }
}

/// Cloneable context needed to drive an [`AppTask`] runner tree.
#[derive(Clone)]
pub(crate) struct TaskEnv {
    pub root: WeakEntity<AppView>,
    pub window_handle: AnyWindowHandle,
    pub tokio: tokio::runtime::Handle,
    pub messages: mpsc::UnboundedSender<Message>,
}

async fn await_tokio<F, T>(tokio: &tokio::runtime::Handle, future: F) -> Result<T, JoinError>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    AbortOnJoin(tokio.spawn(future)).await
}

fn run_node(
    node: Node,
    env: TaskEnv,
    mut cx: AsyncApp,
) -> futures::future::LocalBoxFuture<'static, ()> {
    Box::pin(async move {
        match node {
            Node::None => {}
            Node::Done(message) => {
                let _ = env.messages.send(*message);
            }
            Node::Async(fut) => match await_tokio(&env.tokio, fut).await {
                Ok(message) => {
                    let _ = env.messages.send(message);
                }
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    tracing::warn!(%error, "background app task failed");
                }
            },
            Node::WindowAsync(build) => {
                let future = env
                    .window_handle
                    .update(&mut cx, move |_, window, _| build(window));
                if let Ok(future) = future {
                    match await_tokio(&env.tokio, future).await {
                        Ok(message) => {
                            let _ = env.messages.send(message);
                        }
                        Err(error) if error.is_cancelled() => {}
                        Err(error) => tracing::warn!(%error, "window task failed"),
                    }
                }
            }
            Node::WindowSilent(build) => {
                let future = env
                    .window_handle
                    .update(&mut cx, move |_, window, _| build(window));
                if let Ok(future) = future {
                    let _ = await_tokio(&env.tokio, future).await;
                }
            }
            Node::Ui(cmd) => {
                let weak = env.root.clone();
                let _ = env.window_handle.update(&mut cx, move |_, window, app_cx| {
                    if let Some(view) = weak.upgrade() {
                        view.update(app_cx, |view, vcx| view.exec_ui(cmd, window, vcx));
                    }
                });
            }
            Node::Stream { mut rx, producer } => {
                let _guard = AbortOnJoin(producer);
                while let Some(message) = rx.recv().await {
                    if env.messages.send(message).is_err() || env.root.upgrade().is_none() {
                        break;
                    }
                }
            }
            Node::Batch(tasks) => {
                let futures = tasks
                    .into_iter()
                    .map(|task| run_node(task.node, env.clone(), cx.clone()));
                futures::future::join_all(futures).await;
            }
            Node::Chain(tasks) => {
                for task in tasks {
                    if env.root.upgrade().is_none() {
                        break;
                    }
                    run_node(task.node, env.clone(), cx.clone()).await;
                }
            }
        }
    })
}

/// Spawn a task tree on GPUI's main-thread executor; detaches and logs panics.
pub(crate) fn spawn_task(task: AppTask, env: TaskEnv, cx: &mut GpuiApp) {
    cx.spawn(async move |cx| {
        run_node(task.node, env, cx.clone()).await;
    })
    .detach();
}
