//! Background threads that can be ended at any time.
//!
//! Some parts of Windows answer late, and some never do. The threads here give up
//! after a while, and the exit of the dock waits for none of them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Result, RuntimeType};
use windows::Win32::Foundation::{ERROR_TIMEOUT, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, SetThreadPriority, TerminateProcess,
    THREAD_PRIORITY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PeekMessageW, PostMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_QUIT,
};
use windows_future::{AsyncOperationCompletedHandler, IAsyncOperation};

use super::window::WM_SYSTEM_CHANGED;
use super::{hwnd, keep_com_loaded};
use crate::core::events::WindowId;

/// How long the exit waits for a call into Windows that cannot be interrupted.
/// The process ends right after that, and the thread with it.
const PATIENCE: Duration = Duration::from_secs(2);

/// Once the dock ends, all threads with nothing to finish have this long, and not each of
/// them. Windows needs seconds to list all packaged apps, and nothing interrupts that.
const TOGETHER: Duration = Duration::from_millis(40);
/// Enough for a thread that only waits, also if others have taken all of the time.
const A_MOMENT: Duration = Duration::from_millis(5);

static ENDS: OnceLock<Instant> = OnceLock::new();

/// The dock ends. From now on, nobody waits long for its threads.
pub fn hurry() {
    ENDS.get_or_init(Instant::now);
}

/// How long to wait for a thread that has nothing to finish and usually gets `usual`.
pub fn patience(usual: Duration) -> Duration {
    shortened(usual, ENDS.get().map(Instant::elapsed))
}

/// `ending` is for how long the dock has been ending.
fn shortened(usual: Duration, ending: Option<Duration>) -> Duration {
    ending.map_or(usual, |ending| {
        usual.min(TOGETHER.saturating_sub(ending).max(A_MOMENT))
    })
}

/// Ends the process if it is still there after a while, whatever it waits for. By then,
/// everything has to be saved. Windows frees the rest, and the watchdog puts back what the
/// dock has not.
pub fn end_at_the_latest(after: Duration) {
    let end = move || {
        std::thread::sleep(after);
        // SAFETY: the pseudo handle of this process is always valid.
        unsafe {
            let _ = TerminateProcess(GetCurrentProcess(), 0);
        }
    };
    let thread = std::thread::Builder::new().name("exit".into());
    if let Err(error) = thread.spawn(end) {
        tracing::warn!(%error, "the exit may take longer");
    }
}

/// A panic elsewhere must not spread through a shared value.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Flags {
    stop: bool,
    ended: bool,
}

/// Makes a thread end, wherever it waits.
#[derive(Default)]
pub struct Signal {
    flags: Mutex<Flags>,
    changed: Condvar,
}

impl Signal {
    fn set(&self, change: impl FnOnce(&mut Flags)) {
        change(&mut lock(&self.flags));
        self.changed.notify_all();
    }

    /// Whether the thread has to end.
    pub fn is_stopped(&self) -> bool {
        lock(&self.flags).stop
    }

    /// Waits as long as `condition` holds, but not longer than `timeout`.
    fn wait_while(&self, timeout: Duration, condition: impl FnMut(&mut Flags) -> bool) {
        let flags = lock(&self.flags);
        let _ = self.changed.wait_timeout_while(flags, timeout, condition);
    }

    /// Sleeps, unless the thread has to end.
    pub fn sleep(&self, time: Duration) {
        self.wait_while(time, |flags| !flags.stop);
    }

    /// Waits for the result of an operation. It is cancelled after `timeout`, or
    /// when the thread has to end.
    pub fn wait<T>(self: &Arc<Self>, operation: &IAsyncOperation<T>, timeout: Duration) -> Result<T>
    where
        T: RuntimeType + 'static,
    {
        let ended = Arc::new(AtomicBool::new(false));
        let (flag, signal) = (ended.clone(), self.clone());
        let on_end = AsyncOperationCompletedHandler::new(move |_, _| {
            // Set under the lock. Otherwise, it could fall between the check and
            // the wait below, where nobody would hear it.
            signal.set(|_| flag.store(true, Ordering::Release));
            Ok(())
        });
        operation.SetCompleted(&on_end)?;
        let is_running = || !ended.load(Ordering::Acquire);
        self.wait_while(timeout, |flags| !flags.stop && is_running());
        if is_running() {
            let _ = operation.Cancel();
            return Err(ERROR_TIMEOUT.into());
        }
        operation.GetResults()
    }
}

/// Sends requests to a worker from anywhere, also from its own callbacks.
pub struct Outbox<R>(Sender<Option<R>>);

impl<R> Clone for Outbox<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R> Outbox<R> {
    /// Has no effect after the worker has ended.
    pub fn send(&self, request: R) {
        let _ = self.0.send(Some(request));
    }
}

/// Why a worker goes on.
#[derive(Debug, PartialEq, Eq)]
pub enum Wake<R> {
    Request(R),
    /// Nothing has come in time.
    Overdue,
    /// The thread has to end.
    End,
}

/// The worker's end of the queue. `None` in it stands for the end.
pub struct Requests<R> {
    queue: Receiver<Option<R>>,
    outbox: Outbox<R>,
    pub signal: Arc<Signal>,
}

impl<R> Requests<R> {
    /// Waits for the next request. `None` means that the thread has to end.
    pub fn next(&self) -> Option<R> {
        let request = self.queue.recv().ok().flatten();
        request.filter(|_| !self.signal.is_stopped())
    }

    /// The same for a thread that has to do all that it was asked for before it ends.
    pub fn next_to_finish(&self) -> Option<R> {
        self.queue.recv().ok().flatten()
    }

    /// Waits for the next request, but not longer than until `deadline`.
    pub fn next_until(&self, deadline: Option<Instant>) -> Wake<R> {
        let Some(deadline) = deadline else {
            return self.next().map_or(Wake::End, Wake::Request);
        };
        let left = deadline.saturating_duration_since(Instant::now());
        match self.queue.recv_timeout(left) {
            _ if self.signal.is_stopped() => Wake::End,
            Ok(Some(request)) => Wake::Request(request),
            Err(RecvTimeoutError::Timeout) => Wake::Overdue,
            Ok(None) | Err(RecvTimeoutError::Disconnected) => Wake::End,
        }
    }

    /// Waits for a request, and for more of them until `settle` has passed.
    pub fn next_batch(&self, settle: Duration) -> Option<Vec<R>> {
        let mut batch = vec![self.next()?];
        self.signal.sleep(settle);
        batch.extend(self.queue.try_iter().flatten());
        (!self.signal.is_stopped()).then_some(batch)
    }

    /// Like `next_until`, but takes everything that has come meanwhile.
    pub fn batch_until(&self, deadline: Option<Instant>) -> Wake<Vec<R>> {
        match self.next_until(deadline) {
            Wake::Request(first) => {
                let rest = self.queue.try_iter().flatten();
                Wake::Request(std::iter::once(first).chain(rest).collect())
            }
            Wake::Overdue => Wake::Overdue,
            Wake::End => Wake::End,
        }
    }

    pub fn outbox(&self) -> Outbox<R> {
        self.outbox.clone()
    }
}

/// Of all requests that set the same slider, only the last one matters.
pub fn latest_only<R>(mut batch: Vec<R>, is_slider: impl Fn(&R) -> bool) -> Vec<R> {
    let last = batch.iter().rposition(&is_slider);
    let mut index = 0..;
    batch.retain(|request| {
        let index = index.next();
        !is_slider(request) || index == last
    });
    batch
}

/// A value that workers write and the dock reads. The dock's window is told once
/// with `WM_SYSTEM_CHANGED`, and then not again until it has looked.
pub struct Board<T> {
    value: Mutex<T>,
    announced: AtomicBool,
    window: Option<WindowId>,
    message: u32,
}

impl<T: Clone + PartialEq> Board<T> {
    pub fn new(value: T, window: Option<WindowId>) -> Self {
        Self {
            value: Mutex::new(value),
            announced: AtomicBool::new(false),
            window,
            message: WM_SYSTEM_CHANGED,
        }
    }

    /// Tells the window with another message.
    pub fn with_message(mut self, message: u32) -> Self {
        self.message = message;
        self
    }

    /// Returns whether the window had to be told.
    pub fn write(&self, change: impl FnOnce(&mut T)) -> bool {
        let is_new = {
            let mut value = lock(&self.value);
            let before = value.clone();
            change(&mut value);
            *value != before
        };
        let is_first = is_new && !self.announced.swap(true, Ordering::AcqRel);
        if let Some(window) = self.window.filter(|_| is_first) {
            // SAFETY: posting to a window that is gone fails harmlessly.
            unsafe {
                let target = Some(hwnd(window));
                let _ = PostMessageW(target, self.message, WPARAM(0), LPARAM(0));
            }
        }
        is_first
    }

    pub fn read(&self) -> T {
        // First, so that anything after this is announced again.
        self.announced.store(false, Ordering::Release);
        lock(&self.value).clone()
    }

    /// Like `read`, but leaves nothing for the next time.
    pub fn take(&self) -> T
    where
        T: Default,
    {
        self.announced.store(false, Ordering::Release);
        std::mem::take(&mut *lock(&self.value))
    }
}

/// Marks the end of a thread, even after a panic.
struct Ending(Arc<Signal>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.set(|flags| flags.ended = true);
    }
}

/// A thread that serves requests until this value is dropped.
pub struct Worker<R> {
    outbox: Outbox<R>,
    signal: Arc<Signal>,
    thread: Option<JoinHandle<()>>,
    patience: Duration,
    has_to_finish: bool,
}

impl<R: Send + 'static> Worker<R> {
    /// Runs `serve` on a new thread, in the multithreaded apartment. It has to
    /// return when there is no next request.
    pub fn start(name: &str, serve: impl FnOnce(Requests<R>) + Send + 'static) -> Self {
        let (sender, queue) = channel();
        let (outbox, signal) = (Outbox(sender), Arc::new(Signal::default()));
        let requests = Requests {
            queue,
            outbox: outbox.clone(),
            signal: signal.clone(),
        };
        let ending = Ending(signal.clone());
        let thread = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _ending = ending;
                keep_com_loaded();
                // SAFETY: balanced below, after `serve` has released its objects.
                unsafe {
                    let com = CoInitializeEx(None, COINIT_MULTITHREADED);
                    serve(requests);
                    if com.is_ok() {
                        CoUninitialize();
                    }
                }
            })
            .map_err(|error| tracing::error!(%error, name, "cannot start a worker"))
            .ok();
        Self {
            outbox,
            signal,
            thread,
            patience: PATIENCE,
            has_to_finish: false,
        }
    }
}

impl<R> Worker<R> {
    /// Leaves the thread behind sooner, for one that has nothing to finish.
    pub fn with_patience(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    /// For one that saves something. It gets all of its time, also when the dock ends.
    pub fn that_finishes(mut self) -> Self {
        self.has_to_finish = true;
        self
    }

    fn patience(&self) -> Duration {
        if self.has_to_finish {
            self.patience
        } else {
            patience(self.patience)
        }
    }

    pub fn send(&self, request: R) {
        self.outbox.send(request);
    }

    /// Asks the thread to end. Dropping the worker waits for that.
    pub fn stop(&self) {
        self.signal.set(|flags| flags.stop = true);
        let _ = self.outbox.0.send(None);
    }
}

impl<R> Drop for Worker<R> {
    fn drop(&mut self) {
        self.stop();
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.signal
            .wait_while(self.patience(), |flags| !flags.ended);
        if lock(&self.signal.flags).ended {
            let _ = thread.join();
        } else {
            tracing::warn!(name = thread.thread().name(), "left a worker behind");
        }
    }
}

// ----- threads with messages ----------------------------------------------

/// A thread with a queue of messages, without which Windows calls no hook.
pub struct MessageThread {
    /// Its number, as soon as it has a queue. Closed when it has ended.
    number: Receiver<u32>,
    /// `None` if there was none to be had, and after the end.
    thread: Option<JoinHandle<()>>,
}

impl MessageThread {
    /// Such a thread has nothing to finish, so it is left behind sooner.
    pub const PATIENCE: Duration = Duration::from_millis(200);

    /// Runs `serve` on a new thread. It has to return after `WM_QUIT`.
    pub fn start(
        name: &str,
        priority: THREAD_PRIORITY,
        serve: impl FnOnce() + Send + 'static,
    ) -> Self {
        let (ready, number) = channel();
        let run = move || {
            // SAFETY: the handle always means this thread, and the message can be written.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), priority);
                // This creates the queue. A message to a thread without one is lost.
                let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
                let _ = ready.send(GetCurrentThreadId());
            }
            serve();
            drop(ready);
        };
        let thread = std::thread::Builder::new().name(name.to_owned()).spawn(run);
        let thread = thread
            .map_err(|error| tracing::error!(%error, name, "cannot start a thread"))
            .ok();
        Self { number, thread }
    }

    /// Asks the thread to end, and waits for it unless it hangs. Dropping it does the same.
    pub fn end(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        if let Ok(number) = self.number.recv() {
            // SAFETY: the thread is still there, because it was not joined.
            unsafe {
                let _ = PostThreadMessageW(number, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        match self.number.recv_timeout(Self::PATIENCE) {
            Err(RecvTimeoutError::Timeout) => {
                tracing::warn!(name = thread.thread().name(), "left a thread behind");
            }
            _ => drop(thread.join()),
        }
    }
}

impl Drop for MessageThread {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{implement, Ref, HRESULT};
    use windows::Win32::Foundation::E_NOTIMPL;
    use windows_future::{AsyncStatus, IAsyncInfo, IAsyncInfo_Impl, IAsyncOperation_Impl};

    const SOON: Duration = Duration::from_millis(500);
    const LONG: Duration = Duration::from_secs(30);

    /// An operation that never ends, like one of a driver that hangs.
    #[implement(IAsyncOperation<u32>, IAsyncInfo)]
    struct Endless {
        cancelled: Arc<AtomicBool>,
    }

    impl IAsyncInfo_Impl for Endless_Impl {
        fn Id(&self) -> Result<u32> {
            Ok(1)
        }
        fn Status(&self) -> Result<AsyncStatus> {
            Ok(AsyncStatus::Started)
        }
        fn ErrorCode(&self) -> Result<HRESULT> {
            Ok(HRESULT(0))
        }
        fn Cancel(&self) -> Result<()> {
            self.cancelled.store(true, Ordering::Release);
            Ok(())
        }
        fn Close(&self) -> Result<()> {
            Ok(())
        }
    }

    impl IAsyncOperation_Impl<u32> for Endless_Impl {
        fn SetCompleted(&self, _: Ref<AsyncOperationCompletedHandler<u32>>) -> Result<()> {
            Ok(())
        }
        fn Completed(&self) -> Result<AsyncOperationCompletedHandler<u32>> {
            Err(E_NOTIMPL.into())
        }
        fn GetResults(&self) -> Result<u32> {
            Err(E_NOTIMPL.into())
        }
    }

    fn endless() -> (IAsyncOperation<u32>, Arc<AtomicBool>) {
        let cancelled = Arc::new(AtomicBool::new(false));
        let operation = Endless {
            cancelled: cancelled.clone(),
        };
        (operation.into(), cancelled)
    }

    #[test]
    fn an_operation_gives_its_result_or_its_error() {
        let signal = Arc::new(Signal::default());
        let ready = IAsyncOperation::ready(Ok(7u32));
        assert_eq!(signal.wait(&ready, LONG).unwrap(), 7);
        let slow = IAsyncOperation::spawn(|| {
            std::thread::sleep(Duration::from_millis(30));
            Ok(8u32)
        });
        assert_eq!(signal.wait(&slow, LONG).unwrap(), 8);
        let failed = IAsyncOperation::<u32>::spawn(|| Err(E_NOTIMPL.into()));
        assert_eq!(signal.wait(&failed, LONG).unwrap_err().code(), E_NOTIMPL);
    }

    #[test]
    fn an_endless_operation_is_cancelled_in_time() {
        let signal = Arc::new(Signal::default());
        let (operation, cancelled) = endless();
        let start = Instant::now();
        assert!(signal.wait(&operation, Duration::from_millis(60)).is_err());
        assert!(start.elapsed() >= Duration::from_millis(60));
        assert!(start.elapsed() < SOON);
        assert!(cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn a_worker_answers_in_order() {
        let (answers, results) = channel();
        let worker = Worker::start("test", move |requests: Requests<u32>| {
            while let Some(request) = requests.next() {
                answers.send(request * 2).unwrap();
            }
        });
        (1..=5).for_each(|n| worker.send(n));
        let results: Vec<_> = results.iter().take(5).collect();
        assert_eq!(results, [2, 4, 6, 8, 10]);
    }

    /// Callbacks from Windows hold their own end of the queue.
    #[test]
    fn a_waiting_worker_ends_although_others_can_still_send_to_it() {
        let (outbox, outboxes) = channel();
        let worker = Worker::start("test", move |requests: Requests<u32>| {
            outbox.send(requests.outbox()).unwrap();
            while requests.next().is_some() {}
        });
        let outbox = outboxes.recv().unwrap();
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < SOON);
        outbox.send(1); // Too late, and harmless.
    }

    #[test]
    fn stopping_interrupts_an_operation_and_skips_what_is_left() {
        let (operation, cancelled) = endless();
        let (started, starts) = channel();
        let worker = Worker::start("test", move |requests: Requests<u32>| {
            while let Some(request) = requests.next() {
                started.send(request).unwrap();
                assert!(requests.signal.wait(&operation, LONG).is_err());
            }
        });
        (1..=9).for_each(|n| worker.send(n));
        assert_eq!(starts.recv(), Ok(1));
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < SOON);
        assert!(cancelled.load(Ordering::Acquire));
        assert_eq!(starts.try_iter().count(), 0, "the others never start");
    }

    /// Such as WMI while its service does not answer.
    #[test]
    fn a_call_that_cannot_be_interrupted_does_not_block_the_exit() {
        let (release, released) = channel::<()>();
        let (started, starts) = channel();
        let worker = Worker::start("test", move |requests: Requests<u32>| {
            requests.next();
            started.send(()).unwrap();
            let _ = released.recv();
        })
        .with_patience(Duration::from_millis(50));
        worker.send(1);
        starts.recv().unwrap();
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < SOON);
        drop(release);
    }

    #[test]
    fn all_threads_together_do_not_hold_up_an_exit() {
        let ms = Duration::from_millis;
        assert_eq!(shortened(ms(150), None), ms(150), "the dock goes on");
        assert_eq!(shortened(ms(150), Some(ms(0))), TOGETHER);
        assert_eq!(shortened(ms(20), Some(ms(0))), ms(20), "never longer");
        assert_eq!(shortened(ms(150), Some(ms(30))), TOGETHER - ms(30));
        // Whoever comes last has only to notice that it is over.
        for late in [36, 40, 5000] {
            assert_eq!(shortened(ms(300), Some(ms(late))), A_MOMENT);
        }
        // Ten of them, and each of them hangs.
        let waited = (0..10).fold(ms(0), |all, _| all + shortened(ms(300), Some(all)));
        assert!(waited <= ms(100), "{waited:?}");
    }

    /// The test starts itself again, as the program that hangs.
    #[test]
    fn a_dock_that_hangs_at_its_end_is_gone_soon() {
        const ROLE: &str = "RUST_DOCK_TEST_HANGS";
        if std::env::var_os(ROLE).is_some() {
            end_at_the_latest(Duration::from_millis(50));
            std::thread::sleep(LONG);
            std::process::exit(1);
        }
        let start = Instant::now();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(ROLE, "yes")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(start.elapsed() < LONG / 2);
    }

    #[test]
    fn a_worker_can_wait_for_a_moment_only() {
        let (answers, results) = channel();
        let worker = Worker::start("test", move |requests: Requests<u32>| {
            let soon = || Some(Instant::now() + Duration::from_millis(40));
            answers.send(requests.next_until(soon())).unwrap();
            answers.send(requests.next_until(None)).unwrap();
            let past = Instant::now() - Duration::from_millis(40);
            answers.send(requests.next_until(Some(past))).unwrap();
            let late = Instant::now() + LONG;
            answers.send(requests.next_until(Some(late))).unwrap();
        });
        assert_eq!(results.recv().unwrap(), Wake::Overdue);
        worker.send(3);
        assert_eq!(results.recv().unwrap(), Wake::Request(3));
        assert_eq!(results.recv().unwrap(), Wake::Overdue);
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < SOON);
        assert_eq!(results.recv().unwrap(), Wake::End);
    }

    #[test]
    fn a_batch_collects_what_arrives_while_it_settles() {
        let (batches, results) = channel();
        let worker = Worker::start("test", move |requests: Requests<u32>| {
            while let Some(batch) = requests.next_batch(Duration::from_millis(40)) {
                batches.send(batch).unwrap();
            }
        });
        (1..=6).for_each(|n| worker.send(n));
        assert_eq!(results.recv().unwrap(), [1, 2, 3, 4, 5, 6]);
        worker.send(7);
        assert_eq!(results.recv().unwrap(), [7]);
        let start = Instant::now();
        worker.send(8);
        drop(worker);
        assert!(start.elapsed() < SOON);
    }

    #[test]
    fn a_board_is_announced_once_until_it_is_read() {
        let board = Board::new(1, None);
        assert!(!board.write(|value| *value = 1), "nothing new");
        assert!(board.write(|value| *value = 2));
        assert!(!board.write(|value| *value = 3), "still unread");
        assert_eq!(board.read(), 3);
        assert!(!board.write(|_| ()));
        assert!(board.write(|value| *value = 4));
    }

    #[test]
    fn only_the_last_value_of_a_slider_counts() {
        let is_slider = |n: &i32| *n >= 10;
        assert_eq!(latest_only(vec![10, 1, 11, 2, 12], is_slider), [1, 2, 12]);
        assert_eq!(latest_only(vec![1, 2], is_slider), [1, 2]);
        assert_eq!(latest_only(vec![10], is_slider), [10]);
        assert!(latest_only(vec![], is_slider).is_empty());
    }
}
