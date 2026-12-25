//! Bounded queue shared by the CPUI shelf and its background image encoder.
use super::{Event, history::Content, prepare::Prepared};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool},
};

pub(super) enum Work {
    Toggle,
    Capture(cpui::Bitmap, Option<[i32; 4]>),
    Prepared(Prepared),
    Recording(PathBuf),
    Hang(Content, bool),
}

impl Work {
    fn bytes(&self) -> usize {
        match self {
            Self::Capture(bitmap, _) => bitmap.rgba().len(),
            Self::Prepared(output) => output.fallback.as_ref().map_or(0, |v| v.as_raw().len()),
            Self::Hang(item, _) => item.bytes(),
            _ => 0,
        }
    }
}

#[derive(Default)]
struct Queue {
    stopping: bool,
    bytes: usize,
    // Reserve both the slot and the source bytes until the worker replies.
    preparing: Option<usize>,
    work: VecDeque<Work>,
    events: VecDeque<Event>,
}

impl Queue {
    fn used(&self) -> usize {
        let pins = self
            .events
            .iter()
            .map(|event| match event {
                Event::Pin(item, _) | Event::PinAck(item, _, _) => item.bytes(),
                _ => 0,
            })
            .sum::<usize>();
        self.bytes + self.preparing.unwrap_or(0) + pins
    }

    fn push(&mut self, work: Work) -> bool {
        if self.stopping {
            return false;
        }
        if self.work.len() + usize::from(self.preparing.is_some()) >= 128
            || self.used().saturating_add(work.bytes()) > 256 << 20
        {
            return false;
        }
        self.bytes += work.bytes();
        self.work.push_back(work);
        true
    }

    fn available(&self) -> Option<usize> {
        if self.preparing.is_none() {
            return (!self.work.is_empty()).then_some(0);
        }
        // Visibility must stay responsive. All content
        // operations, including text and recordings, keep their FIFO order.
        self.work.iter().position(|w| matches!(w, Work::Toggle))
    }

    fn next(&mut self) -> Option<Work> {
        let work = self.work.remove(self.available()?)?;
        self.bytes -= work.bytes();
        if matches!(work, Work::Capture(..) | Work::Hang(Content::Image(_), _)) {
            self.preparing = Some(work.bytes());
        }
        Some(work)
    }

    fn complete(&mut self, output: Prepared) {
        if self.stopping || self.preparing.take().is_none() {
            return;
        }
        let job = Work::Prepared(output);
        self.bytes += job.bytes();
        self.work.push_front(job);
    }
}

pub(super) struct Mailbox {
    queue: Mutex<Queue>,
    wake: cpui::Waker,
    pub ready: AtomicBool,
}

impl Mailbox {
    pub fn new(wake: cpui::Waker) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::default(),
            ready: AtomicBool::new(false),
            wake,
        })
    }

    pub fn next(&self) -> Option<Work> {
        self.lock().next()
    }
    // Called synchronously by the CPUI consumer after dequeuing a text
    // entry. Reserve the same bounded image slot before submitting its SVG.
    pub fn rendering_svg(&self, len: usize) {
        let mut queue = self.lock();
        debug_assert!(queue.preparing.is_none());
        queue.preparing = Some(len);
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn send(&self, work: Work) -> bool {
        if !self.lock().push(work) {
            return false;
        }
        self.wake.wake();
        true
    }
    pub fn complete(&self, output: Prepared) {
        self.lock().complete(output);
        self.wake.wake();
    }
    pub fn emit(&self, event: Event) {
        {
            let mut queue = self.lock();
            if queue.stopping
                || queue.events.len() >= 32
                || matches!(&event, Event::Pin(item, _) | Event::PinAck(item,_,_) if queue.used().saturating_add(item.bytes()) > 256 << 20)
            {
                return;
            }
            queue.events.push_back(event);
        }
        self.wake.wake();
    }
    pub fn take_events(&self) -> Vec<Event> {
        self.lock().events.drain(..).collect()
    }
    pub fn stop(&self) {
        let mut queue = self.lock();
        queue.stopping = true;
        queue.work.clear();
        queue.events.clear();
        queue.bytes = 0;
        queue.preparing = None;
        drop(queue);
        self.wake.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_queue_releases_content_when_consumed() {
        let mut q = Queue::default();
        for _ in 0..128 {
            assert!(q.push(Work::Hang(Content::Text("sample".into()), false)));
        }
        assert!(!q.push(Work::Toggle));
        while q.next().is_some() {}
        assert_eq!(q.used(), 0);
        assert!(q.push(Work::Toggle));
    }

    #[test]
    fn png_jobs_are_ordered_while_controls_bypass_the_encoder() {
        let mut q = Queue::default();
        let image = image::RgbaImage::new(4, 4);
        assert!(q.push(Work::Hang(Content::Image(image.clone()), true)));
        assert!(q.push(Work::Recording("later.mp4".into())));
        assert!(q.push(Work::Capture(
            cpui::Bitmap::from_rgba(2, 2, vec![1; 16]).unwrap(),
            None
        )));
        assert!(q.push(Work::Toggle));
        assert!(matches!(q.next(), Some(Work::Hang(_, true))));
        assert_eq!(q.used(), 64 + 16);
        assert!(matches!(q.next(), Some(Work::Toggle)));
        assert!(q.next().is_none());
        assert_eq!(q.available(), None);
        q.complete(Prepared {
            path: None,
            width: 4,
            height: 4,
            rect: None,
            fallback: Some(image),
        });
        assert_eq!(q.used(), 64 + 16);
        assert!(matches!(
            q.next(),
            Some(Work::Prepared(Prepared {
                fallback: Some(_),
                ..
            }))
        ));
        assert!(matches!(q.next(), Some(Work::Recording(_))));
        assert!(matches!(q.next(), Some(Work::Capture(..))));
        assert_eq!(q.used(), 16);
        assert!(q.next().is_none());
        q.complete(Prepared {
            path: Some("card.png".into()),
            width: 2,
            height: 2,
            rect: None,
            fallback: None,
        });
        assert!(matches!(
            q.next(),
            Some(Work::Prepared(Prepared { path: Some(_), .. }))
        ));
        assert_eq!(q.used(), 0);
    }

    #[test]
    fn inflight_images_remain_charged_and_shutdown_discards_late_replies() {
        let mut q = Queue {
            preparing: Some(256 << 20),
            ..Default::default()
        };
        assert!(!q.push(Work::Hang(Content::Text("full".into()), false)));
        assert!(q.push(Work::Toggle));
        assert!(matches!(q.next(), Some(Work::Toggle)));
        assert_eq!(q.used(), 256 << 20);
        q.stopping = true;
        q.complete(Prepared {
            path: None,
            width: 1,
            height: 1,
            rect: None,
            fallback: None,
        });
        assert!(q.work.is_empty());
        assert!(!q.push(Work::Toggle));
    }
}
