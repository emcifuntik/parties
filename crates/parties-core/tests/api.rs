//! Properties of the public interface that the compiler checks: a window,
//! a bot and a command-line tool hold the engine on any thread and spawn
//! its futures on the runtime.

mod support;

use parties_core::{
    ChangeStream, Connect, Engine, Lookups, QueryControl, QueryState, ServerRef, SessionHandle,
    SessionReader, SessionState, ShareKind, ShareSettings, ShareSource, StateReader, TrustPrompt,
    VideoControl, VideoDiagnostics, VideoFrames,
};
use parties_proto::v2;
use support::{Client, TestServer, snapshot, soon};

fn is_send<T: Send>(_: &T) {}

fn is_send_and_sync<T: Send + Sync>() {}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_engine_is_shared_between_threads_and_its_futures_are_spawned() {
    is_send_and_sync::<Engine>();
    is_send_and_sync::<SessionHandle>();
    is_send_and_sync::<SessionReader>();
    is_send_and_sync::<StateReader>();
    is_send_and_sync::<SessionState>();
    is_send_and_sync::<ChangeStream>();
    is_send_and_sync::<TrustPrompt>();
    // A renderer reads the picture slots on its own thread.
    is_send_and_sync::<VideoControl>();
    is_send_and_sync::<VideoFrames>();
    is_send_and_sync::<VideoDiagnostics>();
    // A window follows what the saved parties answered, and its join
    // dialog asks about an address, from tasks of its own.
    is_send_and_sync::<QueryControl>();
    is_send_and_sync::<QueryState>();
    is_send_and_sync::<Lookups>();

    let server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);

    // First contact: the prompt, and accepting it, on any thread.
    let connecting = client
        .engine
        .connect(ServerRef::address(server.party_address()));
    is_send(&connecting);
    let Connect::TrustNeeded(prompt) = soon(connecting).await.expect("the server is reached")
    else {
        panic!("an unknown key must not be trusted silently");
    };
    let accepting = prompt.accept(true);
    is_send(&accepting);
    let session = soon(accepting).await.expect("the session");

    // Futures that are made and dropped send nothing.
    let handle = client.engine.session(session).expect("the session");
    is_send(&client.engine.request(session, v2::LeaveVoice {}));
    is_send(&client.engine.fetch(session, v2::ListBans::default()));
    is_send(&handle.set_muted(true));
    is_send(&handle.join_voice(1, &[]));
    is_send(&client.engine.disconnect(session));
    is_send(&client.engine.reconnect(session));
    let mut reader = handle.reader();
    is_send(&reader.changed());
    let mut changes = reader.changes();
    is_send(&changes.next());
    let mut engine = client.engine.state();
    is_send(&engine.engine_changed());
    let video = client.engine.video();
    is_send(&video.targets());
    is_send(&video.share(
        session,
        ShareSource::Screen { id: 1 },
        ShareSettings::screen(),
    ));
    is_send(&video.update_share(session, ShareKind::Screen, ShareSettings::screen()));
    is_send(&video.stop_share(session, ShareKind::Screen));
    is_send(&video.watch(session, 1));
    is_send(&video.unwatch(session, 1));
    is_send(&reader.video_diagnostics_changed());
    let mut queries = client.engine.queries();
    is_send(&queries.changed());
    let mut lookups = queries.lookups();
    is_send(&lookups.ask(server.party_address(), None));
}
