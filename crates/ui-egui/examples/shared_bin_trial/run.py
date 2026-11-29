"""Exercise shared bin editing with native FilmCraft processes on one Mac."""

import contextlib
import copy
import fcntl
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

REPO = Path(__file__).resolve().parents[4]
FRAME_TICKS = 254016000000 * 1001 // 24000
CUTS = 1


def make_project():
    # Start with FilmCraft's generated-media migration fixture and use the
    # real converter to normalize its records before building the two reels.
    helper = binary_dir / "examples/project_folder"
    legacy = REPO / "crates/format/tests/fixtures/v1-edit.fcproj"
    seed_folder = root / "seed"
    seed_file = root / "seed.fcproj"
    subprocess.run([helper, "pack", legacy, seed_folder], check=True)
    subprocess.run([helper, "checkout", seed_folder, seed_file], check=True)
    doc = json.loads(seed_file.read_text())
    project = doc["project"]
    project["name"] = "Shared bin trial"
    project["next_id"] = 2000
    project["settings"]["title_safe"] = [20, 20]
    items = project["items"]
    media = items["5"]
    media["kind"]["Media"]["info"]["video"].update(width=128, height=72)
    template = items.pop("21")
    bins = []
    for sequence_id, bin_id, name in [(23, CUTS, "Cuts"), (24, 80, "Selects")]:
        item = copy.deepcopy(template)
        item.update(id=sequence_id, name=name + " sequence")
        sequence = item["kind"]["Sequence"]
        sequence["markers"] = []
        sequence["settings"].update(width=128, height=72)
        for index, key in enumerate(("video_tracks", "audio_tracks")):
            track = sequence[key][0]
            track["id"] = sequence_id * 20 + index * 10
            track["items"][0].update(
                id=track["id"] + 5,
                item=5,
                source_in=0,
                duration=36 * FRAME_TICKS,
                effects=[],
            )
        items[str(sequence_id)] = item
        bins.append(
            {"Bin": {"id": bin_id, "name": name, "children": [{"Item": sequence_id}]}}
        )
    project["root"]["children"] = bins
    cuts_items = bins[0]["Bin"]["children"]
    cuts_items.append({"Item": 5})
    for i in range(101, 107):
        item = copy.deepcopy(media)
        item.update(id=i, name=f"Shot {i - 100}")
        items[str(i)] = item
        cuts_items.append({"Item": i})
    standard.write_text(json.dumps(doc))
    return project


class App:
    def __init__(self, name, data=None, launch_prefix=(), project=None):
        self.token = secrets.token_hex(32)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]
        self.data = data or root / (name + "-data")
        self.data.mkdir(exist_ok=True)
        self.log = open(root / (name + ".log"), "w")
        self.proc = subprocess.Popen(
            [
                *launch_prefix,
                binary_dir / "filmcraft",
                str(project) if project is not None else "--empty",
                "--no-recover",
                "--data-dir",
                self.data,
                "--control-input-only",
                "--control",
                str(self.port),
            ],
            env={
                **os.environ,
                "FILMCRAFT_CONTROL_TOKEN": self.token,
                # Keep the startup update offer from covering the trial dialogs.
                # Only the updater in this disposable process sees this version.
                "FILMCRAFT_PRETEND_VERSION": "9999.0.0",
            },
            stdout=self.log,
            stderr=self.log,
        )
        try:
            self.wait_until_ready(name)
        except BaseException:
            self.end()
            raise

    def wait_until_ready(self, name):
        for _ in range(300):
            if self.proc.poll() is not None:
                raise RuntimeError("desktop exited " + name)
            try:
                self.cmd("state.inspect")
                break
            except (ConnectionRefusedError, ConnectionResetError):
                time.sleep(0.1)
            except ValueError as e:
                if "starting" not in str(e):
                    raise
                time.sleep(0.1)
        else:
            raise RuntimeError("desktop startup timeout")

    def req(self, method, params):
        with socket.create_connection(("127.0.0.1", self.port), 3) as sock:
            sock.settimeout(65)
            sock.sendall(
                json.dumps(
                    dict(id=1, method=method, params=params, token=self.token)
                ).encode()
                + b"\n"
            )
            r = json.loads(sock.makefile("rb").readline())
            if not r.get("ok"):
                raise ValueError(r.get("error"))
            return r["result"]

    def cmd(self, c, **p):
        return self.req("engine.execute", dict(command=c, params=p))

    def end(self):
        if self.proc.poll() is None:
            self.proc.terminate()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        finally:
            self.log.close()


def fails(fn, reason=None):
    try:
        fn()
    except ValueError as e:
        assert not reason or reason in str(e), str(e)
        return str(e)
    raise AssertionError("operation should have been rejected")


def snapshot(folder):
    dest = root / ("cold-" + secrets.token_hex(4) + ".fcproj")
    subprocess.run(
        [binary_dir / "examples/project_folder", "checkout", folder, dest],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    return json.loads(dest.read_text())["project"]


def name_and_note(proj):
    i = proj["items"]["101"]
    return i["name"], i["metadata"].get("Description")


@contextlib.contextmanager
def pair(case):
    folder = root / case
    subprocess.run(
        [binary_dir / "examples/project_folder", "pack", standard, folder], check=True
    )
    a = App("A" + case)
    try:
        b = App("B" + case)
        try:
            for app, name in [(a, "Alice"), (b, "Bob")]:
                app.cmd("file.open", path=str(folder / "project.fcmod"))
                app.cmd("project.joinShared", name=name)
            yield folder, a, b
        finally:
            b.end()
    finally:
        a.end()


def trim(app, i):
    app.cmd("project.select", items=[i])
    app.cmd("sequence.open", item=i)
    clip = fixture_project["items"][str(i)]["kind"]["Sequence"]["video_tracks"][0][
        "items"
    ][0]
    app.cmd("timeline.trim", clip=clip["id"], edge="out", deltaFrames=-1, linked=False)


def length(proj, i):
    return proj["items"][str(i)]["kind"]["Sequence"]["video_tracks"][0]["items"][0][
        "duration"
    ]


def verify():
    for order in ["ab", "ba", "saved", "mine"]:
        with pair(order) as (folder, a, b):
            base = snapshot(folder)
            trim(a, 23)
            trim(b, 24)
            a.cmd("file.projectSettings.general", titleSafe=[12, 20])
            if order in ("saved", "mine"):
                b.cmd("file.projectSettings.general", titleSafe=[16, 20])
            if order == "ba":
                b.cmd("file.save")
                a.cmd("file.save")
            else:
                a.cmd("file.save")
                if order == "ab":
                    b.cmd("file.save")
                else:
                    fails(lambda: b.cmd("file.save"), "margin")
                    cold = snapshot(folder)
                    assert length(cold, 24) == length(base, 24)
                    conflict = b.cmd("project.sharedStatus")["conflict"]
                    assert conflict["saved"] == [12, 20] and conflict["proposed"] == [
                        16,
                        20,
                    ]
                    for _ in range(60):
                        elems = b.req("ui.elements", dict(prefix="shared.margin."))
                        if "shared.margin." + order in json.dumps(elems):
                            break
                        time.sleep(0.1)
                    else:
                        raise AssertionError(("margin dialog missing", elems))
                    b.req("ui.click", dict(id="shared.margin." + order))
                    for _ in range(60):
                        if length(snapshot(folder), 24) != length(base, 24):
                            break
                        time.sleep(0.1)
                    else:
                        raise AssertionError("margin dialog did not commit")

            cold = snapshot(folder)
            for i in (23, 24):
                assert length(cold, i) == length(base, i) - FRAME_TICKS, (
                    length(cold, i),
                    length(base, i),
                )
            assert cold["settings"]["title_safe"] == [16 if order == "mine" else 12, 20]
            reader = App("Cold" + order)
            try:
                reader.cmd("file.open", path=str(folder / "project.fcmod"))
                for i in (23, 24):
                    visible = reader.cmd("sequence.inspect", item=i)["video"][0][
                        "items"
                    ][0]
                    assert visible["duration"] == length(cold, i), visible
                result = reader.cmd("file.projectSettings.general")
                assert result["titleSafe"] == cold["settings"]["title_safe"], result
            finally:
                reader.end()
            description = {
                "ab": "Alice saves first",
                "ba": "Bob saves first",
                "saved": "Bob chooses Alice’s saved margin",
                "mine": "Bob chooses his proposed margin",
            }[order]
            print("PASS", description, flush=True)
    for case in [
        "handoff-save",
        "handoff-discard",
        "disconnect-save",
        "disconnect-discard",
    ]:
        with pair(case) as (folder, a, b):
            a.cmd("project.select", items=[103])
            b.cmd("project.select", items=[106])
            fails(lambda: b.cmd("project.select", items=list(range(101, 106))), "Alice")
            assert b.cmd("state.inspect")["project_selection"] == [106]
            fails(lambda: b.cmd("clip.rename", item=103, name="Invalid"), "select")
            free = [101, 102, 104, 105]
            b.cmd("project.select", items=free)
            b.cmd("edit.label", items=free, label="Mango")
            b.cmd("file.save")
            cold = snapshot(folder)
            assert all(cold["items"][str(i)]["label"] == "Mango" for i in free)
            assert (
                cold["items"]["103"]["label"]
                == fixture_project["items"]["103"]["label"]
            )
            a.cmd("project.select", items=[])
            b.cmd("project.select", items=list(range(101, 106)))
            b.cmd("project.select", items=[])
            a.cmd("project.select", items=[101])
            a.cmd("clip.rename", item=101, name="Alice rename")
            assert any(
                x["drafts"].get("101", {}).get("name") == "Alice rename"
                for x in b.cmd("project.sharedStatus")["peers"].values()
            )
            assert b.cmd("metadata.get", item=101)["name"] == "Alice rename"
            if case.startswith("disconnect"):
                checkpoint = a.cmd("file.autoSaveNow")
                assert checkpoint["path"], checkpoint
                # Take the shared volume path away from Alice, trigger real I/O failure,
                # then bring storage back for Bob while Alice remains disconnected.
                away = folder.with_suffix(".away")
                folder.rename(away)
                try:
                    fails(lambda: a.cmd("project.sharedStatus"))
                finally:
                    away.rename(folder)
                fails(
                    lambda: a.cmd("clip.rename", item=101, name="offline"),
                    "disconnected",
                )
            else:
                a.cmd("project.select", items=[])
            b.cmd("project.select", items=[101])
            b.cmd("metadata.set", item=101, field="Description", value="Bob note")
            b.cmd("file.save")
            assert name_and_note(snapshot(folder)) == ("Shot 1", "Bob note")
            if case.startswith("disconnect"):
                a.cmd("project.reconnectShared")
                fails(lambda: a.cmd("file.save"), "select")
                fails(lambda: a.cmd("project.select", items=[101]), "Bob")
            for app in (a, b):
                for _ in range(50):
                    m = app.cmd("metadata.get", item=101)
                    if (m["name"], m["metadata"].get("Description")) == (
                        "Alice rename",
                        "Bob note",
                    ):
                        break
                    time.sleep(0.1)
                else:
                    raise AssertionError(("live handoff did not converge", m))
            b.cmd("project.select", items=[])
            a.cmd("project.select", items=[101])
            if case.endswith("discard"):
                a.cmd("project.discardBin", bin=CUTS)
            else:
                a.cmd("file.save")
            assert name_and_note(snapshot(folder)) == (
                "Shot 1" if case.endswith("discard") else "Alice rename",
                "Bob note",
            )
            reader = App("Cold" + case)
            try:
                reader.cmd("file.open", path=str(folder / "project.fcmod"))
                m = reader.cmd("metadata.get", item=101)
                assert (m["name"], m["metadata"]["Description"]) == name_and_note(
                    snapshot(folder)
                )
            finally:
                reader.end()
            print("PASS two native editors:", case, flush=True)


def click_when_visible(app, widget):
    for _ in range(80):
        if widget in json.dumps(app.req("ui.elements", dict(prefix=widget))):
            app.req("ui.click", dict(id=widget))
            return
        time.sleep(0.1)
    raise AssertionError(("missing dialog control", widget))


def confirm_checkpoint(app):
    assert app.cmd("file.autoSaveNow")["path"]
    for _ in range(240):
        status = app.cmd("file.autoSaveStatus")
        manifest = Path(status["sessionDir"]) / "session.json"
        journals = status["status"].get("journalsWritten", status["status"].get("journals_written", 0))
        if journals and manifest.exists() and json.loads(manifest.read_text()).get("checkpoint"):
            return
        time.sleep(0.125)
    raise AssertionError(("recovery checkpoint did not complete", status))


def verify_rename_choices():
    for choice in ["saved", "mine", "identical"]:
        with pair("rename-" + choice) as (folder, alice, bob):
            proposed = "Opening wide"
            saved = proposed if choice == "identical" else "Street wide"
            alice.cmd("project.select", items=[101])
            alice.cmd("clip.rename", item=101, name=proposed)
            if choice == "mine":
                alice.cmd("file.projectSettings.general", titleSafe=[16, 20])
            confirm_checkpoint(alice)
            assert alice.cmd("project.inspect")["dirty"]
            alice.cmd("project.disconnectShared")
            bob.cmd("project.select", items=[101])
            bob.cmd("clip.rename", item=101, name=saved)
            bob.cmd("metadata.set", item=101, field="Description", value="Bob note")
            if choice == "mine":
                bob.cmd("file.projectSettings.general", titleSafe=[12, 20])
            bob.cmd("file.save")
            alice.cmd("project.reconnectShared")
            assert alice.cmd("project.sharedStatus")["conflict"] is None
            trim(alice, 24)
            cold = snapshot(folder)
            assert name_and_note(cold) == (saved, "Bob note")
            reader = App("BeforeRename" + choice)
            try:
                reader.cmd("file.open", path=str(folder / "project.fcmod"))
                before = reader.cmd("metadata.get", item=101)
                assert (before["name"], before["metadata"]["Description"]) == (saved, "Bob note")
            finally:
                reader.end()
            original_length = length(cold, 24)
            if choice == "identical":
                alice.cmd("file.save")
            else:
                fails(lambda: alice.cmd("file.save"))
                review = alice.cmd("project.sharedStatus")["conflict"]
                assert review["names"]["101"] == {"saved": saved, "proposed": proposed}
                if choice == "mine":
                    alice.req("ui.key", dict(key="Escape"))
                else:
                    click_when_visible(alice, "shared.save.dismiss")
                for _ in range(50):
                    if alice.cmd("project.sharedStatus")["conflict"] is None:
                        break
                    time.sleep(0.1)
                else:
                    raise AssertionError("dismissal did not close Save review")
                assert alice.cmd("project.inspect")["dirty"]
                assert length(snapshot(folder), 24) == original_length
                fails(lambda: alice.cmd("file.save"))
                if choice == "mine":
                    params = dict(revision=review["revision"], names={"101": "mine"}, margin="mine")
                    fails(lambda: alice.cmd("file.save", **params), "select")
                    bob.cmd("clip.rename", item=101, name="Street reverse")
                    bob.cmd("file.save")
                    fails(lambda: alice.cmd("file.save", **params), "review")
                    review = alice.cmd("project.sharedStatus")["conflict"]
                    assert review["names"]["101"]["saved"] == "Street reverse"
                    assert length(snapshot(folder), 24) == original_length
                    bob.cmd("project.deselectAll")
                    alice.cmd("project.select", items=[101])
                click_when_visible(alice, "shared.name.101." + choice)
                if choice == "mine":
                    assert length(snapshot(folder), 24) == original_length
                    click_when_visible(alice, "shared.margin.mine")
            for _ in range(60):
                if length(snapshot(folder), 24) == original_length - FRAME_TICKS:
                    break
                time.sleep(0.1)
            else:
                raise AssertionError("rename decision did not publish the unrelated trim")
            reader = App("ColdRename" + choice)
            try:
                reader.cmd("file.open", path=str(folder / "project.fcmod"))
                item = reader.cmd("metadata.get", item=101)
                assert item["name"] == (saved if choice == "saved" else proposed)
                assert item["metadata"]["Description"] == "Bob note"
                if choice == "mine":
                    assert reader.cmd("file.projectSettings.general")["titleSafe"] == [16, 20]
                assert reader.cmd("sequence.inspect", item=24)["video"][0]["items"][0]["duration"] == original_length - FRAME_TICKS
            finally:
                reader.end()
            print("PASS two native editors: competing rename", choice, flush=True)


def bin_is_open(app, bin_id):
    panel = app.req("ui.inspect", {})["ui"]["project_panel"]
    return any(tab["bin"] == bin_id for tab in panel["tabs"])


def wait_closed(app):
    for _ in range(60):
        if not bin_is_open(app, CUTS):
            return
        time.sleep(0.1)
    raise AssertionError("Cuts remained open")


@contextlib.contextmanager
def fresh_reader(folder):
    reader = App("ColdClose" + secrets.token_hex(4))
    try:
        reader.cmd("file.open", path=str(folder / "project.fcmod"))
        yield reader
    finally:
        reader.end()


def verify_close():
    for decision, mode in [("clean", "tab"), ("save", "tab"), ("discard", "window")]:
        with pair("close-" + decision) as (folder, alice, bob):
            view = alice.cmd("projectPanel.openBin", bin=CUTS, how=mode)
            bob.cmd("projectPanel.openBin", bin=CUTS, how=mode)
            for app in (alice, bob):
                app.cmd("sequence.open", item=23)
            alice.cmd("project.select", items=[23, 24])
            bob.cmd("project.select", items=[102])
            bob.cmd("metadata.set", item=102, field="Description", value="Bob draft")
            if decision != "clean":
                alice.cmd("clip.rename", item=23, name="Alice cut")
            if mode == "tab":
                click_when_visible(alice, f"project.tab.{view['tab']}.close")
            else:
                window = alice.req("ui.elements", {"prefix": f"projectBin.{view['tab']}.window"})[0]
                x, y, width, _ = window["rect"]
                # Click the title bar's close button above the bin contents.
                alice.req("ui.click", {"x": x + width - 10, "y": y - 17})
            if decision != "clean":
                click_when_visible(alice, "project.closeBin." + decision)
            wait_closed(alice)
            assert 23 not in alice.cmd("state.inspect")["open_sequences"]
            assert bin_is_open(bob, CUTS) and bob.cmd("project.inspect")["activeSequence"] == 23
            peers = bob.cmd("project.sharedStatus")["peers"].values()
            assert {p["name"]: p["selected"] for p in peers} == {"Alice": [24], "Bob": [102]}
            bob.cmd("project.select", items=[23, 102])
            assert bob.cmd("project.binStatus")["dirtyBins"] == [CUTS]
            expected = "Alice cut" if decision == "save" else "Cuts sequence"
            assert bob.cmd("metadata.get", item=23)["name"] == expected
            with fresh_reader(folder) as reader:
                assert reader.cmd("metadata.get", item=23)["name"] == expected
                assert not reader.cmd("metadata.get", item=102)["metadata"].get("Description")
            alice.cmd("projectPanel.openBin", bin=CUTS, how=mode)
            assert alice.cmd("metadata.get", item=23)["name"] == expected
            bob.cmd("file.save")
            with fresh_reader(folder) as reader:
                assert reader.cmd("metadata.get", item=102)["metadata"]["Description"] == "Bob draft"
            print("PASS native shared bin close:", decision, mode, flush=True)


def verify_close_review():
    for choice, newer in [("mine", "note"), ("saved", "name")]:
        with pair("close-review-" + newer) as (folder, alice, bob):
            view = alice.cmd("projectPanel.openBin", bin=CUTS, how="tab")
            alice.cmd("project.select", items=[23])
            alice.cmd("clip.rename", item=23, name="Alice cut")
            alice.cmd("project.disconnectShared")
            bob.cmd("project.select", items=[23])
            bob.cmd("clip.rename", item=23, name="Bob cut")
            bob.cmd("file.save")
            alice.cmd("project.reconnectShared")
            trim(alice, 24)
            alice.cmd("file.projectSettings.general", titleSafe=[16, 20])
            if choice == "mine":
                bob.cmd("project.select", items=[102])
                alice.cmd("project.select", items=[23, 101])
            else:
                alice.cmd("project.select", items=[101])
            alice.cmd("metadata.set", item=101, field="Description", value="Alice in Cuts")
            click_when_visible(alice, f"project.tab.{view['tab']}.close")
            click_when_visible(alice, "project.closeBin.save")
            def reviewed_name():
                review = alice.cmd("project.sharedStatus")["conflict"]
                assert review["bin"] == CUTS and set(review["names"]) == {"23"}
                return review["names"]["23"]["saved"]
            assert reviewed_name() == "Bob cut"
            if newer == "name":
                bob.cmd("clip.rename", item=23, name="Bob final")
            else:
                bob.cmd("metadata.set", item=102, field="Description", value="Bob final note")
            bob.cmd("file.save")
            if newer == "note":
                with (folder / ".writer.lock").open("r+b") as writer:
                    fcntl.flock(writer, fcntl.LOCK_EX)
                    click_when_visible(alice, "shared.name.23.mine")
                    for _ in range(60):
                        if alice.req("ui.elements", {"prefix": "shared.save.retry"}):
                            break
                        time.sleep(0.1)
                    else:
                        raise AssertionError("failed Save did not offer a retry")
                    assert bin_is_open(alice, CUTS)
                    peers = alice.cmd("project.sharedStatus")["peers"].values()
                    assert 23 in next(p["selected"] for p in peers if p["name"] == "Alice")
                    disk = snapshot(folder)["items"]
                    assert disk["23"]["name"] == "Bob cut"
                    assert disk["101"].get("metadata", {}).get("Description") is None
                    assert alice.cmd("metadata.get", item=23)["name"] == "Alice cut"
                click_when_visible(alice, "shared.save.retry")
            else:
                click_when_visible(alice, "shared.name.23." + choice)
            if newer == "name":
                assert reviewed_name() == "Bob final" and bin_is_open(alice, CUTS)
                with fresh_reader(folder) as reader:
                    assert reader.cmd("metadata.get", item=23)["name"] == "Bob final"
                    assert not reader.cmd("metadata.get", item=101)["metadata"].get("Description")
                click_when_visible(alice, "shared.name.23.saved")
            wait_closed(alice)
            status = alice.cmd("project.binStatus")
            assert status["dirtyBins"] == [80] and status["projectSettingsDirty"]
            assert alice.cmd("file.projectSettings.general")["titleSafe"] == [16, 20]
            assert alice.cmd("sequence.inspect", item=24)["video"][0]["items"][0]["duration"] == length(fixture_project, 24) - FRAME_TICKS
            with fresh_reader(folder) as reader:
                assert reader.cmd("metadata.get", item=23)["name"] == ("Alice cut" if choice == "mine" else "Bob final")
                assert reader.cmd("metadata.get", item=101)["metadata"]["Description"] == "Alice in Cuts"
                if newer == "note":
                    assert reader.cmd("metadata.get", item=102)["metadata"]["Description"] == "Bob final note"
                assert reader.cmd("file.projectSettings.general")["titleSafe"] == [20, 20]
                assert reader.cmd("sequence.inspect", item=24)["video"][0]["items"][0]["duration"] == length(fixture_project, 24)
            print("PASS native shared close review:", choice, "after newer", newer, flush=True)


def interrupt():
    with pair("interrupted") as (folder, a, b):
        a.cmd("file.save")
        a.cmd("project.select", items=[101])
        a.cmd("clip.rename", item=101, name="Recovered rename")
        assert a.cmd("file.autoSaveNow")["path"]
        # Select a PID only after the trial's writer is seen holding the OS publication lock.
        a.cmd("file.projectSettings.general", titleSafe=[12, 20])
        confirm_checkpoint(a)
        a_data = a.data
        fd = os.open(folder / ".writer.lock", os.O_RDONLY)

        def save():
            try:
                a.cmd("file.save")
            except (OSError, ValueError):
                # Killing the writer closes its control connection before it replies.
                pass

        thread = threading.Thread(target=save)
        thread.start()
        stopped = False
        try:
            deadline = time.monotonic() + 10
            while thread.is_alive() and time.monotonic() < deadline:
                try:
                    # Shared probe can coexist with readers but not a writer.
                    fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
                    fcntl.flock(fd, fcntl.LOCK_UN)
                except BlockingIOError:
                    os.kill(a.proc.pid, signal.SIGSTOP)
                    time.sleep(0.005)
                    try:
                        fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
                        fcntl.flock(fd, fcntl.LOCK_UN)
                    except BlockingIOError:
                        stopped = True
                        break
                    os.kill(a.proc.pid, signal.SIGCONT)
                time.sleep(0.00015)
            assert stopped, "could not confirm writer stopped in publication"
            a.proc.kill()
            a.proc.wait(8)
        finally:
            if a.proc.poll() is None:
                os.kill(a.proc.pid, signal.SIGCONT)
            os.close(fd)
            thread.join(8)
        head = snapshot(folder)
        observed = (head["items"]["101"]["name"], head["settings"]["title_safe"])
        assert observed in [
            ("Shot 1", fixture_project["settings"]["title_safe"]),
            ("Recovered rename", [12, 20]),
        ], observed
        b.cmd("project.select", items=[101])
        b.cmd(
            "metadata.set",
            item=101,
            field="Description",
            value="Bob after interruption",
        )
        b.cmd("file.save")
        assert name_and_note(snapshot(folder)) == (
            observed[0],
            "Bob after interruption",
        )
        away = folder.with_suffix(".unavailable")
        folder.rename(away)
        try:
            fresh = App("Recover", a_data)
            try:
                candidates = fresh.cmd("file.recoveryList")
                assert candidates, candidates
                fresh.cmd("file.recover", id=candidates[0]["id"])
                m = fresh.cmd("metadata.get", item=101)
                assert m["name"] == "Recovered rename", m
                assert name_and_note(snapshot(away))[1] == "Bob after interruption"
            finally:
                fresh.end()
        finally:
            away.rename(folder)
        print(
            "PASS confirmed termination during Save; complete revision",
            observed,
            "; checkpoint reopened without original path; Bob retained his save",
            flush=True,
        )


if __name__ == "__main__":
    if sys.platform != "darwin" or not __debug__:
        sys.exit("Run with python3 on macOS with assertions enabled.")
    binary_dir = (
        Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")).resolve() / "debug"
    )
    for executable in [
        binary_dir / "filmcraft",
        binary_dir / "examples/project_folder",
    ]:
        if not os.access(executable, os.X_OK):
            sys.exit(
                f"Build the trial binaries first. Missing executable: {executable}"
            )
    root = Path(tempfile.mkdtemp(prefix="filmcraft-shared-bin-")).resolve()
    print(f"Trial files: {root}", flush=True)
    standard = root / "Source.fcproj"
    fixture_project = make_project()
    verify()
    interrupt()
    print("All nine shared-bin cases passed.", flush=True)
    verify_rename_choices()
    print("All three rename cases passed.", flush=True)
    verify_close()
    verify_close_review()
    shutil.rmtree(root)
    print("All five shared bin close cases passed.", flush=True)
