//! The tasks a live core runs for as long as it lives.

use std::sync::Arc;

use tokio::task::JoinHandle;

use super::run::{Places, QueueEnds, run_effects};
use super::{
    Shared, follow, follow_audio, follow_encoders, follow_kept, follow_queries, keep_camera,
    keep_camera_preview, keep_chat, keep_diagnostics, keep_lookup, keep_pictures, keep_previews,
    keep_stills, keep_stream, keep_thumbnails, keep_viewer,
};
use crate::view_model::ShellModel;

/// Starts all of them on the runtime this is called in: the one that runs
/// the effects of `queues`, and those that follow the engine or a wish of
/// the window.
pub(in crate::live) fn start_tasks(
    shared: &Arc<Shared>,
    model: &ShellModel,
    queues: QueueEnds,
    places: &Places,
) -> Vec<JoinHandle<()>> {
    vec![
        tokio::spawn(run_effects(
            Arc::clone(shared),
            model.clone(),
            queues,
            places.clone(),
        )),
        tokio::spawn(follow(Arc::clone(shared), model.clone())),
        tokio::spawn(follow_audio(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_chat(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_stream(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_camera(Arc::clone(shared))),
        tokio::spawn(keep_stills(Arc::clone(shared))),
        tokio::spawn(keep_pictures(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_thumbnails(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_camera_preview(Arc::clone(shared), model.clone())),
        tokio::spawn(follow_encoders(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_diagnostics(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_previews(Arc::clone(shared))),
        tokio::spawn(keep_viewer(Arc::clone(shared), model.clone())),
        tokio::spawn(follow_queries(Arc::clone(shared), model.clone())),
        tokio::spawn(follow_kept(Arc::clone(shared), model.clone())),
        tokio::spawn(keep_lookup(Arc::clone(shared), model.clone())),
    ]
}
