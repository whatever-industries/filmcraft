"""Run both independent reel Save orders with two cold native editors on macOS."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

import run as trial


def reels_bin(root):
    if root["name"] == "Reels":
        return root
    for entry in root["children"]:
        if "children" in entry or "Bin" in entry:
            found = reels_bin(entry.get("Bin", entry))
            if found:
                return found
    return None


def published(path):
    raw = path.read_bytes()
    manifest = json.loads(raw)
    return hashlib.sha256(raw).hexdigest(), dict(manifest["items"])


def durations(reader, reels):
    return [
        reader.cmd("sequence.inspect", item=i)["video"][0]["items"][0]["duration"]
        for i in reels
    ]


def verify_reader(path, name, reels, expected):
    reader = trial.App(name)
    try:
        reader.cmd("file.open", path=str(path))
        assert durations(reader, reels) == expected
    finally:
        reader.end()


def read_set(editor, keys):
    log = (editor.data / "Logs/filmcraft.log").read_text()
    opened = set(re.findall(r"read record ([a-f0-9]{64})", log))
    assert opened, "record trace is inactive"
    return {i for digest, i in keys.items() if digest in opened}


def protect(folder, payloads):
    # An accidentally introduced full read fails even if it bypasses the format reader.
    rules = " ".join(f"(literal {json.dumps(str(folder / h))})" for h in payloads)
    policy = f"(version 1)(allow default)(deny file-read-data {rules})"
    return ["/usr/bin/sandbox-exec", "-p", policy]


def verify_missing_listing(folder, known_keys):
    copy = trial.root / "missing-listing"
    shutil.copytree(folder, copy)
    listing = copy / "bin-list-0.json"
    listing.unlink()
    reader = trial.App("Missing", launch_prefix=protect(copy, known_keys))
    try:
        trial.fails(lambda: reader.cmd("file.openSharedBinList", path=str(copy / "project.fcmod")), "listing is missing")
        assert read_set(reader, known_keys) == set()
        assert reader.cmd("state.inspect")["open_sequences"] == []
        shutil.copyfile(folder / listing.name, listing)
        # Same valid project data, with a different published manifest digest.
        with (copy / "project.fcmod").open("ab") as manifest:
            manifest.write(b"\n")
        trial.fails(lambda: reader.cmd("file.openSharedBinList", path=str(copy / "project.fcmod")), "stale")
        assert read_set(reader, known_keys) == set()
    finally:
        reader.end()


def verify_order(source, project, order):
    folder = trial.root / order
    subprocess.run([trial.binary_dir / "examples/project_folder", "pack", source, folder], check=True)
    path = folder / "project.fcmod"
    base, original = published(path)
    bin_ = reels_bin(project["root"])
    ids = [entry["Item"] for entry in bin_["children"]]
    items = [project["items"][str(i)] for i in ids]
    assert len(ids) == 12
    for item in items:
        seq = item["kind"]["Sequence"]
        assert sum(len(t["items"]) for key in ("video_tracks", "audio_tracks") for t in seq[key]) == 2000
    cuts = [item["kind"]["Sequence"]["video_tracks"][0]["items"][0] for item in items[:2]]
    baseline = [cut["duration"] for cut in cuts]
    known_keys = {original[i]: i for i in ids}
    if order == "AB":
        verify_missing_listing(folder, known_keys)
    saved_checkpoint = trial.root / f"offline-{order}"
    with ExitStack() as stack:
        editors = []
        row_prefixes = []
        for index, who in enumerate(("Alice", "Bob")):
            profile = trial.root / f"{who}-{order}"
            profile.mkdir()
            assert not list(profile.iterdir())
            app = trial.App(who + order, profile)
            stack.callback(app.end)
            editors.append(app)
            app.cmd("file.openSharedBinList", path=str(path))
            assert not app.cmd("state.inspect")["open_sequences"]
            app.cmd("project.joinShared", name=who)
            status = app.cmd("project.sharedStatus")
            assert status["residentSequences"] == [] and status["folderRevision"] == base
            view = app.cmd("projectPanel.openBin", bin=bin_["id"], how="tab")
            rows = reels_bin(app.cmd("project.inspect")["root"])["children"]
            assert [(row["item"], row["name"], row["type"]) for row in rows] == [(i, item["name"], "Sequence") for i, item in zip(ids, items)]
            assert all(row["duration"] is None for row in rows)
            prefix = f"projectBin.{view['tab']}.item."
            row_prefixes.append(prefix)
            for _ in range(60):
                controls = app.req("ui.elements", {"prefix": prefix})
                if [(c["id"], c["label"]) for c in controls] == [(prefix + str(i), item["name"]) for i, item in zip(ids, items)]:
                    break
                time.sleep(0.1)
            else:
                raise AssertionError(("native bin listing", controls))
            assert read_set(app, known_keys) == set()
            assert app.cmd("project.sharedStatus")["residentSequences"] == []
        for index, app in enumerate(editors):
            reel = ids[index]
            app.req("ui.click", {"id": row_prefixes[index] + str(reel), "count": 2})
            for _ in range(60):
                if app.cmd("state.inspect")["open_sequences"] == [reel]:
                    break
                time.sleep(0.1)
            else:
                raise AssertionError(("opening the reel from the bin", reel))
            trim = app.cmd("timeline.trim", clip=cuts[index]["id"], edge="out", deltaFrames=-(index + 1), linked=False)
            assert trim["delta"] == -(index + 1) * trial.FRAME_TICKS
            assert app.cmd("project.binStatus")["dirtyBins"] == [bin_["id"]]
            assert app.cmd("project.sharedStatus")["residentSequences"] == [reel]
            assert read_set(app, known_keys) == {reel}
        # Wait for both real background journals. A quick Save can otherwise hide
        # a full-project scan in the first checkpoint.
        for index, editor in enumerate(editors):
            for _ in range(300):
                status = editor.cmd("file.autoSaveStatus")
                session = Path(status["sessionDir"])
                marker = session / "session.json"
                if marker.is_file() and (hash_ := json.loads(marker.read_text()).get("checkpoint")):
                    recovery = json.loads((session / "checkpoint-records" / hash_).read_text())
                    assert len(recovery["cloned_records"]["items"]) == len(original)
                    break
                time.sleep(0.1)
            else:
                raise AssertionError(("background checkpoint", status))
            assert editor.cmd("project.binStatus")["dirtyBins"] == [bin_["id"]]
            assert read_set(editor, known_keys) == {ids[index]}
            if index == 0:
                shutil.copytree(session, saved_checkpoint / "Recovery" / session.name)
        expected = list(baseline)
        previous = original
        for step, index in enumerate((0, 1) if order == "AB" else (1, 0)):
            app = editors[index]
            result = app.cmd("file.save")
            head, current = published(path)
            assert result["folderRevision"] == head
            assert previous.keys() == current.keys()
            assert {i for i in previous if previous[i] != current[i]} == {ids[index]}
            known_keys[current[ids[index]]] = ids[index]
            expected[index] -= (index + 1) * trial.FRAME_TICKS
            verify_reader(path, f"Reader-{order}-{step}", ids[:2], expected)
            for participant, editor in enumerate(editors):
                status = editor.cmd("project.sharedStatus")
                assert status["folderRevision"] == head
                assert status["residentSequences"] == [ids[participant]]
                assert read_set(editor, known_keys) == {ids[participant]}
                dirty = editor.cmd("project.binStatus")["dirtyBins"]
                assert durations(editor, [ids[participant]]) == [baseline[participant] - (participant + 1) * trial.FRAME_TICKS]
                assert dirty == ([bin_["id"]] if step == 0 and participant != index else [])
            previous = current
    # Use Alice's confirmed journal from before either Save. No original
    # project path is available and both real editing processes have exited.
    away = folder.with_suffix(".unavailable")
    folder.rename(away)
    try:
        reader = trial.App("Recover" + order, saved_checkpoint)
        try:
            candidates = reader.cmd("file.recoveryList")
            assert len(candidates) == 1
            reader.cmd("file.recover", id=candidates[0]["id"])
            assert durations(reader, ids[:2]) == [baseline[0] - trial.FRAME_TICKS, baseline[1]]
            rows = reels_bin(reader.cmd("project.inspect")["root"])["children"]
            assert [row["item"] for row in rows if row["duration"] is not None] == ids
        finally:
            reader.end()
    finally:
        away.rename(folder)
    print(f"PASS {order}: both disk reopens, both checkpoints, 12 listed, one reel read per editor, offline recovery", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    args = parser.parse_args()
    if not __debug__ or not Path("/usr/bin/sandbox-exec").exists():
        parser.error("run on macOS with assertions enabled")
    trial.binary_dir = Path(os.environ.get("CARGO_TARGET_DIR", trial.REPO / "target")).resolve() / "debug"
    os.environ["RUST_LOG"] = "warn,filmcraft_format::record_reads=trace"
    source = args.fixture.resolve()
    project = json.loads(source.read_text())["project"]
    with tempfile.TemporaryDirectory(prefix="filmcraft-reels-") as temp:
        trial.root = Path(temp).resolve()
        for order in ("AB", "BA"):
            verify_order(source, project, order)
