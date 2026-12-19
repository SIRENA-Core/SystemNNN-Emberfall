use std::collections::BTreeSet;

// ANativeWindow_lock reserves the producer until this specific window is
// released. Several game tasks can coexist in one Android process.
pub(super) struct SurfacePolicy {
    pub(super) disabled: bool,
    software: BTreeSet<usize>,
}

impl SurfacePolicy {
    pub(super) const fn new() -> Self {
        Self {
            disabled: false,
            software: BTreeSet::new(),
        }
    }

    pub(super) fn allows_gpu(&self, window: usize) -> bool {
        !self.disabled && !self.software.contains(&window)
    }

    pub(super) fn use_software(&mut self, window: usize) {
        self.software.insert(window);
    }

    pub(super) fn release(&mut self, window: usize) {
        self.software.remove(&window);
    }
}

#[cfg(test)]
mod tests {
    use super::SurfacePolicy;

    #[test]
    fn software_ownership_lasts_until_each_window_is_released() {
        let mut policy = SurfacePolicy::new();
        policy.use_software(1);
        policy.use_software(2);
        assert!(!policy.allows_gpu(1));
        assert!(!policy.allows_gpu(2));
        assert!(policy.allows_gpu(3));
        policy.release(1);
        assert!(policy.allows_gpu(1)); // The address can now be reused.
        assert!(!policy.allows_gpu(2));
        policy.disabled = true;
        policy.release(2);
        assert!(!policy.allows_gpu(2)); // A device failure is process-wide.
    }
}
