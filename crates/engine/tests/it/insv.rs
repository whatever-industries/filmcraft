//! Entirely generated fixtures. Two solid colours distinguish the front and
//! back after reopening without needing camera footage in the repository.
use filmcraft_engine::Session;
use filmcraft_media::FrameRequest;
use filmcraft_project::ItemId;
use filmcraft_time::Tick;
use serde_json::json;
use std::path::Path;

fn movie(path: &Path, colors: &[u8]) {
    use craft_video::h264::{Encoder, EncoderConfig, PacketFormat, YuvFrame};
    use filmcraft_isobmff::{AvcConfig, Brand, Mp4Writer, SampleEntry, TrackConfig, WriteSample, WriterOptions};
    let mut mux = Mp4Writer::new(std::io::Cursor::new(Vec::new()), WriterOptions::new(Brand::Mp4)).unwrap();
    let mut pending = Vec::new();
    for &luma in colors {
        let mut cfg = EncoderConfig::new(96, 96, 25, 1);
        cfg.format = PacketFormat::LengthPrefixed;
        cfg.bframes = 0;
        cfg.threads = 1;
        let mut enc = Encoder::new(cfg).unwrap();
        let config = AvcConfig::parse(&enc.avcc()).unwrap();
        let track = mux.add_track(TrackConfig::new(SampleEntry::avc(config, 96, 96), 25)).unwrap();
        let frame = YuvFrame { y: &[luma; 96 * 96], u: &[128; 48 * 48], v: &[128; 48 * 48], y_stride: 96, uv_stride: 48 };
        let mut packets = enc.encode(&frame, 0).unwrap();
        packets.extend(enc.flush());
        pending.push((track, packets));
    }
    for (track, packets) in pending {
        for packet in packets {
            mux.write_sample(track, WriteSample { data: &packet.data, duration: 1, composition_offset: 0, is_sync: packet.keyframe }).unwrap();
        }
    }
    std::fs::write(path, mux.finish().unwrap().into_inner()).unwrap();
}

fn calibrate(path: &Path) {
    // Two model lenses centred on a synthetic 192 x 96 strip.
    let lens = |x| format!("2_85_85_{x}_48_0_0_0_0_0_0_0_0_0_0_0_192_96_0");
    let offset = format!("2_{}_{}", lens(48), lens(144));
    assert!(offset.len() < 128);
    let mut data = std::fs::read(path).unwrap();
    let start = data.len();
    data.extend([0xb2, 3, offset.len() as u8]);
    data.extend(offset.as_bytes());
    let size = (data.len() - start) as u32;
    data.extend([1, 1]);
    data.extend(size.to_le_bytes());
    data.extend([0; 32]);
    data.extend((size + 6 + 72).to_le_bytes());
    data.extend(3u32.to_le_bytes());
    data.extend(b"8db42d694ccc418790edff439fe026bf");
    std::fs::write(path, data).unwrap();
}

fn roundtrip(path: &Path) {
    let mut app = Session::default();
    let result = app.execute("file.import", json!({"paths":[path]})).unwrap();
    let id = ItemId(result["items"][0].as_u64().unwrap_or_else(|| panic!("{result}")));
    app.execute("file.newSequenceFromClip", json!({"items":[id.0]})).unwrap();
    let doc = path.with_extension("fcproj");
    app.execute("file.save", json!({"path":doc})).unwrap();
    drop(app);
    let mut reopened = Session::default();
    reopened.execute("file.open", json!({"path":doc})).unwrap();
    assert!(!reopened.active_sequence().unwrap().video_tracks[0].items.is_empty());
    let source = reopened.source(id).unwrap();
    assert!(source.info().container.contains("INSV"));
    let f = source.video_frame(FrameRequest::full(Tick::ZERO)).unwrap();
    assert_eq!(f.width, f.height * 2);
    let y = f.luma8();
    let mid = y.len() / 2;
    assert!(y[mid + f.width as usize / 2] > y[mid].saturating_add(100), "front white, back black");
}

#[test]
fn two_tracks_share_one_container() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("camera.INSV");
    movie(&path, &[235, 16]);
    calibrate(&path);
    roundtrip(&path);
}

#[test]
fn paired_lenses_require_the_matching_second_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("VID_20240201_123456_00_001.insv");
    movie(&path, &[235]);
    calibrate(&path);
    let s = Session::default();
    let probe = || s.media.probe_file(path.to_str().unwrap(), &*s.services);
    assert!(probe().err().unwrap().to_string().contains("_10_001.insv"));
    movie(&dir.path().join("VID_20240201_123456_10_001.insv"), &[16]);
    assert!(probe().is_ok());
    roundtrip(&path);
}
