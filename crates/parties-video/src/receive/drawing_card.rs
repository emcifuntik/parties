//! Which graphics card draws the pictures of a stream.

use std::sync::Arc;

use parties_encdec::DrawingCard;

/// Says which graphics card draws the pictures, when it is asked: a window
/// knows its card once it has drawn, and may get another one. `None` while
/// nothing draws from a card.
#[derive(Clone)]
pub struct DrawingCardSource(Arc<dyn Fn() -> Option<DrawingCard> + Send + Sync>);

impl DrawingCardSource {
    /// A source that asks `card`, on the decode thread of each stream.
    #[must_use]
    pub fn new(card: impl Fn() -> Option<DrawingCard> + Send + Sync + 'static) -> Self {
        Self(Arc::new(card))
    }

    pub(super) fn card(&self) -> Option<DrawingCard> {
        (self.0)()
    }
}

impl core::fmt::Debug for DrawingCardSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("DrawingCardSource(..)")
    }
}
