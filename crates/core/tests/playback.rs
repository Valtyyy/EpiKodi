//! The playback fixture works from outside the crate, offline, with no libmpv
//! and no GTK: what resume (#60) and next episode (#61) tests build on.

use om_core::testing::{EPISODE_DURATION_MS, EPISODE_ID, PlaybackFixture};
use om_core::{EndReason, MediaKind, PlaybackStatus};

#[tokio::test]
async fn a_scripted_playback_runs_from_play_to_the_end() {
    let f = PlaybackFixture::new().await;
    f.start();

    let state = f.play_until_playing(EPISODE_ID).await;
    assert_eq!(
        (state.kind, state.duration_ms),
        (Some(MediaKind::Episode), Some(EPISODE_DURATION_MS))
    );

    f.engine.advance_to(12.0);
    f.reach(|s| s.position_ms == 12_000).await;
    f.engine.finish(EndReason::Eof);
    let state = f.reach_status(PlaybackStatus::Ended).await;
    assert_eq!(state.media_item_id.as_deref(), Some(EPISODE_ID));
    assert_eq!(f.repos.progress.get(EPISODE_ID).await.unwrap(), None);
}
