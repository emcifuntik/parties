//! The runner: carries out the effects the turns ask for.
//!
//! The user's mute, their deafen and the voice room they are in have a queue
//! and places of their own. An effect holds its place until it is answered,
//! which for a request the server puts off is as long as its caller waits:
//! sixteen reactions of that kind would otherwise keep a "Mute" from the
//! session. A party that is given up goes the same way, so that it does not
//! overtake the "Leave" pressed with it.

use std::future::{Future, poll_fn};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::Poll;

use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use super::super::effect::Effect;
use super::super::limits::{
    EFFECT_QUEUE_CAPACITY, MAX_EFFECTS_IN_FLIGHT, MAX_VOICE_EFFECTS_IN_FLIGHT,
};
use super::{Input, Shared};
use crate::view_model::ShellModel;

/// Whether an effect is a word of the user about their own voice, or ends
/// the session such a word before it is for.
const fn is_of_the_voice(effect: &Effect) -> bool {
    matches!(
        effect,
        Effect::JoinVoice { .. }
            | Effect::LeaveVoice { .. }
            | Effect::SetMuted { .. }
            | Effect::SetDeafened { .. }
            | Effect::Disconnect { .. }
    )
}

/// Where a turn puts the effects it asks for.
pub(in crate::live) struct EffectQueues {
    usual: mpsc::Sender<Effect>,
    of_the_voice: mpsc::Sender<Effect>,
}

/// Where [`run_effects`] takes them from.
pub(in crate::live) struct QueueEnds {
    usual: mpsc::Receiver<Effect>,
    of_the_voice: mpsc::Receiver<Effect>,
}

/// The queues, empty.
pub(in crate::live) fn effect_queues() -> (EffectQueues, QueueEnds) {
    let (usual, usual_end) = mpsc::channel(EFFECT_QUEUE_CAPACITY);
    let (of_the_voice, voice_end) = mpsc::channel(EFFECT_QUEUE_CAPACITY);
    let queues = EffectQueues {
        usual,
        of_the_voice,
    };
    let ends = QueueEnds {
        usual: usual_end,
        of_the_voice: voice_end,
    };
    (queues, ends)
}

impl EffectQueues {
    /// Queues an effect, or gives it back: its queue is full, or the driver
    /// has stopped.
    pub(super) fn try_send(&self, effect: Effect) -> Result<(), Box<Effect>> {
        let queue = if is_of_the_voice(&effect) {
            &self.of_the_voice
        } else {
            &self.usual
        };
        queue
            .try_send(effect)
            .map_err(|refused| Box::new(refused.into_inner()))
    }
}

/// The places of the effects that run, for each of the queues.
#[derive(Clone)]
pub(in crate::live) struct Places {
    usual: Arc<Semaphore>,
    of_the_voice: Arc<Semaphore>,
}

impl Places {
    pub(in crate::live) fn new() -> Self {
        Self {
            usual: Arc::new(Semaphore::new(MAX_EFFECTS_IN_FLIGHT)),
            of_the_voice: Arc::new(Semaphore::new(MAX_VOICE_EFFECTS_IN_FLIGHT)),
        }
    }

    /// Every place, once each is free: no effect starts while they are held.
    pub(in crate::live) async fn all(&self) -> [Option<OwnedSemaphorePermit>; 2] {
        let take = |places: &Arc<Semaphore>, count: usize| {
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            Arc::clone(places).acquire_many_owned(count)
        };
        let usual = take(&self.usual, MAX_EFFECTS_IN_FLIGHT).await;
        let of_the_voice = take(&self.of_the_voice, MAX_VOICE_EFFECTS_IN_FLIGHT).await;
        // Neither is ever closed.
        [usual.ok(), of_the_voice.ok()]
    }
}

/// One effect that is owed: it stops being owed when this is dropped,
/// which is when the effect has run to its end or was given up.
struct Owed(Arc<Shared>);

impl Drop for Owed {
    fn drop(&mut self) {
        self.0.effects_owed.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Runs the effects until the driver stops. Each queue has a task of its
/// own: neither waits for the other.
pub(in crate::live) async fn run_effects(
    shared: Arc<Shared>,
    model: ShellModel,
    ends: QueueEnds,
    places: Places,
) {
    let of_the_voice = tokio::spawn(run_queue(
        Arc::clone(&shared),
        model.clone(),
        ends.of_the_voice,
        places.of_the_voice,
    ));
    run_queue(shared, model, ends.usual, places.usual).await;
    let _ = of_the_voice.await;
}

/// Runs the effects of one queue, at most as many at once as there are
/// `places`.
async fn run_queue(
    shared: Arc<Shared>,
    model: ShellModel,
    mut effects: mpsc::Receiver<Effect>,
    places: Arc<Semaphore>,
) {
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            return;
        }
        let effect = tokio::select! {
            _ = stopped.changed() => return,
            effect = effects.recv() => match effect {
                Some(effect) => effect,
                None => return,
            },
        };
        // Owed until it has run to its end, or is given up with the
        // driver.
        let owed = Owed(Arc::clone(&shared));
        let permit = tokio::select! {
            _ = stopped.changed() => return,
            permit = Arc::clone(&places).acquire_owned() => match permit {
                Ok(permit) => permit,
                Err(_) => return,
            },
        };
        // What the window writes to the client database, and what it sets
        // of the engine's audio, is done in the order it was asked for:
        // each is the whole of what it sets, so the last one asked for
        // must be the last one made. Both are short; the queue waits.
        if effect.in_order() {
            let sets_audio = effect.sets_audio();
            if let Some(outcome) = shared.run(&model, effect).await {
                shared.background(&model, Input::Outcome(outcome));
            }
            // The engine has what the last queued effect set: the window
            // takes the engine's word for its audio again.
            if sets_audio && shared.audio_asked.fetch_sub(1, Ordering::AcqRel) == 1 {
                shared.background(&model, Input::Audio);
            }
            drop(permit);
            drop(owed);
            continue;
        }
        let shared = Arc::clone(&shared);
        let model = model.clone();
        // The first step is made here: the engine hears of presses in order.
        begin_here(async move {
            if let Some(outcome) = shared.run(&model, effect).await {
                shared.background(&model, Input::Outcome(outcome));
            }
            drop(permit);
            drop(owed);
        })
        .await;
    }
}

/// Runs `work` as a task of its own, after the steps it can make without
/// waiting were made here. Two of them that are begun one after the other
/// have made those steps in that order; as tasks from the start they may
/// run in any.
async fn begin_here(work: impl Future<Output = ()> + Send + 'static) {
    let mut work = Box::pin(work);
    if poll_fn(|context| Poll::Ready(work.as_mut().poll(context).is_pending())).await {
        tokio::spawn(work);
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;
    use crate::live::source::SessionKey;

    #[test]
    fn a_party_that_is_given_up_does_not_overtake_the_leave_before_it() {
        let (queues, mut ends) = effect_queues();
        let session = SessionKey(1);
        let asked = [
            Effect::LeaveVoice { session, party: 1 },
            Effect::Disconnect { session },
        ];
        for effect in asked.clone() {
            assert!(queues.try_send(effect).is_ok(), "there is room");
        }
        for effect in asked {
            assert_eq!(ends.of_the_voice.try_recv(), Ok(effect));
        }
        assert!(ends.usual.try_recv().is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn what_is_begun_first_asks_first() {
        let (asked, mut order) = mpsc::unbounded_channel();
        for number in 0..500 {
            let asked = asked.clone();
            begin_here(async move {
                asked.send(number).expect("the test listens");
                tokio::task::yield_now().await;
            })
            .await;
        }
        drop(asked);
        let mut heard = Vec::new();
        while let Some(number) = order.recv().await {
            heard.push(number);
        }
        assert_eq!(heard, (0..500).collect::<Vec<_>>());
    }
}
