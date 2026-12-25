//! macOS 的原生控件（原生风格 spec §3 的补充）：表单里的开关、分段控件、下拉、滑块、按钮用 AppKit 自己的，
//! 照 nsh 的原生组件接口注册（`native("berth.switch")` 之类）。属性、事件都是 JSON：
//! - `berth.switch`：on、label；事件 change {on}
//! - `berth.segmented`：labels、selected；事件 change {index}
//! - `berth.popup`：items、selected；事件 change {index}
//! - `berth.slider`：min、max、value；松手时事件 change {value}
//! - `berth.button`：title、kind（primary / danger / secondary）、enabled；事件 press
//!
//! 都认 `dark`：按 Berth 的主题深浅画（主题和系统的深浅可以不一样）。

use std::cell::RefCell;
use std::rc::Rc;

use nsh_platform_macos::{ComponentContext, Components, FocusDirection, NativeComponent};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSBezelStyle, NSButton, NSColor, NSControl, NSControlSize,
    NSPopUpButton, NSSegmentSwitchTracking, NSSegmentedControl, NSSlider, NSSwitch, NSView,
};
use objc2_foundation::{NSRect, NSString};
use serde_json::{Value, json};

use super::{
    NATIVE_BUTTON as BUTTON, NATIVE_POPUP as POPUP, NATIVE_SEGMENTED as SEGMENTED,
    NATIVE_SLIDER as SLIDER, NATIVE_SWITCH as SWITCH,
};

define_class!(
    /// 控件的 target：被点、被拨、被拖了调回调。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<Box<dyn Fn()>>>]
    #[name = "BerthControlTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(act:))]
        fn act(&self, _sender: &AnyObject) {
            if let Some(f) = self.ivars().borrow().as_ref() {
                f();
            }
        }
    }
);

impl Target {
    /// 给 `control` 接上：动了就调 `f`。target 是弱引用，返回的要一直留着。
    fn attach(mtm: MainThreadMarker, control: &NSControl, f: Box<dyn Fn()>) -> Retained<Target> {
        let this = Target::alloc(mtm).set_ivars(RefCell::new(Some(f)));
        let t: Retained<Target> = unsafe { msg_send![super(this), init] };
        unsafe {
            control.setTarget(Some(&t));
            control.setAction(Some(sel!(act:)));
        }
        t
    }
}

thread_local! {
    /// 活着的控件和它们的组件：焦点在哪个控件上时，Tab 交回 nsh。
    static CONTROLS: RefCell<Vec<(objc2::rc::Weak<NSControl>, ComponentContext)>> =
        const { RefCell::new(Vec::new()) };
}

fn track(view: &Retained<NSControl>, cx: &ComponentContext) {
    CONTROLS.with(|c| {
        let mut c = c.borrow_mut();
        c.retain(|(w, _)| w.load().is_some());
        c.push((objc2::rc::Weak::from_retained(view), cx.clone()));
    });
}

/// 键盘焦点在我们的哪个控件上（它的组件）。
fn focused_control(e: &objc2_app_kit::NSEvent) -> Option<ComponentContext> {
    let responder = e.window(mtm()).and_then(|w| w.firstResponder())?;
    let at = Retained::as_ptr(&responder).cast::<NSControl>();
    CONTROLS.with(|c| {
        c.borrow().iter().find_map(|(w, cx)| {
            w.load()
                .filter(|v| std::ptr::eq(Retained::as_ptr(v), at))
                .map(|_| cx.clone())
        })
    })
}

/// 焦点在原生控件上时按 Tab / Shift+Tab：交回 nsh 走到下一个 / 上一个（AppKit 自己不知道 nsh 的焦点顺序）。
fn install_tab_monitor() {
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags};
    let block = block2::RcBlock::new(|event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit 给的事件在这个回调里有效。
        let e = unsafe { event.as_ref() };
        if e.keyCode() == 48
            && let Some(cx) = focused_control(e)
        {
            match e.modifierFlags().contains(NSEventModifierFlags::Shift) {
                true => cx.focus_previous(),
                false => cx.focus_next(),
            }
            return std::ptr::null_mut();
        }
        event.as_ptr()
    });
    // SAFETY: 回调返回的是收到的事件或空指针。监视器跟着程序一辈子，不移除。
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block)
    };
    std::mem::forget(monitor);
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("components are made on the main thread")
}

/// 照 Berth 的主题深浅画。
fn set_dark(view: &NSView, dark: bool) {
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    view.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}

/// 控件按内容定好大小，告诉 nsh。
fn fit(cx: &ComponentContext, control: &NSControl) {
    control.sizeToFit();
    let size = control.frame().size;
    cx.set_size(size.width as f32, size.height as f32);
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn index(v: Option<&Value>) -> isize {
    v.and_then(Value::as_i64).unwrap_or(-1) as isize
}

struct Control {
    view: Retained<NSControl>,
    cx: ComponentContext,
    _target: Retained<Target>,
    kind: &'static str,
    /// 选中第几个、滑块的值：属性到的先后不定，选项、范围到了再套一次。
    selected: isize,
    value: f64,
    /// 滑块的步长（松手时照它取整）。
    step: Rc<std::cell::Cell<f64>>,
    /// 主题的强调色；按钮的种类（primary / danger / secondary）。
    accent: Option<Retained<NSColor>>,
    button: String,
}

impl NativeComponent for Control {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.view.clone())
    }

    /// Tab 到了：键盘交给 AppKit 的控件（空格拨开关、方向键拖滑块、换分段）。
    fn focus(&mut self, _direction: FocusDirection) -> bool {
        self.view
            .window()
            .is_some_and(|w| w.makeFirstResponder(Some(&self.view)))
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        let v = &self.view;
        if name == "dark" {
            return set_dark(v, value.and_then(Value::as_bool).unwrap_or(false));
        }
        if name == "enabled" {
            return v.setEnabled(value.and_then(Value::as_bool).unwrap_or(true));
        }
        match (self.kind, name) {
            (SWITCH, "on") => {
                let Some(sw) = v.downcast_ref::<NSSwitch>() else {
                    return;
                };
                sw.setState(isize::from(value.and_then(Value::as_bool).unwrap_or(false)));
            }
            // 读屏念的名字（哪种控件都认）。
            (_, "label") => {
                let label = value.and_then(Value::as_str).unwrap_or("");
                v.setAccessibilityLabel(Some(&NSString::from_str(label)));
            }
            (SEGMENTED, "labels") => {
                let Some(seg) = v.downcast_ref::<NSSegmentedControl>() else {
                    return;
                };
                let labels = strings(value);
                seg.setSegmentCount(labels.len() as isize);
                for (i, l) in labels.iter().enumerate() {
                    seg.setLabel_forSegment(&NSString::from_str(l), i as isize);
                }
                seg.setSelectedSegment(self.selected);
                fit(&self.cx, v);
            }
            (SEGMENTED, "selected") => {
                let Some(seg) = v.downcast_ref::<NSSegmentedControl>() else {
                    return;
                };
                self.selected = index(value);
                seg.setSelectedSegment(self.selected);
            }
            (POPUP, "items") => {
                let Some(pop) = v.downcast_ref::<NSPopUpButton>() else {
                    return;
                };
                pop.removeAllItems();
                for item in strings(value) {
                    pop.addItemWithTitle(&NSString::from_str(&item));
                }
                pop.selectItemAtIndex(self.selected);
                fit(&self.cx, v);
            }
            (POPUP, "selected") => {
                let Some(pop) = v.downcast_ref::<NSPopUpButton>() else {
                    return;
                };
                self.selected = index(value);
                pop.selectItemAtIndex(self.selected);
            }
            (SLIDER, "min") => {
                let Some(s) = v.downcast_ref::<NSSlider>() else {
                    return;
                };
                s.setMinValue(value.and_then(Value::as_f64).unwrap_or(0.0));
                v.setDoubleValue(self.value);
            }
            (SLIDER, "max") => {
                let Some(s) = v.downcast_ref::<NSSlider>() else {
                    return;
                };
                s.setMaxValue(value.and_then(Value::as_f64).unwrap_or(1.0));
                v.setDoubleValue(self.value);
            }
            (SLIDER, "step") => self.step.set(value.and_then(Value::as_f64).unwrap_or(0.0)),
            (SLIDER, "value") => {
                self.value = value.and_then(Value::as_f64).unwrap_or(0.0);
                v.setDoubleValue(self.value);
            }
            (BUTTON, "title") => {
                let Some(b) = v.downcast_ref::<NSButton>() else {
                    return;
                };
                b.setTitle(&NSString::from_str(
                    value.and_then(Value::as_str).unwrap_or(""),
                ));
                fit(&self.cx, v);
            }
            (BUTTON, "kind") => {
                self.button = value.and_then(Value::as_str).unwrap_or("").to_string();
                self.paint();
            }
            // 主题的强调色（0xRRGGBB）：主按钮、分段控件选中的那段、滑块走过的那段照它画（开关没法改，是系统的）。
            (_, "accent") => {
                self.accent = value.and_then(Value::as_u64).map(|c| {
                    let ch = |shift: u32| ((c >> shift) & 0xff) as f64 / 255.0;
                    NSColor::colorWithSRGBRed_green_blue_alpha(ch(16), ch(8), ch(0), 1.0)
                });
                self.paint();
            }
            _ => {}
        }
    }
}

impl Control {
    /// 按强调色与按钮的种类上色（属性到的先后不定，两边都到了才对）。
    fn paint(&self) {
        let v = &self.view;
        let accent = self.accent.clone();
        if let Some(b) = v.downcast_ref::<NSButton>() {
            // 主按钮涂成强调色、危险的涂成红色。不接回车：自己画的表单原来也不接（输入框自己提交），
            // 接了还可能和终端抢回车。
            let color = match self.button.as_str() {
                "primary" => Some(accent.unwrap_or_else(NSColor::controlAccentColor)),
                "danger" => Some(NSColor::systemRedColor()),
                _ => None,
            };
            b.setBezelColor(color.as_deref());
            b.setHasDestructiveAction(self.button == "danger");
        } else if let Some(seg) = v.downcast_ref::<NSSegmentedControl>() {
            seg.setSelectedSegmentBezelColor(accent.as_deref());
        } else if let Some(s) = v.downcast_ref::<NSSlider>() {
            s.setTrackFillColor(accent.as_deref());
        }
    }
}

/// 注册这几个控件。
pub fn register(components: &Components) {
    install_tab_monitor();
    components.register(
        SWITCH,
        Rc::new(|cx: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = mtm();
            let sw = NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO);
            sw.setControlSize(NSControlSize::Small);
            let (s2, c2) = (sw.clone(), cx.clone());
            let view: Retained<NSControl> = Retained::into_super(sw);
            let t = Target::attach(
                mtm,
                &view,
                Box::new(move || c2.emit("change", json!({ "on": s2.state() == 1 }))),
            );
            fit(&cx, &view);
            track(&view, &cx);
            Box::new(Control {
                view,
                cx,
                _target: t,
                kind: SWITCH,
                selected: -1,
                value: 0.0,
                step: Rc::default(),
                accent: None,
                button: String::new(),
            })
        }),
    );
    components.register(
        SEGMENTED,
        Rc::new(|cx: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = mtm();
            let seg =
                NSSegmentedControl::initWithFrame(NSSegmentedControl::alloc(mtm), NSRect::ZERO);
            seg.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
            let (s2, c2) = (seg.clone(), cx.clone());
            let view: Retained<NSControl> = Retained::into_super(seg);
            let t = Target::attach(
                mtm,
                &view,
                Box::new(move || c2.emit("change", json!({ "index": s2.selectedSegment() }))),
            );
            track(&view, &cx);
            Box::new(Control {
                view,
                cx,
                _target: t,
                kind: SEGMENTED,
                selected: -1,
                value: 0.0,
                step: Rc::default(),
                accent: None,
                button: String::new(),
            })
        }),
    );
    components.register(
        POPUP,
        Rc::new(|cx: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = mtm();
            let pop = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::ZERO,
                false,
            );
            let (p2, c2) = (pop.clone(), cx.clone());
            let view: Retained<NSControl> = Retained::into_super(Retained::into_super(pop));
            let t = Target::attach(
                mtm,
                &view,
                Box::new(move || c2.emit("change", json!({ "index": p2.indexOfSelectedItem() }))),
            );
            track(&view, &cx);
            Box::new(Control {
                view,
                cx,
                _target: t,
                kind: POPUP,
                selected: -1,
                value: 0.0,
                step: Rc::default(),
                accent: None,
                button: String::new(),
            })
        }),
    );
    components.register(
        SLIDER,
        Rc::new(|cx: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = mtm();
            let s = NSSlider::initWithFrame(NSSlider::alloc(mtm), NSRect::ZERO);
            // 松手时才报（和画出来的滑块一样：不连着改配置）。
            s.setContinuous(false);
            let c2 = cx.clone();
            let step: Rc<std::cell::Cell<f64>> = Rc::default();
            let s2 = step.clone();
            let slider = s.clone();
            let view: Retained<NSControl> = Retained::into_super(s);
            let t = Target::attach(
                mtm,
                &view,
                Box::new(move || {
                    // 照步长取整（从最小值数起），圆点也停在那一格上。
                    let (min, st) = (slider.minValue(), s2.get());
                    let mut x = slider.doubleValue();
                    if st > 0.0 {
                        x = min + ((x - min) / st).round() * st;
                        slider.setDoubleValue(x);
                    }
                    c2.emit("change", json!({ "value": x }));
                }),
            );
            cx.set_size(180.0, 21.0);
            track(&view, &cx);
            Box::new(Control {
                view,
                cx,
                _target: t,
                kind: SLIDER,
                selected: -1,
                value: 0.0,
                step,
                accent: None,
                button: String::new(),
            })
        }),
    );
    components.register(
        BUTTON,
        Rc::new(|cx: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = mtm();
            let b = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::ZERO);
            b.setBezelStyle(NSBezelStyle::Push);
            let c2 = cx.clone();
            let view: Retained<NSControl> = Retained::into_super(b);
            let t = Target::attach(mtm, &view, Box::new(move || c2.emit("press", json!({}))));
            track(&view, &cx);
            Box::new(Control {
                view,
                cx,
                _target: t,
                kind: BUTTON,
                selected: -1,
                value: 0.0,
                step: Rc::default(),
                accent: None,
                button: String::new(),
            })
        }),
    );
}
