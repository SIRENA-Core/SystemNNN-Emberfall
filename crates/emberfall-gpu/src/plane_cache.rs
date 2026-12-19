// Each WindowSurface owns exactly two potential allocations. A hidden plane
// can retain its storage while the other is visible, never its binding.
pub(super) struct PlaneCache<T> {
    size: [u32; 2],
    visible: [bool; 2],
    images: [Option<T>; 2],
    committed: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PlaneUpdate {
    Empty,
    Uploaded,
    Reused,
}

impl<T> PlaneCache<T> {
    pub(super) fn new() -> Self {
        Self {
            size: [0; 2],
            visible: [false; 2],
            images: [None, None],
            committed: 0,
        }
    }

    pub(super) fn prepare(
        &mut self,
        size: [u32; 2],
        revision: u64,
        pixels: [Option<&[u8]>; 2],
        mut allocate: impl FnMut(usize) -> T,
        mut upload: impl FnMut(&T, &[u8]),
    ) -> PlaneUpdate {
        let visible = pixels.map(|data| data.is_some());
        if visible == [false; 2] {
            *self = Self::new();
            return PlaneUpdate::Empty;
        }
        if self.size != size {
            *self = Self::new();
            self.size = size;
        }
        if revision != 0 && revision == self.committed && self.visible == visible {
            return PlaneUpdate::Reused;
        }
        // A write changes the old texture in place. Until the queue accepts
        // this frame, neither the old nor the new revision is a cache hit.
        self.committed = 0;
        self.visible = visible;
        for (i, data) in pixels.into_iter().enumerate() {
            if let Some(data) = data {
                let image = self.images[i].get_or_insert_with(|| allocate(i));
                upload(image, data);
            }
        }
        PlaneUpdate::Uploaded
    }

    pub(super) fn active(&self) -> [Option<&T>; 2] {
        std::array::from_fn(|i| self.images[i].as_ref().filter(|_| self.visible[i]))
    }

    pub(super) fn commit(&mut self, revision: u64) {
        self.committed = revision;
    }
}

#[cfg(test)]
mod tests {
    use super::{PlaneCache, PlaneUpdate};
    use std::cell::Cell;

    #[test]
    fn uploads_reuse_storage_but_only_presented_contents_can_hit() {
        let mut cache = PlaneCache::new();
        let mut allocations = 0;
        let mut writes = 0;
        let mut frame = |size, revision, bytes: [Option<u8>; 2], presented| {
            let pixels = bytes.each_ref().map(|v| v.as_ref().map(std::slice::from_ref));
            let result = cache.prepare(
                size,
                revision,
                pixels,
                |_| {
                    allocations += 1;
                    Cell::new(0)
                },
                |image, data| {
                    writes += 1;
                    image.set(data[0]);
                },
            );
            assert_eq!(cache.active().map(|v| v.map(Cell::get)), bytes);
            if presented {
                cache.commit(revision);
            }
            (result, allocations, writes)
        };
        use PlaneUpdate::*;
        let size = [800, 600];
        let both = [Some(1), Some(2)];
        assert_eq!(frame(size, 1, both, true), (Uploaded, 2, 2));
        assert_eq!(frame(size, 1, both, true), (Reused, 2, 2));
        assert_eq!(frame(size, 2, [Some(3), Some(4)], false), (Uploaded, 2, 4));
        assert_eq!(frame(size, 1, both, true), (Uploaded, 2, 6));
        assert_eq!(frame(size, 1, [Some(1), None], true), (Uploaded, 2, 7));
        assert_eq!(frame(size, 1, [None, Some(5)], true), (Uploaded, 2, 8));
        assert_eq!(frame(size, 3, both, true), (Uploaded, 2, 10));
        assert_eq!(frame([640, 480], 3, both, true), (Uploaded, 4, 12));
        assert_eq!(frame(size, 0, [None, None], true), (Empty, 4, 12));
        assert_eq!(frame(size, 0, both, true), (Uploaded, 6, 14));
        assert_eq!(frame(size, 0, both, true), (Uploaded, 6, 16));
    }
}
