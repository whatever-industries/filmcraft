"""Run the bin-access handoff through two independent desktop editors."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import tempfile
from threading import Barrier

import run as trial
from reel_handoff import due

BIN = trial.CUTS


def open_bin(app, access):
    return app.cmd("projectPanel.openBin", bin=BIN, how="tab", access=access)["tab"]


def access(app, mode):
    return app.cmd("project.setBinAccess", bin=BIN, access=mode)


def peers(app):
    return {peer["name"]: peer for peer in app.cmd("project.sharedStatus")["peers"].values()}


def verify():
    with trial.pair("access") as (folder, alice, bob):
        tab = open_bin(alice, "readOnly")
        bob_tab = open_bin(bob, "readOnly")
        alice.cmd("sequence.open", item=23)
        alice.cmd("project.select", items=[23, 101])
        assert all(not peer["selected"] for peer in peers(bob).values())
        trial.fails(lambda: alice.cmd("clip.rename", item=23, name="Read-only edit"))
        baseline = (folder / "project.fcmod").read_bytes()
        trial.click_when_visible(bob, f"projectBin.{bob_tab}.access")
        trial.click_when_visible(bob, f"projectBin.{bob_tab}.access.shared")
        bob.cmd("project.select", items=[101])
        bob.cmd("metadata.set", item=101, field="Description", value="Bob's note")
        trial.fails(lambda: access(alice, "exclusive"), "Bob")
        assert peers(bob)["Bob"]["selected"] == [101]
        bob.cmd("project.deselectAll")
        trial.fails(lambda: access(alice, "exclusive"), "Bob")
        trial.fails(lambda: access(bob, "readOnly"))
        assert bob.cmd("project.binStatus")["dirtyBins"] == [BIN]
        assert (folder / "project.fcmod").read_bytes() == baseline
        bob.cmd("file.save")
        trial.click_when_visible(alice, "project.tab.project")
        due(lambda: "Bob" in str(alice.req("ui.elements", {"prefix": f"project.bin.{BIN}.access"})),
            "showing the writer beside the bin in the project list")
        assert open_bin(alice, "readOnly") == tab
        trial.fails(lambda: access(alice, "exclusive"), "Bob")
        access(bob, "readOnly")
        trial.click_when_visible(alice, f"projectBin.{tab}.access")
        trial.click_when_visible(alice, f"projectBin.{tab}.access.exclusive")
        lock = f"project.tab.{bob_tab}.lock"
        due(lambda: any("Alice" in e["label"] for e in bob.req("ui.elements", {"prefix": lock})),
            "showing Alice's exclusive lock on Bob's tab")
        assert not alice.req("ui.elements", {"prefix": f"project.tab.{tab}.lock"})
        alice.cmd("clip.rename", item=23, name="Exclusive cut")
        bob.cmd("sequence.open", item=23)
        bob.cmd("project.select", items=[23, 101])
        bob.cmd("playhead.set", frame=0)
        bob.req("ui.playback", {"action": "play", "speed": 1})
        due(lambda: bob.req("perf.stats", {})["monitor"]["playheadFrame"] > 0, "read-only playback")
        bob.req("ui.playback", {"action": "stop"})
        assert peers(alice)["Bob"]["selected"] == []
        trial.fails(lambda: access(bob, "shared"), "Alice")
        trial.click_when_visible(alice, f"project.tab.{tab}.close")
        trial.click_when_visible(alice, "project.closeBin.discard")
        trial.wait_closed(alice)
        due(lambda: not bob.req("ui.elements", {"prefix": lock}), "clearing Bob's tab lock after Alice closes")
        assert str(BIN) not in peers(bob)["Alice"]["bins"]
        with trial.fresh_reader(folder) as reader:
            assert reader.cmd("metadata.get", item=23)["name"] == "Cuts sequence"
            assert trial.name_and_note(trial.snapshot(folder))[1] == "Bob's note"
        gate = Barrier(2)

        def acquire(app):
            gate.wait()
            try:
                access(app, "exclusive")
            except ValueError as error:
                assert "exclusive access" in str(error), error
                return False
            return True

        with ThreadPoolExecutor(2) as pool:
            assert sorted(pool.map(acquire, (alice, bob))) == [False, True]
        assert sum(peer["bins"].get(str(BIN)) == "exclusive" for peer in peers(bob).values()) == 1


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled")
    trial.binary_dir = Path(os.environ.get("CARGO_TARGET_DIR", trial.REPO / "target")).resolve() / "debug"
    with tempfile.TemporaryDirectory(prefix="filmcraft-bin-access-") as directory:
        trial.root = Path(directory).resolve()
        trial.standard = trial.root / "Source.fcproj"
        trial.fixture_project = trial.make_project()
        verify()
    print("PASS read-only browsing, shared draft protection, close and simultaneous Exclusive requests")
