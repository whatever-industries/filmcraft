//! Camera originals. The caller owns access to sibling files. Never resolve
//! a path from the embedded calibration or the camera's recording history.
use crate::{Mp4Source, Src};
use craft_insv::stitch::Projection;
use filmcraft_frame::{AudioBuffer, Chroma, PixelData, Region, VideoFrame};
use filmcraft_isobmff::TrackKind;
use filmcraft_media::{FrameRequest, MediaError, MediaInfo, MediaSource, Result, SharedReader, SharedSource};
use std::sync::{Arc, OnceLock};

impl craft_insv::ByteSource for Src {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.0.read_at(offset, buf)
    }
}

pub fn matches(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("insv"))
}

/// Only substitute the lens token in a camera basename. Never guess at a
/// neighbouring chapter, proxy, directory, or a name encoded in the file.
pub fn other_lens(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    let mut tokens = stem.split('_');
    let (kind, date, time, lens, part) = (tokens.next()?, tokens.next()?, tokens.next()?, tokens.next()?, tokens.next()?);
    if tokens.next().is_some() {
        return None;
    }
    if !matches(name)
        || !kind.eq_ignore_ascii_case("VID")
        || lens != "00"
        || date.len() != 8
        || time.len() != 6
        || part.is_empty()
        || ![date, time, part].iter().all(|s| s.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some(format!("{kind}_{date}_{time}_10_{part}.{ext}"))
}

fn unsupported(reason: &str) -> MediaError {
    MediaError::Unsupported(format!("INSV: {reason}"))
}

pub(crate) fn opener(name: &str, bytes: Arc<[u8]>) -> Option<Result<SharedSource>> {
    matches(name).then(|| open(name, Arc::new(filmcraft_media::reader::MemReader(bytes)), missing))
}
pub(crate) fn reader_opener(name: &str, _head: &[u8], r: &SharedReader) -> Option<Result<SharedSource>> {
    matches(name).then(|| open(name, r.clone(), missing))
}
fn missing(_: &str) -> Result<SharedReader> {
    Err(unsupported("open the _00_ file with its _10_ companion in the same folder"))
}

struct Panorama {
    primary: Mp4Source,
    second: Option<Mp4Source>,
    info: MediaInfo,
    circle: u32,
    lenses: [craft_insv::Lens; 2],
    projection: OnceLock<Option<Projection>>,
}

/// Open a dual-track file, paired single-lens originals or a packed low-resolution INSV.
/// Only ask the host for a sibling after identifying a calibrated single-lens original.
pub fn open(name: &str, r: SharedReader, sibling: impl FnOnce(&str) -> Result<SharedReader>) -> Result<SharedSource> {
    let src = Src(r);
    let meta = craft_insv::parse(&src)
        .map_err(|e| MediaError::Decode(e.to_string()))?
        .ok_or_else(|| unsupported("missing metadata trailer. For a lens pair select the _00_ original"))?;
    let lenses = meta.lenses.ok_or_else(|| unsupported("missing or invalid lens calibration"))?;
    let mut file = filmcraft_isobmff::open(&src).map_err(|e| MediaError::Decode(e.to_string()))?;
    let mut tracks = file.tracks.iter().enumerate().filter(|(_, t)| t.kind == TrackKind::Video);
    let Some(_) = tracks.next() else { return Err(unsupported("missing video")) };
    let index = tracks.next().map(|(i, _)| i);
    if tracks.next().is_some() {
        return Err(unsupported("unexpected extra video track"));
    }
    let embedded = if let Some(i) = index {
        let mut all = std::mem::take(&mut file.tracks);
        let mut other = file.clone();
        other.tracks.push(all.remove(i));
        file.tracks = all;
        Some(Mp4Source::from_index(name, src.clone(), other)?)
    } else {
        None
    };
    let primary = Mp4Source::from_index(name, src, file)?;
    let mut info = primary.info().clone();
    let v = info.video.as_mut().ok_or(MediaError::NoStream("video"))?;
    let circle = v.height;
    let (w, h) = Projection::dimensions(circle).ok_or_else(|| unsupported("invalid lens dimensions"))?;
    let second = if v.width == circle {
        let other = match embedded {
            Some(other) => other,
            None => {
                let peer = other_lens(name).ok_or_else(|| unsupported("expected a _00_ camera filename for paired lenses"))?;
                let bytes = Src(sibling(&peer)?);
                let peer_index = filmcraft_isobmff::open(&bytes).map_err(|e| MediaError::Decode(e.to_string()))?;
                if peer_index.tracks.iter().filter(|t| t.kind == TrackKind::Video).count() != 1 {
                    return Err(unsupported("expected a single video track in the second lens file"));
                }
                Mp4Source::from_index(&peer, bytes, peer_index)?
            }
        };
        let stream = other.info().video.as_ref().ok_or(MediaError::NoStream("second lens"))?;
        if (stream.width, stream.height) != (circle, circle)
            || i128::from(stream.frame_rate.num) * i128::from(v.frame_rate.den) != i128::from(v.frame_rate.num) * i128::from(stream.frame_rate.den)
            || (info.duration.0.abs_diff(other.info().duration.0) > v.frame_rate.frame_duration().0.unsigned_abs().saturating_mul(2))
        {
            return Err(unsupported("lens dimensions, frame rates or durations do not match"));
        }
        info.duration = info.duration.min(other.info().duration);
        v.bitrate = v.bitrate.zip(stream.bitrate).and_then(|(a, b)| a.checked_add(b));
        Some(other)
    } else if embedded.is_none()
        && v.width == circle * 2
        && meta.model.as_deref() == Some("Insta360 OneRS")
        && name.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("LRV_"))
    {
        None
    } else {
        return Err(unsupported("expected two square lenses"));
    };
    v.width = w;
    v.height = h;
    v.par = (1, 1);
    let model = meta.model.as_deref().filter(|s| s.len() <= 96 && !s.chars().any(char::is_control)).unwrap_or("dual fisheye");
    info.container = format!("INSV panorama ({model})");
    Ok(Arc::new(Panorama { primary, second, info, circle, lenses, projection: OnceLock::new() }))
}

fn planes<T: Copy + Send + Sync + Into<u16> + TryFrom<u16> + Default>(
    map: &Projection,
    a: &[Arc<Vec<T>>; 3],
    b: &[Arc<Vec<T>>; 3],
) -> Result<[Arc<Vec<T>>; 3]> {
    let plane = |i: usize| map.plane(&a[i], &b[i], i != 0).map(Arc::new).ok_or_else(|| MediaError::Decode("INSV lens plane size changed".into()));
    Ok([plane(0)?, plane(1)?, plane(2)?])
}

impl MediaSource for Panorama {
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn video_frame(&self, req: FrameRequest) -> Result<Arc<VideoFrame>> {
        let first = self.primary.video_frame(FrameRequest::full(req.time))?.cpu_pixels().map_err(MediaError::Decode)?;
        let (a, b) = if let Some(other) = &self.second {
            (first, other.video_frame(FrameRequest::full(req.time))?.cpu_pixels().map_err(MediaError::Decode)?)
        } else {
            let n = self.circle as usize;
            if first.width != self.circle * 2 || first.height != self.circle {
                return Err(unsupported("packed frame size changed"));
            }
            let crop = |x| first.cropped(Region { x, y: 0, w: n, h: n });
            // The ONE RS packed .insv places the _00_ picture on the left
            // and _10_ on the right. Other models can use a different order.
            (crop(0), crop(n))
        };
        if [a.width, a.height, b.width, b.height] != [self.circle; 4] {
            return Err(unsupported("lens frame size changed"));
        }
        let map = self.projection.get_or_init(|| Projection::new(self.lenses, self.circle)).as_ref().ok_or_else(|| unsupported("invalid projection"))?;
        let chroma = Chroma::C420;
        let data = match (&a.data, &b.data) {
            (PixelData::Yuv8 { planes: l, chroma: Chroma::C420, .. }, PixelData::Yuv8 { planes: r, chroma: Chroma::C420, .. }) => {
                PixelData::Yuv8 { planes: planes(map, l, r)?, chroma, alpha: None }
            }
            (PixelData::Yuv16 { planes: l, chroma: Chroma::C420, bits, .. }, PixelData::Yuv16 { planes: r, chroma: Chroma::C420, bits: right_bits, .. })
                if bits == right_bits =>
            {
                PixelData::Yuv16 { planes: planes(map, l, r)?, chroma, bits: *bits, alpha: None }
            }
            _ => return Err(unsupported("expected matching 4:2:0 lenses")),
        };
        let v = self.info.video.as_ref().ok_or(MediaError::NoStream("video"))?;
        Ok(Arc::new(VideoFrame { width: v.width, height: v.height, data, par: (1, 1), color: a.color, pts: a.pts }))
    }
    fn audio(&self, start: i64, frames: usize, sample_rate: u32) -> Result<AudioBuffer> {
        self.primary.audio(start, frames, sample_rate)
    }
    fn audio_stream(&self, stream: usize, start: i64, frames: usize, sample_rate: u32) -> Result<AudioBuffer> {
        self.primary.audio_stream(stream, start, frames, sample_rate)
    }
}
