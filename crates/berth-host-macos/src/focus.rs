//! 画布「有焦点」= 是第一响应者，且所在窗口是 key window，且应用是活动的（S2a 计划 3 审查 C1）。
//! AppKit 在切到别的应用、最小化、切到另一个窗口时不会让第一响应者辞职，只靠
//! `resignFirstResponder` 会以为用户还在看。

#[derive(Clone, Copy, Debug, Default)]
pub struct FocusState {
    responder: bool,
    key: bool,
    active: bool,
    reported: Option<bool>,
}

impl FocusState {
    /// 更新三项中给出的部分；合成的焦点变了时返回新值。
    pub fn update(
        &mut self,
        responder: Option<bool>,
        key: Option<bool>,
        active: Option<bool>,
    ) -> Option<bool> {
        if let Some(r) = responder {
            self.responder = r;
        }
        if let Some(k) = key {
            self.key = k;
        }
        if let Some(a) = active {
            self.active = a;
        }
        let now = self.responder && self.key && self.active;
        (self.reported != Some(now)).then(|| {
            self.reported = Some(now);
            now
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_needs_responder_key_window_and_active_app() {
        let mut f = FocusState::default();
        assert_eq!(f.update(Some(true), Some(true), Some(true)), Some(true));
        // 切到别的应用：第一响应者没变
        assert_eq!(f.update(None, None, Some(false)), Some(false));
        assert_eq!(f.update(None, None, Some(false)), None);
        assert_eq!(f.update(None, None, Some(true)), Some(true));
        // 切到另一个窗口
        assert_eq!(f.update(None, Some(false), None), Some(false));
        assert_eq!(f.update(None, Some(true), None), Some(true));
        // 点了侧栏（第一响应者辞职）
        assert_eq!(f.update(Some(false), None, None), Some(false));
    }
}
