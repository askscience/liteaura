//! Listening operations through a real ffmpeg: loudness normalization and
//! ducking the music under a voice. The "voice" is a tone that speaks from
//! 2 s to 4 s and from 6 s to 7 s; the "music" is a quiet tone throughout.

use serde_json::json;
use shiny_capture_plugin::editor::analyze;
use shiny_capture_plugin::editor::media;
use shiny_capture_plugin::editor::project::{apply_all, Project};
use std::path::PathBuf;
use std::process::Command;

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

fn make() -> (PathBuf, PathBuf) {
    let d = std::env::temp_dir().join(format!("capture-analyze-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let voice = d.join("voice.wav");
    let music = d.join("music.wav");
    let run = |args: &[&str]| {
        let st = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).status().unwrap();
        assert!(st.success(), "{args:?}");
    };
    run(&[
        "-f", "lavfi", "-i",
        "sine=f=300:d=9,volume='if(between(t,2,4)+between(t,6,7),0.5,0)':eval=frame",
        voice.to_str().unwrap(),
    ]);
    run(&["-f", "lavfi", "-i", "sine=f=800:d=9,volume=0.2", music.to_str().unwrap()]);
    (voice, music)
}

#[test]
fn normalize_and_duck_listen_to_the_sound() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg missing: skipped");
        return;
    }
    let (voice, music) = make();

    // The measurement itself.
    let i = analyze::loudness(&music, 0, 0.0, 9.0).unwrap();
    assert!(i < -20.0 && i > -45.0, "{i}");
    let spans = analyze::speech(&voice, 0, 0.0, 9.0, -38.0).unwrap();
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert!((spans[0].0 - 2.0).abs() < 0.1 && (spans[0].1 - 4.0).abs() < 0.1, "{spans:?}");
    assert!((spans[1].0 - 6.0).abs() < 0.1 && (spans[1].1 - 7.0).abs() < 0.1, "{spans:?}");

    let mut p = Project { width: 640, height: 360, fps: 30, ..Project::default() };
    for (id, f) in [("mv", &voice), ("mm", &music)] {
        let info = media::probe(f).unwrap();
        let mid = p.add_media(f, info, vec![]);
        p.media.iter_mut().find(|m| m.id == mid).unwrap().id = id.into();
    }
    while p.tracks.iter().filter(|t| t.kind == "audio").count() < 2 {
        apply_all(&mut p, json!([{"op": "add_track", "kind": "audio"}]).as_array().unwrap()).unwrap();
    }
    let audio: Vec<String> = p.tracks.iter().filter(|t| t.kind == "audio").map(|t| t.id.clone()).collect();
    assert!(audio.len() >= 2);
    apply_all(&mut p, json!([
        {"op": "add_clip", "media": "mv", "track": audio[0], "at": 0},
        {"op": "add_clip", "media": "mm", "track": audio[1], "at": 0},
    ]).as_array().unwrap()).unwrap();
    let m_clip = p.clips.iter().find(|c| c.media == "mm").unwrap().id.clone();

    // Normalize: the gain brings the music to -16 LUFS.
    apply_all(&mut p, json!([{"op": "normalize", "clips": [m_clip]}]).as_array().unwrap()).unwrap();
    let c = p.clips.iter().find(|c| c.id == m_clip).unwrap();
    assert!((c.fx.gain_db - (-16.0 - i)).abs() < 0.2, "gain {} for {i} LUFS", c.fx.gain_db);

    // Duck: the music dips while the voice speaks, and comes back.
    apply_all(&mut p, json!([{"op": "duck", "clips": [m_clip], "amount_db": -12}]).as_array().unwrap()).unwrap();
    let c = p.clips.iter().find(|c| c.id == m_clip).unwrap();
    assert!(c.has_keys("volume"));
    let low = 10f64.powf(-12.0 / 20.0);
    for (u, want) in [(1.0, 1.0), (3.0, low), (5.0, 1.0), (6.5, low), (8.5, 1.0)] {
        let v = c.value_at("volume", u, -1.0);
        assert!((v - want).abs() < 0.02, "volume at {u}: {v}, want {want}");
    }
}
