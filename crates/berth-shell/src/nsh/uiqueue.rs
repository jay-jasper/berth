//! macOS：回 UI 线程的工作队列，挂在 run loop 上的高优先级 source 上（S1b 规格 5.5）。
//! P0a 用 `dispatch_async` 到主队列，按键延迟的尾部就在这一跳的排队里（spike-report 第 8 项）。
//!
//! 语义与 `post_ui` 一致：任意线程可投递；按投递顺序执行；总是推迟到 run loop 的下一轮
//!（在队列里的闭包执行时再投递的，排到下一轮）。

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Mutex;

type Job = Box<dyn FnOnce() + Send>;

#[allow(non_camel_case_types)]
type CFRunLoopRef = *mut c_void;
#[allow(non_camel_case_types)]
type CFRunLoopSourceRef = *mut c_void;
#[allow(non_camel_case_types)]
type CFStringRef = *const c_void;

#[repr(C)]
struct CFRunLoopSourceContext {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> CFStringRef>,
    equal: Option<extern "C" fn(*const c_void, *const c_void) -> u8>,
    hash: Option<extern "C" fn(*const c_void) -> usize>,
    schedule: Option<extern "C" fn(*mut c_void, CFRunLoopRef, CFStringRef)>,
    cancel: Option<extern "C" fn(*mut c_void, CFRunLoopRef, CFStringRef)>,
    perform: Option<extern "C" fn(*mut c_void)>,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;
    #[cfg(test)]
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopGetMain() -> CFRunLoopRef;
    #[cfg(test)]
    fn CFRunLoopRun();
    #[cfg(test)]
    fn CFRunLoopStop(rl: CFRunLoopRef);
    fn CFRunLoopWakeUp(rl: CFRunLoopRef);
    fn CFRunLoopSourceCreate(
        allocator: *const c_void,
        order: isize,
        context: *mut CFRunLoopSourceContext,
    ) -> CFRunLoopSourceRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopSourceSignal(source: CFRunLoopSourceRef);
}

/// 一个 run loop 的引用（CoreFoundation 的 run loop 引用可在任意线程 stop / wake up）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct RunLoop(CFRunLoopRef);

// SAFETY: CoreFoundation 的 run loop 引用可在任意线程 stop / wake up / 作为 source 的目标。
unsafe impl Send for RunLoop {}
// SAFETY: 同上。
unsafe impl Sync for RunLoop {}

impl RunLoop {
    #[cfg(test)]
    pub(crate) fn current() -> RunLoop {
        // SAFETY: 总是返回当前线程的 run loop。
        RunLoop(unsafe { CFRunLoopGetCurrent() })
    }

    pub(crate) fn main() -> RunLoop {
        // SAFETY: 总是返回主线程的 run loop。
        RunLoop(unsafe { CFRunLoopGetMain() })
    }

    /// 在当前线程上跑 run loop，直到 `stop`（测试用）。
    #[cfg(test)]
    pub(crate) fn run() {
        // SAFETY: 运行当前线程的 run loop。
        unsafe { CFRunLoopRun() }
    }

    #[cfg(test)]
    pub(crate) fn stop(self) {
        // SAFETY: 可从任意线程调用。
        unsafe { CFRunLoopStop(self.0) }
    }
}

struct Inner {
    jobs: Mutex<VecDeque<Job>>,
}

/// run loop 的 perform 回调：取空当前队列依次执行。执行中再投递的进新队列，source 已被
/// 重新 signal，下一轮再执行。
extern "C" fn perform(info: *mut c_void) {
    // SAFETY: info 是 `UiQueue::new` 泄漏出的 `Inner`，永远有效。
    let inner = unsafe { &*(info as *const Inner) };
    let batch = std::mem::take(&mut *inner.jobs.lock().unwrap_or_else(|e| e.into_inner()));
    for job in batch {
        job();
    }
}

pub(crate) struct UiQueue {
    run_loop: RunLoop,
    source: CFRunLoopSourceRef,
    inner: &'static Inner,
}

// SAFETY: 队列有锁；CFRunLoopSourceSignal 与 CFRunLoopWakeUp 可从任意线程调用。
unsafe impl Send for UiQueue {}
// SAFETY: 同上。
unsafe impl Sync for UiQueue {}

impl UiQueue {
    /// 在 `run_loop` 上挂一个 order 很小（先于其他 source 处理）的 source，加在 common modes
    /// 里（拖窗口、拖分隔条时的 event tracking 模式也会处理）。source 与队列存活到进程结束。
    pub(crate) fn new(run_loop: RunLoop) -> UiQueue {
        let inner: &'static Inner = Box::leak(Box::new(Inner {
            jobs: Mutex::new(VecDeque::new()),
        }));
        let mut ctx = CFRunLoopSourceContext {
            version: 0,
            info: inner as *const Inner as *mut c_void,
            retain: None,
            release: None,
            copy_description: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(perform),
        };
        // SAFETY: 上下文在调用期间有效（CoreFoundation 复制它）；info 永远有效。
        let source = unsafe { CFRunLoopSourceCreate(std::ptr::null(), -1000, &mut ctx) };
        assert!(!source.is_null(), "CFRunLoopSourceCreate failed");
        // SAFETY: run loop 与 source 都有效。
        unsafe { CFRunLoopAddSource(run_loop.0, source, kCFRunLoopCommonModes) };
        UiQueue {
            run_loop,
            source,
            inner,
        }
    }

    pub(crate) fn post(&self, job: Job) {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(job);
        // SAFETY: source 与 run loop 存活到进程结束；两个调用都可跨线程。
        unsafe {
            CFRunLoopSourceSignal(self.source);
            CFRunLoopWakeUp(self.run_loop.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct SendLoop(RunLoop);
    // SAFETY: CFRunLoopStop / WakeUp 可以从任意线程调用。
    unsafe impl Send for SendLoop {}

    #[test]
    fn posted_closures_run_in_order() {
        let rl = RunLoop::current();
        let q = Arc::new(UiQueue::new(rl));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (q2, seen2, stop) = (q.clone(), seen.clone(), SendLoop(rl));
        std::thread::spawn(move || {
            let stop = stop;
            for i in 0..1000 {
                let seen = seen2.clone();
                q2.post(Box::new(move || seen.lock().unwrap().push(i)));
            }
            let rl = SendLoop(stop.0);
            q2.post(Box::new(move || {
                let rl = rl;
                rl.0.stop();
            }));
        });
        RunLoop::run();
        assert_eq!(*seen.lock().unwrap(), (0..1000).collect::<Vec<_>>());
    }

    #[test]
    fn post_from_the_loop_thread_is_deferred() {
        let rl = RunLoop::current();
        let q = Arc::new(UiQueue::new(rl));
        let log = Arc::new(Mutex::new(Vec::new()));
        let (q2, log2) = (q.clone(), log.clone());
        q.post(Box::new(move || {
            let log3 = log2.clone();
            let stop = SendLoop(rl);
            q2.post(Box::new(move || {
                log3.lock().unwrap().push("inner");
                let stop = stop;
                stop.0.stop();
            }));
            log2.lock().unwrap().push("outer");
        }));
        RunLoop::run();
        assert_eq!(*log.lock().unwrap(), ["outer", "inner"]);
    }
}
