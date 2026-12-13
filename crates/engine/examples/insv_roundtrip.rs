//! Local-only fixture check. Pass a camera original, never a folder to crawl.
use filmcraft_engine::Session;
use filmcraft_media::FrameRequest;
use filmcraft_project::ItemId;
use filmcraft_time::Tick;
use serde_json::json;
use std::path::PathBuf;

fn main() {
    let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    assert!(!paths.is_empty(), "pass at least one .insv original");
    for path in paths {
        let tmp = tempfile::tempdir().unwrap();
        let doc = tmp.path().join("panorama.fcproj");
        let mut s = Session::default();
        let probed = s.media.probe_file(path.to_str().unwrap(), &*s.services).unwrap();
        let info = probed.info();
        let v = info.video.as_ref().unwrap();
        println!("{} {}x{} {}s", info.container, v.width, v.height, info.duration.seconds());
        assert_eq!(v.width, 2 * v.height);
        assert!(info.container.starts_with("INSV panorama") && info.has_audio());
        let r = s.execute("file.import", json!({"paths":[path]})).unwrap();
        let id = ItemId(r["items"][0].as_u64().unwrap_or_else(|| panic!("{r}")));
        s.execute("file.newSequenceFromClip", json!({"items":[id.0]})).unwrap();
        s.execute("file.save", json!({"path":doc})).unwrap();
        drop(s);
        let mut t = Session::default();
        t.execute("file.open", json!({"path":doc})).unwrap();
        let seq = t.active_sequence().unwrap();
        assert!(!seq.video_tracks[0].items.is_empty() && !seq.audio_tracks[0].items.is_empty());
        let src = t.source(id).unwrap();
        assert_eq!(src.info().container, info.container);
        let mut previous = None;
        for time in [Tick::ZERO, Tick(info.duration.0 / 2)] {
            let f = src.video_frame(FrameRequest::full(time)).unwrap();
            assert_eq!((f.width, f.height), (v.width, v.height));
            let l = f.luma8();
            let w = v.width as usize;
            let equator = &l[l.len() / 2..l.len() / 2 + w];
            assert!(equator.split(|&n| n > 3).map(<[u8]>::len).max().unwrap_or(0) < w / 8);
            assert!(l[..w].iter().any(|&n| n > 3) && l[l.len() - w..].iter().any(|&n| n > 3));
            assert!(previous.as_ref() != Some(&l));
            previous = Some(l);
            println!("decoded frame at {}s", time.seconds());
        }
        let (image, offline) = t.try_render_program_with_offline_at(0.25, Tick::ZERO).unwrap();
        assert!(offline.is_empty(), "{offline:?}");
        assert_eq!(image.w, 2 * image.h);
        assert!(image.px.as_chunks::<4>().0.iter().any(|p| p[0] > 0.04 && p[3] > 0.9));
        println!("rendered {}x{} timeline preview", image.w, image.h);
        let audio = src.audio(48_000, 48_000, 48_000).unwrap();
        assert!(audio.channels.iter().flatten().any(|v| v.abs() > 1e-6));
        println!("PASS import, sequence, save, reopen, frames and audio");
    }
}
