//! Native PipeWire audio playback and microphone capture detection for idle holds.
//!
//! Watches `Stream/Output/Audio` (playback) and `Stream/Input/Audio` (capture)
//! nodes directly over `libpipewire` so `layover` does not have to spawn
//! `pactl` every minute. Node state is read from `info.as_raw().state` rather
//! than `NodeInfoRef::state()`, which panics on unknown enum values inside a
//! C callback.

use anyhow::{Result, anyhow};
use pipewire as pw;
use pw::spa::param::ParamType;
use pw::spa::pod::{Value, deserialize::PodDeserializer};
use pw::spa::utils::result::AsyncSeq;
use pw::types::ObjectType;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Snapshot of active audio playback and microphone capture streams.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioState {
    /// True when at least one unmuted playback stream is running.
    pub audio_playing: bool,
    /// True when at least one non-monitor capture stream is running.
    pub mic_recording: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamKind {
    Playback,
    Capture,
}

impl StreamKind {
    fn from_media_class(class: &str) -> Option<Self> {
        match class {
            "Stream/Output/Audio" => Some(Self::Playback),
            "Stream/Input/Audio" => Some(Self::Capture),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StreamNode {
    kind: StreamKind,
    running: bool,
    muted: bool,
    is_monitor_or_meter: bool,
}

impl StreamNode {
    fn from_props<'a>(props: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        let mut kind = None;
        let mut is_monitor = false;
        let mut is_peak_detect = false;
        for (k, v) in props {
            match k {
                "media.class" => kind = StreamKind::from_media_class(v),
                "stream.monitor" => is_monitor = v == "true",
                "media.name" => is_peak_detect = v == "Peak detect",
                _ => {}
            }
        }
        Some(Self {
            kind: kind?,
            running: false,
            muted: false,
            is_monitor_or_meter: is_monitor || is_peak_detect,
        })
    }

    fn apply_props<'a>(&mut self, props: impl IntoIterator<Item = (&'a str, &'a str)>) {
        for (k, v) in props {
            match k {
                "media.class" => {
                    if let Some(kind) = StreamKind::from_media_class(v) {
                        self.kind = kind;
                    }
                }
                "stream.monitor" => self.is_monitor_or_meter |= v == "true",
                "media.name" if v == "Peak detect" => {
                    self.is_monitor_or_meter = true;
                }
                _ => {}
            }
        }
    }
}

/// Pure graph state summarizing whether any stream holds the idle line.
#[derive(Default)]
struct AudioGraph {
    nodes: HashMap<u32, StreamNode>,
}

impl AudioGraph {
    fn insert(&mut self, id: u32, node: StreamNode) {
        self.nodes.insert(id, node);
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut StreamNode> {
        self.nodes.get_mut(&id)
    }

    fn remove(&mut self, id: u32) {
        self.nodes.remove(&id);
    }

    fn state(&self) -> AudioState {
        let mut out = AudioState::default();
        for node in self.nodes.values() {
            if !node.running {
                continue;
            }
            match node.kind {
                StreamKind::Playback if !node.muted => out.audio_playing = true,
                StreamKind::Capture if !node.is_monitor_or_meter => out.mic_recording = true,
                _ => {}
            }
        }
        out
    }
}

/// Parse `SPA_PROP_mute` from a PipeWire `Props` parameter pod.
fn parse_mute_pod(bytes: &[u8]) -> Option<bool> {
    let (_, value) = PodDeserializer::deserialize_any_from(bytes).ok()?;
    let Value::Object(obj) = value else {
        return None;
    };
    obj.properties.into_iter().find_map(|prop| {
        if prop.key == pw::spa::sys::SPA_PROP_mute
            && let Value::Bool(muted) = prop.value
        {
            Some(muted)
        } else {
            None
        }
    })
}

/// Safe node running check that avoids `NodeInfoRef::state()` panicking on
/// unknown state variants inside a C callback.
fn node_is_running(info: &pw::node::NodeInfoRef) -> bool {
    info.as_raw().state == pw::sys::pw_node_state_PW_NODE_STATE_RUNNING
}

struct Stop {
    stopped: AtomicBool,
    lock: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    cv: Condvar,
}

impl Stop {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            stopped: AtomicBool::new(false),
            lock: Mutex::new(None),
            cv: Condvar::new(),
        })
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn request(&self) {
        let wake = {
            let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.stopped.store(true, Ordering::Release);
            self.cv.notify_all();
            guard.take()
        };
        if let Some(f) = wake {
            f();
        }
    }

    fn arm(&self, wake: impl FnOnce() + Send + 'static) -> Option<StopGuard<'_>> {
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire) {
            return None;
        }
        *guard = Some(Box::new(wake));
        Some(StopGuard(self))
    }

    fn wait(&self, dur: Duration) -> bool {
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + dur;
        while !self.stopped.load(Ordering::Acquire) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            guard = self.cv.wait_timeout(guard, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        self.stopped.load(Ordering::Acquire)
    }
}

struct StopGuard<'a>(&'a Stop);

impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.0.lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

struct Backoff(Duration);

impl Backoff {
    fn new() -> Self {
        Self(Duration::from_secs(1))
    }

    fn next(&mut self) -> Duration {
        let wait = self.0;
        self.0 = (self.0 * 2).min(Duration::from_secs(30));
        wait
    }
}

#[derive(Default)]
struct Live {
    graph: RefCell<AudioGraph>,
    /// Listener drops before proxy so its hook is removed before the proxy frees.
    bound: RefCell<HashMap<u32, (pw::node::NodeListener, pw::node::Node)>>,
    synced: Cell<bool>,
}

/// Long-lived PipeWire watcher that keeps the latest `AudioState` available
/// without blocking the idle daemon loop.
pub struct AudioWatcher {
    state: Arc<Mutex<Option<AudioState>>>,
    stop: Arc<Stop>,
    thread: Option<JoinHandle<()>>,
}

impl AudioWatcher {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(None));
        let stop = Stop::new();
        let thread = thread::Builder::new()
            .name("pw-audio-hold".into())
            .spawn({
                let (state, stop) = (Arc::clone(&state), Arc::clone(&stop));
                move || follow(&stop, &state)
            })
            .ok();
        Self { state, stop, thread }
    }

    /// Returns `Some(AudioState)` while connected and synced with PipeWire,
    /// or `None` when disconnected or still performing initial sync.
    pub fn snapshot(&self) -> Option<AudioState> {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for AudioWatcher {
    fn drop(&mut self) {
        self.stop.request();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn publish(live: &Live, out: &Arc<Mutex<Option<AudioState>>>) {
    if live.synced.get() {
        let next = Some(live.graph.borrow().state());
        *out.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }
}

fn follow(stop: &Stop, out: &Arc<Mutex<Option<AudioState>>>) {
    pw::init();
    let mut backoff = Backoff::new();
    while !stop.stopped() {
        let live = Rc::new(Live::default());
        let _ = session(stop, &live, out, false);
        if stop.stopped() {
            return;
        }
        *out.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if live.synced.get() {
            backoff = Backoff::new();
        }
        if stop.wait(backoff.next()) {
            return;
        }
    }
}

fn session(
    stop: &Stop,
    live: &Rc<Live>,
    out: &Arc<Mutex<Option<AudioState>>>,
    one_shot: bool,
) -> Result<AudioState, pw::Error> {
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;

    let (wake, woken) = pw::channel::channel::<()>();
    let _woken = woken.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        move |()| {
            if let Some(l) = main_loop.upgrade() {
                l.quit();
            }
        }
    });
    let Some(_armed) = stop.arm(move || {
        let _ = wake.send(());
    }) else {
        return Ok(AudioState::default());
    };

    let notify: Rc<dyn Fn()> = {
        let (live, out) = (Rc::downgrade(live), Arc::clone(out));
        Rc::new(move || {
            if let Some(live) = live.upgrade() {
                publish(&live, &out);
            }
        })
    };

    // Two-step sync: the first delivers registry globals, the second delivers
    // initial info and Props params for nodes bound during the first.
    let pending: Rc<Cell<Option<(AsyncSeq, bool)>>> = Rc::default();
    let _core_listener = core
        .add_listener_local()
        .done({
            let (core, live, main_loop) =
                (core.downgrade(), Rc::clone(live), main_loop.downgrade());
            let (pending, notify) = (Rc::clone(&pending), Rc::clone(&notify));
            move |id, seq| {
                let Some((want, second)) = pending.get() else {
                    return;
                };
                if id != pw::core::PW_ID_CORE || want != seq {
                    return;
                }
                pending.set(None);
                if !second
                    && !live.bound.borrow().is_empty()
                    && let Some(Ok(seq)) = core.upgrade().map(|c| c.sync(0))
                {
                    pending.set(Some((seq, true)));
                    return;
                }
                live.synced.set(true);
                notify();
                if one_shot && let Some(l) = main_loop.upgrade() {
                    l.quit();
                }
            }
        })
        .error({
            let main_loop = main_loop.downgrade();
            move |id, _seq, _res, _message| {
                if id == pw::core::PW_ID_CORE
                    && let Some(l) = main_loop.upgrade()
                {
                    l.quit();
                }
            }
        })
        .register();

    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (registry, live, notify) =
                (registry.downgrade(), Rc::clone(live), Rc::clone(&notify));
            move |obj| {
                if obj.type_ != ObjectType::Node {
                    return;
                }
                let Some(props) = obj.props.as_ref() else {
                    return;
                };
                let Some(node) = StreamNode::from_props(props.iter()) else {
                    return;
                };
                let Some(Ok(proxy)) = registry.upgrade().map(|r| r.bind::<pw::node::Node, _>(obj))
                else {
                    return;
                };
                live.graph.borrow_mut().insert(obj.id, node);
                let listener = follow_node(&proxy, obj.id, &live, &notify);
                proxy.subscribe_params(&[ParamType::Props]);
                proxy.enum_params(0, Some(ParamType::Props), 0, u32::MAX);
                live.bound.borrow_mut().insert(obj.id, (listener, proxy));
            }
        })
        .global_remove({
            let (live, notify) = (Rc::clone(live), Rc::clone(&notify));
            move |id| {
                live.graph.borrow_mut().remove(id);
                let gone = live.bound.borrow_mut().remove(&id);
                drop(gone);
                notify();
            }
        })
        .register();

    pending.set(Some((core.sync(0)?, false)));
    main_loop.run();

    // Drop bound node listeners and proxies while `core` is still alive.
    let bound = live.bound.take();
    drop(bound);
    Ok(live.graph.borrow().state())
}

fn follow_node(
    proxy: &pw::node::Node,
    id: u32,
    live: &Rc<Live>,
    notify: &Rc<dyn Fn()>,
) -> pw::node::NodeListener {
    let (live_info, notify_info) = (Rc::downgrade(live), Rc::clone(notify));
    let (live_param, notify_param) = (Rc::downgrade(live), Rc::clone(notify));
    proxy
        .add_listener_local()
        .info(move |info| {
            let Some(live) = live_info.upgrade() else {
                return;
            };
            {
                let mut graph = live.graph.borrow_mut();
                let Some(node) = graph.get_mut(id) else {
                    return;
                };
                if let Some(props) = info.props() {
                    node.apply_props(props.iter());
                }
                node.running = node_is_running(info);
            }
            notify_info();
        })
        .param(move |_seq, param_id, _index, _next, param| {
            if param_id != ParamType::Props {
                return;
            }
            let Some(pod) = param else {
                return;
            };
            let Some(muted) = parse_mute_pod(pod.as_bytes()) else {
                return;
            };
            let Some(live) = live_param.upgrade() else {
                return;
            };
            {
                let mut graph = live.graph.borrow_mut();
                let Some(node) = graph.get_mut(id) else {
                    return;
                };
                node.muted = muted;
            }
            notify_param();
        })
        .register()
}

/// One-shot PipeWire roundtrip used by `layover doctor`.
pub fn probe(timeout: Duration) -> Result<AudioState> {
    let stop = Stop::new();
    let (tx, rx) = mpsc::channel();
    let worker_stop = Arc::clone(&stop);
    thread::Builder::new().name("pw-audio-probe".into()).spawn(move || {
        pw::init();
        let live = Rc::new(Live::default());
        let out = Arc::new(Mutex::new(None));
        let res = session(&worker_stop, &live, &out, true)
            .map_err(|e| anyhow!("cannot connect to PipeWire: {e}"))
            .and_then(|st| {
                if live.synced.get() {
                    Ok(st)
                } else {
                    Err(anyhow!("PipeWire disconnected before sync completed"))
                }
            });
        let _ = tx.send(res);
    })?;
    match rx.recv_timeout(timeout) {
        Ok(res) => res,
        Err(_) => {
            stop.request();
            Err(anyhow!("PipeWire did not answer within {} ms", timeout.as_millis()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playback(running: bool, muted: bool) -> StreamNode {
        StreamNode { kind: StreamKind::Playback, running, muted, is_monitor_or_meter: false }
    }

    fn capture(running: bool, props: &[(&str, &str)]) -> StreamNode {
        let mut all = vec![("media.class", "Stream/Input/Audio")];
        all.extend_from_slice(props);
        let mut node = StreamNode::from_props(all).expect("capture stream");
        node.running = running;
        node
    }

    #[test]
    fn playback_holds_only_when_running_and_unmuted() {
        let mut g = AudioGraph::default();
        assert_eq!(g.state(), AudioState::default());

        g.insert(1, playback(false, false));
        assert!(!g.state().audio_playing);

        g.insert(2, playback(true, true));
        assert!(!g.state().audio_playing);

        g.insert(3, playback(true, false));
        assert!(g.state().audio_playing);

        g.remove(3);
        assert!(!g.state().audio_playing);
    }

    #[test]
    fn capture_holds_for_calls_but_ignores_monitors_and_peak_detect() {
        let mut g = AudioGraph::default();
        g.insert(1, capture(true, &[("stream.monitor", "true")]));
        g.insert(2, capture(true, &[("media.name", "Peak detect")]));
        assert!(!g.state().mic_recording);

        g.insert(3, capture(false, &[("media.name", "Microphone")]));
        assert!(!g.state().mic_recording);

        g.insert(4, capture(true, &[("media.name", "Microphone")]));
        assert!(g.state().mic_recording);

        g.remove(4);
        assert!(!g.state().mic_recording);
    }

    #[test]
    fn non_stream_nodes_are_ignored() {
        assert!(StreamNode::from_props([("media.class", "Audio/Sink")]).is_none());
        assert!(StreamNode::from_props([("media.class", "Video/Source")]).is_none());
        assert!(StreamNode::from_props([("node.name", "bare")]).is_none());
    }
}
