"""Rehearse streaming checkpoints with an ejectable project volume and native editors."""
import argparse
from collections import Counter
from contextlib import ExitStack, contextmanager
import fcntl
import hashlib
import json
import os
import plistlib
from pathlib import Path
import re
import subprocess
import tempfile
import time

import feature_reels as feature
import run as trial


class ProjectVolume:
    def __init__(self, backing):
        self.image = backing / "trial.sparseimage"
        self.mount = trial.root / "volume"
        self.device = None
        subprocess.run(["hdiutil", "create", "-quiet", "-size", "512m", "-type", "SPARSE",
                        "-fs", "APFS", "-volname", "FilmCraft Recovery Trial", self.image], check=True)

    def attach(self):
        self.mount.mkdir(exist_ok=True)
        plist = subprocess.check_output(["hdiutil", "attach", "-plist", "-nobrowse",
                                        "-mountpoint", self.mount, self.image])
        mounted = next(e for e in plistlib.loads(plist)["system-entities"] if e.get("mount-point") == str(self.mount))
        self.device = mounted["dev-entry"]
        assert self.mount.stat().st_dev != trial.root.stat().st_dev

    def detach(self):
        if self.device:
            subprocess.run(["hdiutil", "detach", self.device, "-quiet"], check=True)
            self.device = None


def until(get, description):
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        value = get()
        if value:
            return value
        time.sleep(0.04)
    raise AssertionError("timed out waiting for " + description)


def index_at(session, root):
    data = (session / "checkpoint-records" / root).read_bytes()
    assert hashlib.sha256(data).hexdigest() == root
    return json.loads(data)["records"]  # Requires the cross-volume streaming path.


def marker(session):
    path = session / "session.json"
    if path.exists():
        meta = json.loads(path.read_bytes())
        if meta.get("checkpoint"):
            return meta
    return None


def checkpoint(session, head, previous=None):
    def ready():
        meta = marker(session)
        if meta and meta["checkpoint"] != previous and meta["historyOrigin"]["revision"] == head:
            return meta
    return until(ready, "published checkpoint for the requested shared revision")


def reel_state(app, item):
    state = app.cmd("sequence.inspect", item=item)
    for key in ("selection", "transitionSelection", "gapSelection", "playhead"):
        state.pop(key)
    signature = hashlib.sha256(json.dumps(state, sort_keys=True).encode()).hexdigest()
    duration = state["video"][0]["items"][0]["duration"]
    return signature, duration


def editor(stack, name, path, reel):
    app = trial.App(name)
    stack.callback(app.end)
    app.cmd("file.openSharedBinList", path=str(path))
    app.cmd("project.joinShared", name=name)
    assert app.cmd("project.sharedStatus")["residentSequences"] == []
    app.cmd("sequence.open", item=reel)
    app.cmd("project.select", items=[reel])
    assert app.cmd("project.sharedStatus")["residentSequences"] == [reel]
    return app


def trim(app, clip, frames):
    result = app.cmd("timeline.trim", clip=clip, edge="out", deltaFrames=-frames, linked=False)
    assert result["delta"] == -frames * trial.FRAME_TICKS


@contextmanager
def publication_gate(folder):
    # Model the existing maintenance transaction. Its gate makes the writer
    # wait after staging its immutable index and before publishing session.json.
    with (folder / ".retention-commit.lock").open("a+b") as gate, (folder / ".writer.lock").open("rb") as writer:
        fcntl.flock(gate, fcntl.LOCK_EX)
        fcntl.flock(writer, fcntl.LOCK_EX)
        yield


def staged_trim(directory, published, reel, duration):
    old_items = dict(index_at(directory.parent, published)["items"])
    for entry in directory.iterdir():
        if entry.name == published or not re.fullmatch("[0-9a-f]{64}", entry.name):
            continue
        try:
            data = entry.read_bytes()
        except FileNotFoundError:
            continue  # Cleanup of an older index can follow marker publication.
        if hashlib.sha256(data).hexdigest() != entry.name:
            continue
        index = json.loads(data)
        records = index["records"]
        new_items = dict(records["items"])
        if {i for i in old_items if old_items[i] != new_items[i]} != {reel}:
            continue
        position = [i for i, _ in records["items"]].index(reel)
        start, size = index["locations"][1 + len(records["bins"]) + position]
        with (directory / "records.bin").open("rb") as packed:
            packed.seek(start)
            payload = packed.read(size)
        assert hashlib.sha256(payload).hexdigest() == new_items[reel]
        cut = json.loads(payload)["kind"]["Sequence"]["video_tracks"][0]["items"][0]
        assert cut["duration"] == duration
        return entry.name
    return None


def check_reads(log, offset, keys, expected):
    with log.open("rb") as stream:
        stream.seek(offset)
        hashes = re.findall(rb"read record ([a-f0-9]{64})", stream.read())
    reads = Counter(keys[h.decode()] for h in hashes if h.decode() in keys)
    assert set(reads) == expected, ("timeline reads since baseline", reads, expected)
    return reads


def run_case(volume, source, case, ids, clips, bin_id):
    print(f"Running {case} on the disposable project volume", flush=True)
    folder = volume.mount / case
    subprocess.run([trial.binary_dir / "examples/project_folder", "pack", source, folder], check=True)
    path = folder / "project.fcmod"
    base, original = feature.published(path)
    keys = {original[i]: i for i in ids}
    with ExitStack() as stack:
        ref = trial.App("Original" + case)
        stack.callback(ref.end)
        ref.cmd("file.open", path=str(source))
        original_cuts = [reel_state(ref, i) for i in ids]
    assert all(cut[1] // trial.FRAME_TICKS == 47 for cut in original_cuts[:2])
    expected = original_cuts.copy()
    head = base
    with ExitStack() as stack:
        alice = editor(stack, "Alice" + case, path, ids[0])
        profile = alice.data
        session = Path(alice.cmd("file.autoSaveStatus")["sessionDir"])
        assert session.stat().st_dev != folder.stat().st_dev
        trim(alice, clips[0], 1)
        first_cut = reel_state(alice, ids[0])
        first = checkpoint(session, base)
        assert len(index_at(session, first["checkpoint"])["items"]) == len(original)
        assert alice.cmd("project.binStatus")["dirtyBins"] == [bin_id]
        assert first_cut[1] == original_cuts[0][1] - trial.FRAME_TICKS
        log = profile / "Logs/filmcraft.log"
        check_reads(log, 0, keys, set(ids))
        offset = log.stat().st_size
        latest = first
        if case != "solo":
            bob = editor(stack, "Bob" + case, path, ids[1])
            trim(bob, clips[1], 2)
            expected[1] = reel_state(bob, ids[1])
            assert expected[1][1] == original_cuts[1][1] - 2 * trial.FRAME_TICKS
            saved = bob.cmd("file.save")
            head, current = feature.published(path)
            assert head == saved["folderRevision"]
            assert {i for i in original if original[i] != current[i]} == {ids[1]}
            keys[current[ids[1]]] = ids[1]
            assert alice.cmd("project.sharedStatus")["folderRevision"] == head
            # Wait for the peer-refresh checkpoint so its revision and the later
            # trim can be distinguished even when they share a project revision.
            latest = checkpoint(session, head, first["checkpoint"])
            assert latest["revision"] > first["revision"]
        assert alice.cmd("project.sharedStatus")["residentSequences"] == [ids[0]]
        trim(alice, clips[0], 1)
        if case == "interrupted":
            staged_dir = session / "checkpoint-records"
            with publication_gate(folder):
                held = marker(session)
                assert held == latest
                staged = until(lambda: staged_trim(staged_dir, held["checkpoint"], ids[0],
                                                   original_cuts[0][1] - 2 * trial.FRAME_TICKS),
                               "second-trim index staged before its marker")
                assert marker(session) == held and staged != held["checkpoint"]
                alice.proc.kill()
                alice.proc.wait(10)
                assert marker(session) == held
            expected[0] = first_cut
        else:
            expected[0] = reel_state(alice, ids[0])
            assert expected[0][1] == original_cuts[0][1] - 2 * trial.FRAME_TICKS
            final = checkpoint(session, head, latest["checkpoint"])
            assert final["revision"] > latest["revision"]
            assert alice.cmd("project.binStatus")["dirtyBins"] == [bin_id]
            assert alice.cmd("project.sharedStatus")["residentSequences"] == [ids[0]]
            alice.proc.kill()
            alice.proc.wait(10)
        counts = check_reads(log, offset, keys, {ids[0]} if case == "solo" else set(ids[:2]))
        if case != "solo":
            assert counts[ids[1]] == 1, counts
    volume.detach()
    assert not path.exists()
    with ExitStack() as stack:
        fresh = trial.App("Recover" + case, profile)
        stack.callback(fresh.end)
        candidates = fresh.cmd("file.recoveryList")
        assert len(candidates) == 1 and candidates[0]["id"] == session.name
        fresh.cmd("file.recover", id=session.name)
        for i, cut in zip(ids, expected):
            assert reel_state(fresh, i) == cut, ("offline reel", i)
    volume.attach()
    feature.verify_reader(path, "Returned" + case, ids[:2],
                          [original_cuts[0][1], expected[1][1]])
    print(f"PASS {case}: all 12 recovered offline; Reel 01/02 frames "
          f"{expected[0][1] // trial.FRAME_TICKS}/{expected[1][1] // trial.FRAME_TICKS}; "
          f"project-volume reel reads after first checkpoint {dict(counts)}; original reopened", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("--recovery-parent", type=Path, default=Path("/private/tmp"))
    args = parser.parse_args()
    if not __debug__:
        parser.error("Python assertions must be enabled")
    source = args.fixture.resolve()
    project = json.loads(source.read_bytes())["project"]
    bin_ = feature.reels_bin(project["root"])
    ids = [entry["Item"] for entry in bin_["children"]]
    sequences = [project["items"][str(i)]["kind"]["Sequence"] for i in ids]
    assert len(ids) == 12 and all(sum(len(t["items"]) for key in ("video_tracks", "audio_tracks")
                                      for t in seq[key]) == 2000 for seq in sequences)
    clips = [s["video_tracks"][0]["items"][0]["id"] for s in sequences[:2]]
    trial.binary_dir = Path(os.environ.get("CARGO_TARGET_DIR", trial.REPO / "target")).resolve() / "debug"
    os.environ["RUST_LOG"] = "warn,filmcraft_format::record_reads=trace"
    with tempfile.TemporaryDirectory(dir=args.recovery_parent) as local, tempfile.TemporaryDirectory(dir=source.parent) as backing:
        trial.root = Path(local).resolve()
        assert trial.root.stat().st_dev != source.stat().st_dev, "fixture and recovery must live on two drives"
        volume = ProjectVolume(Path(backing))
        volume.attach()
        try:
            for case in ("solo", "peer", "interrupted"):
                run_case(volume, source, case, ids, clips, bin_["id"])
        finally:
            volume.detach()
