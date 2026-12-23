//! Which shared texture takes the next picture, and where an open drop-down
//! list lies on the page.

/// The textures of one page. SongPlayer reads the newest; the host writes
/// into any other.
#[derive(Debug, Clone, Copy)]
pub struct Slots {
    count: usize,
    newest: Option<usize>,
}

impl Slots {
    pub fn new(count: usize) -> Self {
        Self {
            count,
            newest: None,
        }
    }

    /// The slots to try, the oldest picture first; never the newest one.
    pub fn to_write(self) -> impl Iterator<Item = usize> {
        let after = self.newest.map_or(0, |n| n + 1);
        let tries = self.count - usize::from(self.newest.is_some());
        (0..tries).map(move |i| (after + i) % self.count)
    }

    /// `slot` holds the newest picture.
    pub fn written(&mut self, slot: usize) {
        self.newest = Some(slot);
    }
}

/// The part of a drop-down list that lies on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Its corner in the list's own picture.
    pub from: (u32, u32),
    pub size: (u32, u32),
    /// Its corner on the page.
    pub to: (u32, u32),
}

/// A list of `size` at `at` on a page of `page`; `None` when it lies beside.
pub fn on_page(page: (u32, u32), size: (u32, u32), at: (i32, i32)) -> Option<Part> {
    let clip = |page: u32, size: u32, at: i32| {
        let start = i64::from(at).max(0);
        let end = (i64::from(at) + i64::from(size)).min(i64::from(page));
        let length = u32::try_from(end - start).ok().filter(|l| *l > 0)?;
        let from = u32::try_from(start - i64::from(at)).ok()?;
        Some((from, length, u32::try_from(start).ok()?))
    };
    let (fx, w, tx) = clip(page.0, size.0, at.0)?;
    let (fy, h, ty) = clip(page.1, size.1, at.1)?;
    Some(Part {
        from: (fx, fy),
        size: (w, h),
        to: (tx, ty),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_picture_is_never_written_over() {
        let mut s = Slots::new(3);
        assert_eq!(s.to_write().collect::<Vec<_>>(), [0, 1, 2]);
        s.written(0);
        assert_eq!(s.to_write().collect::<Vec<_>>(), [1, 2]);
        s.written(2);
        assert_eq!(s.to_write().collect::<Vec<_>>(), [0, 1]);
        s.written(1);
        assert_eq!(s.to_write().collect::<Vec<_>>(), [2, 0]);
    }

    #[test]
    fn a_list_is_cut_at_the_edges_of_the_page() {
        let part = |from, size, to| Some(Part { from, size, to });
        let page = (100, 50);
        assert_eq!(
            on_page(page, (20, 10), (5, 6)),
            part((0, 0), (20, 10), (5, 6))
        );
        assert_eq!(
            on_page(page, (20, 10), (90, 45)),
            part((0, 0), (10, 5), (90, 45))
        );
        assert_eq!(
            on_page(page, (20, 10), (-4, -3)),
            part((4, 3), (16, 7), (0, 0))
        );
        for beside in [(100, 0), (0, 50), (-20, 0), (0, -10), (i32::MIN, i32::MAX)] {
            assert_eq!(on_page(page, (20, 10), beside), None, "{beside:?}");
        }
        assert_eq!(on_page(page, (0, 10), (0, 0)), None);
    }
}
