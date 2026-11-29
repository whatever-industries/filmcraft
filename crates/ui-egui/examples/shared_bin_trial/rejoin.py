"""Quit two native editors and reopen a persistently shared project in reverse order."""
from contextlib import ExitStack
import os
from pathlib import Path
import tempfile

import run as trial


def quit_editor(app):
    app.req("app.quit", {})
    assert app.proc.wait(timeout=20) == 0


def sharing_setting(app):
    return next(row for row in app.req("ui.menu.list", {}) if row["id"] == "project.enableSharedEditing")


def verify():
    with trial.pair("persistent") as (folder, alice, bob):
        manifest = folder / "project.fcmod"
        assert sharing_setting(alice)["enabled"]
        alice.req("ui.menu.invoke", {"id": "project.enableSharedEditing"})
        enabled = sharing_setting(alice)
        assert enabled["label"] == "Shared Editing Enabled" and not enabled["enabled"]
        alice.cmd("project.select", items=[101])
        alice.cmd("clip.rename", item=101, name="Shared rushes")
        alice.cmd("file.save")
        before = bob.cmd("project.sharedStatus")
        assert before["sharedEditingEnabled"]
        assert any(peer["selected"] for peer in before["peers"].values())
        trial.fails(lambda: bob.cmd("project.leaveShared"), "close the project")
        quit_editor(bob)
        quit_editor(alice)
        with ExitStack() as cleanup:
            bob = trial.App("Bob-reopen", data=bob.data, project=manifest)
            cleanup.callback(bob.end)
            alone = bob.cmd("project.sharedStatus")
            assert [p["name"] for p in alone["peers"].values()] == ["Bob"]
            alice = trial.App("Alice-reopen", data=alice.data, project=manifest)
            cleanup.callback(alice.end)
            for app in (alice, bob):
                status = app.cmd("project.sharedStatus")
                assert status["connected"] and status["sharedEditingEnabled"]
                assert {p["name"] for p in status["peers"].values()} == {"Alice", "Bob"}
                assert set(before["peers"]).isdisjoint(status["peers"])
                assert all(not p["selected"] and not p["bins"] for p in status["peers"].values())
                assert app.cmd("metadata.get", item=101)["name"] == "Shared rushes"
            bob.cmd("project.select", items=[101])
            trial.fails(lambda: alice.cmd("project.select", items=[101]), "Bob")
            bob.cmd("file.closeProject")
            alice.cmd("project.select", items=[101])
            quit_editor(alice)
            quit_editor(bob)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled")
    trial.binary_dir = Path(os.environ.get("CARGO_TARGET_DIR", trial.REPO / "target")).resolve() / "debug"
    with tempfile.TemporaryDirectory(prefix="filmcraft-rejoin-") as directory:
        trial.root = Path(directory)
        trial.standard = trial.root / "Source.fcproj"
        trial.fixture_project = trial.make_project()
        verify()
    print("PASS enable once, save, quit both, reopen Bob then Alice, reacquire claims and release on close")
