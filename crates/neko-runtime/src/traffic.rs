use neko_domain::TrafficPoint;
use std::collections::VecDeque;
#[derive(Debug)]
pub struct TrafficRing {
    cap: usize,
    items: VecDeque<TrafficPoint>,
}
impl TrafficRing {
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            items: VecDeque::with_capacity(cap),
        }
    }
    pub fn push(&mut self, v: TrafficPoint) {
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(v);
    }
    pub fn items(&self) -> impl Iterator<Item = &TrafficPoint> {
        self.items.iter()
    }
}
