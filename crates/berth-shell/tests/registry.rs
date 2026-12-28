use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::rc::Rc;

use berth_render::sink::FrameSink;
use berth_shell::host::{CanvasHost, InputHandler, ShortcutFallback};
use berth_shell::registry::{ContainerId, SlotContainer, SlotRegistry};
use berth_shell::types::{AccessibleSnapshot, NativeView, RectPx, SlotId};

type Log = Rc<RefCell<Vec<String>>>;

struct FakeContainer {
    name: &'static str,
    log: Log,
}

impl SlotContainer for FakeContainer {
    fn attach(&mut self, view: NativeView) {
        self.log
            .borrow_mut()
            .push(format!("{} attach {view:?}", self.name));
    }
    fn detach(&mut self, view: NativeView) {
        self.log
            .borrow_mut()
            .push(format!("{} detach {view:?}", self.name));
    }
}

struct FakeCanvas {
    id: isize,
    log: Log,
    focused: bool,
}

impl Drop for FakeCanvas {
    fn drop(&mut self) {
        self.log
            .borrow_mut()
            .push(format!("drop canvas {}", self.id));
    }
}

impl CanvasHost for FakeCanvas {
    fn set_size(&mut self, _: (u32, u32), _: f64) {}
    fn frame_sink(&mut self) -> &mut dyn FrameSink {
        unimplemented!("not used by the registry")
    }
    fn set_input_handler(&mut self, _: Box<dyn InputHandler>) {}
    fn set_ime_cursor_rect(&mut self, _: RectPx) {}
    fn set_accessible_text(&mut self, _: AccessibleSnapshot) {}
    fn request_focus(&mut self) {
        self.focused = true;
        self.log
            .borrow_mut()
            .push(format!("focus canvas {}", self.id));
    }
    fn has_focus(&self) -> bool {
        self.focused
    }
    fn raw_shortcut_fallback(&mut self, _: ShortcutFallback) {}
    fn native_view(&self) -> NativeView {
        NativeView::Win32(NonZeroIsize::new(self.id).unwrap())
    }
}

fn view(id: isize) -> String {
    format!("{:?}", NativeView::Win32(NonZeroIsize::new(id).unwrap()))
}

fn setup() -> (SlotRegistry<FakeContainer>, Log) {
    (SlotRegistry::new(), Rc::new(RefCell::new(Vec::new())))
}

fn container(name: &'static str, log: &Log) -> FakeContainer {
    FakeContainer {
        name,
        log: log.clone(),
    }
}

fn canvas(id: isize, log: &Log) -> Box<dyn CanvasHost> {
    Box::new(FakeCanvas {
        id,
        log: log.clone(),
        focused: false,
    })
}

#[test]
fn mount_then_container_attaches() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    assert!(log.borrow().is_empty());
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    assert_eq!(*log.borrow(), vec![format!("A attach {}", view(11))]);
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(1)));
}

#[test]
fn container_then_mount_attaches() {
    let (mut reg, log) = setup();
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.mount(SlotId(1), canvas(11, &log));
    assert_eq!(*log.borrow(), vec![format!("A attach {}", view(11))]);
}

#[test]
fn newest_container_wins_and_old_one_releases() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    reg.container_dropped(ContainerId(1));
    assert_eq!(
        *log.borrow(),
        vec![
            format!("A attach {}", view(11)),
            format!("A detach {}", view(11)),
            format!("B attach {}", view(11)),
        ]
    );
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(2)));
}

#[test]
fn dropping_the_active_container_falls_back_to_another() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    reg.container_dropped(ContainerId(2));
    assert_eq!(
        log.borrow().last().unwrap(),
        &format!("A attach {}", view(11))
    );
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(1)));
}

#[test]
fn swapping_slots_moves_both_canvases() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.mount(SlotId(2), canvas(22, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_slot(ContainerId(2), Some(SlotId(2)));
    reg.container_slot(ContainerId(1), Some(SlotId(2)));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    assert_eq!(reg.attached_to(SlotId(1)), Some(ContainerId(2)));
    assert_eq!(reg.attached_to(SlotId(2)), Some(ContainerId(1)));
    assert!(!log.borrow().iter().any(|l| l.starts_with("drop")));
}

#[test]
fn unmount_detaches_and_returns_canvas() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    let c = reg.unmount(SlotId(1)).expect("canvas");
    assert_eq!(
        log.borrow().last().unwrap(),
        &format!("A detach {}", view(11))
    );
    assert_eq!(reg.attached_to(SlotId(1)), None);
    drop(c);
    assert_eq!(log.borrow().last().unwrap(), "drop canvas 11");
}

#[test]
fn remounting_a_slot_replaces_the_old_canvas() {
    let (mut reg, log) = setup();
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.mount(SlotId(1), canvas(11, &log));
    reg.mount(SlotId(1), canvas(12, &log));
    assert_eq!(
        *log.borrow(),
        vec![
            format!("A attach {}", view(11)),
            format!("A detach {}", view(11)),
            "drop canvas 11".to_owned(),
            format!("A attach {}", view(12)),
        ]
    );
}

#[test]
fn focused_canvas_regains_focus_after_swap() {
    let (mut reg, log) = setup();
    reg.mount(
        SlotId(1),
        Box::new(FakeCanvas {
            id: 11,
            log: log.clone(),
            focused: true,
        }),
    );
    reg.mount(SlotId(2), canvas(22, &log));
    reg.container_created(ContainerId(1), container("A", &log));
    reg.container_created(ContainerId(2), container("B", &log));
    reg.container_slot(ContainerId(1), Some(SlotId(1)));
    reg.container_slot(ContainerId(2), Some(SlotId(2)));
    log.borrow_mut().clear();
    reg.container_slot(ContainerId(1), Some(SlotId(2)));
    reg.container_slot(ContainerId(2), Some(SlotId(1)));
    let log = log.borrow();
    let attach = log
        .iter()
        .position(|l| l == &format!("B attach {}", view(11)))
        .expect("11 re-attached");
    let focus = log
        .iter()
        .position(|l| l == "focus canvas 11")
        .expect("11 refocused");
    assert!(focus > attach, "{log:?}");
    assert!(!log.iter().any(|l| l == "focus canvas 22"), "{log:?}");
}

/// 分屏：分的时候原来那栏的容器也重建；焦点归新的一栏，不管谁先挂上。
#[test]
fn a_new_column_takes_the_focus_whichever_mounts_first() {
    for new_first in [true, false] {
        let (mut reg, log) = setup();
        let old = FakeCanvas {
            id: 11,
            log: log.clone(),
            focused: true,
        };
        reg.mount(SlotId(1), Box::new(old));
        reg.container_created(ContainerId(1), container("A", &log));
        reg.container_slot(ContainerId(1), Some(SlotId(1)));
        reg.mount(SlotId(2), canvas(22, &log));
        reg.focus(SlotId(2));
        assert!(!log.borrow().iter().any(|l| l.starts_with("focus")));
        reg.container_created(ContainerId(2), container("B", &log));
        reg.container_created(ContainerId(3), container("C", &log));
        let mut mounts = [(ContainerId(2), SlotId(1)), (ContainerId(3), SlotId(2))];
        if new_first {
            mounts.reverse();
        }
        for (c, s) in mounts {
            reg.container_slot(c, Some(s));
        }
        reg.container_dropped(ContainerId(1));
        let log = log.borrow();
        assert!(log.iter().any(|l| l == "focus canvas 22"), "{log:?}");
        // 假画布不会因为别人得焦而失焦，所以新栏先挂上时旧的还自称有焦点；真的画布会失焦。
        if !new_first {
            assert!(!log.iter().any(|l| l == "focus canvas 11"), "{log:?}");
        }
        drop(log);
        // 已经挂着的：当场给。
        reg.focus(SlotId(1));
    }
}

/// 拿出来叫焦点再放回：放回之后还在、还挂着；这期间这一格挂了新的就留新的。
#[test]
fn a_taken_canvas_goes_back() {
    let (mut reg, log) = setup();
    reg.mount(SlotId(1), canvas(11, &log));
    let c = reg.take_canvas(SlotId(1)).expect("taken");
    assert!(reg.canvas_mut(SlotId(1)).is_none());
    reg.put_back(SlotId(1), c);
    assert!(reg.canvas_mut(SlotId(1)).is_some());
    let old = reg.take_canvas(SlotId(1)).unwrap();
    reg.mount(SlotId(1), canvas(12, &log));
    reg.put_back(SlotId(1), old);
    assert_eq!(
        reg.canvas_mut(SlotId(1)).map(|c| c.native_view()),
        Some(canvas(12, &log).native_view())
    );
}
