//! 画布槽位注册表：画布归它所有，按 slot 挂进 nsh 创建的容器（平台无关的挂载逻辑）。
//!
//! 规则：一个画布任何时刻至多挂在一个容器里；同一 slot 有多个容器时，最后一个声明该 slot 的容器胜出；
//! 容器销毁时若画布挂在它上面就解绑，并改挂到其余声明该 slot 的容器中最后声明的那个。

use std::collections::{HashMap, HashSet};

use crate::host::CanvasHost;
use crate::types::{NativeView, SlotId};

pub trait SlotContainer {
    fn attach(&mut self, view: NativeView);
    fn detach(&mut self, view: NativeView);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContainerId(pub u64);

struct Entry<C> {
    container: C,
    slot: Option<SlotId>,
    declared: u64,
}

pub struct SlotRegistry<C: SlotContainer> {
    canvases: HashMap<SlotId, Box<dyn CanvasHost>>,
    containers: HashMap<ContainerId, Entry<C>>,
    attached: HashMap<SlotId, ContainerId>,
    /// 解绑时有焦点的画布：再挂上时把焦点还给它（macOS / GTK 移除第一响应者时焦点会丢）。
    refocus: HashSet<SlotId>,
    /// 还没挂上、挂上就要焦点的画布（刚分出来的一栏）。等着它时，被重建的别的画布不抢回焦点。
    wanted: Option<SlotId>,
    counter: u64,
}

impl<C: SlotContainer> Default for SlotRegistry<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: SlotContainer> SlotRegistry<C> {
    pub fn new() -> Self {
        SlotRegistry {
            canvases: HashMap::new(),
            containers: HashMap::new(),
            attached: HashMap::new(),
            refocus: HashSet::new(),
            wanted: None,
            counter: 0,
        }
    }

    /// 挂载画布；已有同 slot 的画布时先解绑并 drop 旧的。
    pub fn mount(&mut self, slot: SlotId, canvas: Box<dyn CanvasHost>) {
        drop(self.unmount(slot));
        self.canvases.insert(slot, canvas);
        self.reconcile(slot);
    }

    /// 解绑并交还画布。
    pub fn unmount(&mut self, slot: SlotId) -> Option<Box<dyn CanvasHost>> {
        self.detach_current(slot);
        self.refocus.remove(&slot);
        self.wanted.take_if(|w| *w == slot);
        self.canvases.remove(&slot)
    }

    pub fn container_created(&mut self, id: ContainerId, container: C) {
        self.containers.insert(
            id,
            Entry {
                container,
                slot: None,
                declared: 0,
            },
        );
    }

    /// 容器收到 / 失去 slot 属性。
    pub fn container_slot(&mut self, id: ContainerId, slot: Option<SlotId>) {
        self.counter += 1;
        let counter = self.counter;
        let Some(entry) = self.containers.get_mut(&id) else {
            return;
        };
        let old = std::mem::replace(&mut entry.slot, slot);
        entry.declared = counter;
        if let Some(old) = old.filter(|o| Some(*o) != slot) {
            self.reconcile(old);
        }
        if let Some(slot) = slot {
            self.reconcile(slot);
        }
    }

    pub fn container_dropped(&mut self, id: ContainerId) {
        let Some(slot) = self.containers.get(&id).and_then(|e| e.slot) else {
            self.containers.remove(&id);
            return;
        };
        if self.attached.get(&slot) == Some(&id) {
            self.detach_current(slot);
        }
        self.containers.remove(&id);
        self.reconcile(slot);
    }

    pub fn attached_to(&self, slot: SlotId) -> Option<ContainerId> {
        self.attached.get(&slot).copied()
    }

    pub fn canvas_mut(&mut self, slot: SlotId) -> Option<&mut (dyn CanvasHost + 'static)> {
        self.canvases.get_mut(&slot).map(|c| c.as_mut())
    }

    /// 暂时把画布拿出来（调用它的时候不借着注册表：它的回调可能又要用注册表）；用完 `put_back`。
    pub fn take_canvas(&mut self, slot: SlotId) -> Option<Box<dyn CanvasHost>> {
        self.canvases.remove(&slot)
    }

    /// 放回 `take_canvas` 拿出来的画布（那一格这期间又挂了新的：留新的，丢掉旧的）。
    pub fn put_back(&mut self, slot: SlotId, canvas: Box<dyn CanvasHost>) {
        self.canvases.entry(slot).or_insert(canvas);
    }

    fn newest_container(&self, slot: SlotId) -> Option<ContainerId> {
        self.containers
            .iter()
            .filter(|(_, e)| e.slot == Some(slot))
            .max_by_key(|(_, e)| e.declared)
            .map(|(id, _)| *id)
    }

    /// 把键盘焦点给 `slot`；还没挂上的，挂上时给。
    pub fn focus(&mut self, slot: SlotId) {
        self.refocus.clear();
        self.wanted = None;
        if !self.attached.contains_key(&slot) {
            self.wanted = Some(slot);
        } else if let Some(canvas) = self.canvases.get_mut(&slot) {
            canvas.request_focus();
        }
    }

    fn detach_current(&mut self, slot: SlotId) {
        let Some(id) = self.attached.remove(&slot) else {
            return;
        };
        let (Some(canvas), Some(entry)) = (self.canvases.get(&slot), self.containers.get_mut(&id))
        else {
            return;
        };
        if canvas.has_focus() && self.wanted.is_none() {
            self.refocus.insert(slot);
        }
        entry.container.detach(canvas.native_view());
    }

    fn reconcile(&mut self, slot: SlotId) {
        let desired = if self.canvases.contains_key(&slot) {
            self.newest_container(slot)
        } else {
            None
        };
        if self.attached.get(&slot).copied() == desired {
            return;
        }
        self.detach_current(slot);
        let Some(id) = desired else {
            return;
        };
        let view = self.canvases[&slot].native_view();
        if let Some(entry) = self.containers.get_mut(&id) {
            entry.container.attach(view);
            self.attached.insert(slot, id);
            let wanted = self.wanted.take_if(|w| *w == slot).is_some();
            if (self.refocus.remove(&slot) || wanted)
                && let Some(canvas) = self.canvases.get_mut(&slot)
            {
                canvas.request_focus();
            }
        }
    }
}
