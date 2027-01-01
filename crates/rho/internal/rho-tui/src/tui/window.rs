//! The window owns placement and keyboard precedence. A popup can stay open
//! under a whole-window view: leaving a process peek returns to its list.

pub(super) struct Window<V> {
    main: V,
    popup: Option<V>,
    whole: Option<V>,
}

pub(super) enum Area {
    Main,
    Popup,
    Whole,
}

impl<V> Window<V> {
    pub(super) fn new(main: V) -> Self {
        Self {
            main,
            popup: None,
            whole: None,
        }
    }

    pub(super) fn open(&mut self, area: Area, view: V) {
        match area {
            Area::Main => self.main = view,
            Area::Popup => self.popup = Some(view),
            Area::Whole => self.whole = Some(view),
        }
    }

    pub(super) fn focused(&self) -> &V {
        self.whole
            .as_ref()
            .or(self.popup.as_ref())
            .unwrap_or(&self.main)
    }

    pub(super) fn focused_mut(&mut self) -> &mut V {
        self.whole
            .as_mut()
            .or(self.popup.as_mut())
            .unwrap_or(&mut self.main)
    }

    pub(super) fn popup(&self) -> Option<&V> {
        self.popup.as_ref()
    }
    pub(super) fn popup_mut(&mut self) -> Option<&mut V> {
        self.popup.as_mut()
    }
    pub(super) fn take_popup(&mut self) -> Option<V> {
        self.popup.take()
    }
    pub(super) fn close_whole(&mut self) {
        self.whole = None;
    }
}
