"""Hand an open reel between two native editors while checking Bob's Program monitor."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import feature_reels as feature
import run as trial
from cross_drive_recovery import editor, trim


PLACEMENT = 8  # Leave ample playback lead-in for an independent Save on a busy Mac.


def due(get, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = get()
        if result:
            return result
        time.sleep(0.025)
    raise AssertionError("timed out waiting for " + description)


def sample(app, name):
    path = trial.root / (name + ".png")
    app.req("ui.screenshot", {"id": "program.picture", "path": str(path)})
    pixels = subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-i", str(path),
                                      "-vf", "crop=8:8", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
    assert len(pixels) == 8 * 8 * 3
    return tuple(round(sum(pixels[c::3]) / 64) for c in range(3))


def monitor(app):
    perf = app.req("perf.stats", {})
    return perf["monitor"], perf["playback"]["playing"]


def at_frame(app, frame):
    m, _ = monitor(app)
    return m["frame"] == frame and m["revision"] == m["projectRevision"]


def still(app, frame, name):
    app.cmd("playhead.set", frame=frame)
    due(lambda: at_frame(app, frame), "the reference frame")
    return sample(app, name)


def duration(app, reel):
    return app.cmd("sequence.inspect", item=reel)["video"][-1]["items"][PLACEMENT]["duration"]


def prepare(source):
    doc = json.loads(source.read_bytes())
    project = doc["project"]
    ids = [r["Item"] for r in feature.reels_bin(project["root"])["children"]]
    sequences = [project["items"][str(i)]["kind"]["Sequence"] for i in ids]
    assert len(ids) == 12 and all(sum(len(t["items"]) for k in ("video_tracks", "audio_tracks")
                                      for t in s[k]) == 2000 for s in sequences)
    tracks = sequences[0]["video_tracks"]
    top = tracks[-1]["items"][PLACEMENT]
    for track, rgb in zip(tracks[-2:], ([0., 1., 0.], [1., 0., 0.])):
        clip = track["items"][PLACEMENT]
        media = project["items"][str(clip["item"])]["kind"]["Media"]
        media.update(media={"Generator": {"ColorMatte": {"color": [*rgb, 1.]}}}, offline=False)
    raw = trial.root / "visible-reel.fcproj"
    raw.write_text(json.dumps(doc))
    folder = trial.root / "modular"
    subprocess.run([trial.binary_dir / "examples/project_folder", "pack", raw, folder], check=True)
    expected = trial.root / "reference.fcproj"
    top["duration"] -= trial.FRAME_TICKS
    expected.write_text(json.dumps(doc))
    return folder / "project.fcmod", expected, ids, top["id"], top["start"], top["duration"] + trial.FRAME_TICKS


def run(source, speed):
    path, reference, ids, clip, placement_start, original = prepare(source)
    reel = ids[0]
    frame = (placement_start + original - 1) // trial.FRAME_TICKS
    _, initial = feature.published(path)
    keys = {initial[i]: i for i in ids}
    with ExitStack() as stack:
        reader = trial.App("Reference")
        stack.callback(reader.end)
        reader.cmd("file.open", path=str(reference))
        reader.cmd("sequence.open", item=reel)
        green = still(reader, frame, "new-reference")
        assert green[1] > max(green[0], green[2]) + 80, green
        bob = editor(stack, "Bob", path, reel)
        red = still(bob, frame, "original-reference")
        assert red[0] > max(red[1], red[2]) + 80, red
        bob.cmd("project.deselectAll")
        alice = editor(stack, "Alice", path, reel)
        trim(alice, clip, 1)
        # Slow playback leaves time to capture a single changed frame on a busy desktop.
        start = frame - 7 if speed < 1 else frame - 14 * 24
        bob.cmd("playhead.set", frame=start)
        bob.req("ui.playback", {"action": "play", "speed": speed})
        due(lambda: monitor(bob)[0]["playheadFrame"] > start, "Bob playing before Alice saves")
        clock = time.monotonic()
        before, playing = monitor(bob)
        assert playing and before["playheadFrame"] < frame
        alice.cmd("file.save")
        head, saved = feature.published(path)
        assert {i for i in initial if saved[i] != initial[i]} == {reel}
        keys[saved[reel]] = reel
        # sequence.inspect is passive. sharedStatus would refresh Bob itself.
        due(lambda: duration(bob, reel) == original - trial.FRAME_TICKS, "Bob's ordinary background refresh")
        after, playing = monitor(bob)
        assert playing and before["playheadFrame"] <= after["playheadFrame"] < frame, (before, after)
        # Allow for frame rounding and a monitor update between control requests.
        elapsed = time.monotonic() - clock
        assert after["playheadFrame"] - before["playheadFrame"] <= elapsed * 24 * speed + 3, (before, after, elapsed)
        assert bob.cmd("project.binStatus")["dirtyBins"] == []
        held = trial.fails(lambda: bob.cmd("project.select", items=[reel]), "Alice")
        assert "held" in held and not bob.cmd("state.inspect")["project_selection"]
        print("PASS saved trim arrived in Bob's clean, open reel while Alice held it", flush=True)
        last = after["playheadFrame"]

        def boundary():
            nonlocal last
            m, playing = monitor(bob)
            assert playing and last <= m["playheadFrame"], m
            last = m["playheadFrame"]
            if m["revision"] != m["projectRevision"] or m["frame"] is None:
                return False
            if speed == 1:
                return m["frame"] >= frame
            assert last <= frame, "the edited frame was skipped"
            return m["frame"] == frame

        due(boundary, "the changed frame during continuous playback")
        if speed == 1:
            print("PASS normal-speed playback continued across the peer save and the revised cut", flush=True)
        else:
            picture = sample(bob, "handoff-playing")
            end, playing = monitor(bob)
            assert playing and end["frame"] == end["playheadFrame"] == frame, end
            assert all(abs(a - b) < 8 for a, b in zip(picture, green)), (picture, green)
            print(f"PASS Bob played through frame {frame}; original RGB {red}, saved RGB {green}, live RGB {picture}", flush=True)
        bob.req("ui.playback", {"action": "stop"})
        alice.cmd("project.deselectAll")
        bob.cmd("project.select", items=[reel])
        trim(bob, clip, 1)
        bob.cmd("file.save")
        final, current = feature.published(path)
        assert head != final and {i for i in saved if current[i] != saved[i]} == {reel}
        keys[current[reel]] = reel
        for app in (alice, bob):
            status = app.cmd("project.sharedStatus")
            assert status["folderRevision"] == final and status["residentSequences"] == [reel]
            assert feature.read_set(app, keys) == {reel}
        reopened = trial.App("Reopened")
        stack.callback(reopened.end)
        reopened.cmd("file.open", path=str(path))
        assert duration(reopened, reel) == original - 2 * trial.FRAME_TICKS
        print("PASS same sequence reopened with both trims; eleven unrelated reel records unchanged and unread by either editor", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error("enable Python assertions")
    trial.binary_dir = Path(os.environ.get("CARGO_TARGET_DIR", trial.REPO / "target")).resolve() / "debug"
    os.environ["RUST_LOG"] = "warn,filmcraft_format::record_reads=trace"
    for speed in (1.0, 0.04):
        with tempfile.TemporaryDirectory(prefix="filmcraft-handoff-") as temp:
            trial.root = Path(temp).resolve()
            run(args.fixture.resolve(), speed)
