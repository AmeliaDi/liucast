//! Workstation geometry for Studio Lite.

use liucast_core::Rect;

pub(super) const TOP: i32 = 32;
pub(super) const PAGES: i32 = 32;
pub(super) const FLOW_GAP: i32 = 4;

/// Reserved Flow height: at least 30% of the useful body, never below 220 px
/// when the window can spare it.
pub(super) fn flow_min_height(useful: i32) -> i32 {
    let floor = (useful * 30 / 100).max(220);
    floor.min((useful - 128).max(96))
}

pub(super) fn viewer_max_height(useful: i32) -> i32 {
    (useful - flow_min_height(useful) - FLOW_GAP).max(120)
}

#[derive(Clone, Copy)]
pub(super) struct Area(
    pub(super) i32,
    pub(super) i32,
    pub(super) i32,
    pub(super) i32,
);

impl Area {
    pub(super) fn right(self) -> i32 {
        self.0 + self.2
    }
    pub(super) fn bottom(self) -> i32 {
        self.1 + self.3
    }

    pub(super) fn contains(self, x: i32, y: i32) -> bool {
        x >= self.0 && y >= self.1 && x < self.right() && y < self.bottom()
    }

    pub(super) fn intersect(self, other: Self) -> Option<Self> {
        let x = self.0.max(other.0);
        let y = self.1.max(other.1);
        let w = self.right().min(other.right()) - x;
        let h = self.bottom().min(other.bottom()) - y;
        (w > 0 && h > 0).then_some(Self(x, y, w, h))
    }

    pub(super) fn rect(self) -> Rect {
        Rect::new(self.0.into(), self.1.into(), self.2.into(), self.3.into())
    }
}
