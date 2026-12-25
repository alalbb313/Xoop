use super::{Arc, History, Mutex, Ui, ocr};

impl History {
    pub(super) fn index_background(&mut self) {
        if !self.options.auto_ocr || !self.watch_enabled() {
            if self.index_cache.take().is_some() {
                self.release_index();
            }
            return;
        }
        let cache = self.index_cache.get_or_insert_with(Default::default);
        self.index = Some(Arc::downgrade(cache));
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .background(&self.entries, std::time::Instant::now());
    }

    pub(super) fn search_index(&mut self, ui: &mut Ui<'_>) -> Arc<Mutex<ocr::Index>> {
        let index = if self.options.auto_ocr && self.watch_enabled() {
            self.index_cache
                .get_or_insert_with(Default::default)
                .clone()
        } else {
            ui.local("clipboard-ocr", Arc::<Mutex<ocr::Index>>::default)
        };
        self.index = Some(Arc::downgrade(&index));
        index
    }
}
