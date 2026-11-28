# Try shared bin editing on one Mac

This trial opens two native FilmCraft editors on the same disposable modular project. Alice and Bob select bin items, see each other’s pending changes, and save independently. A fresh editor checks what was actually written. Allow FilmCraft windows to open during the run.

## Run the trial

Use a Mac with a logged-in desktop session, Git, Python 3, Xcode Command Line Tools, and a current stable Rust toolchain. The first build needs access to the dependencies in Cargo.lock. The runner uses Python’s standard library and FilmCraft’s generated media.

From a new directory, run:

```sh
git clone --branch modular-projects --single-branch https://github.com/whatever-industries/filmcraft.git
cd filmcraft
git rev-parse HEAD
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked -p filmcraft
cargo build --locked -p filmcraft-format --example project_folder
python3 crates/ui-egui/examples/shared_bin_trial/run.py
```

For an exact replay of a result posted on #1049, check out the commit linked in that result before building. The runner creates two bins, Cuts and Selects, with a 36-frame sequence in each. It prints the temporary project directory at startup, removes it on success, and leaves it available for diagnosis on failure. The last case deliberately terminates one of the editors the runner launched.

## What passes

| Cases | What the reader should see |
| --- | --- |
| 1–2. Save in either order | Alice and Bob each trim one frame in a different bin. A fresh editor sees both 35-frame cuts and the saved project setting. |
| 3–4. Choose a margin | Bob sees Alice’s saved 12% and his proposed 16%. His trim stays off disk until he chooses. The chosen margin and trim then reopen together. |
| 5–6. Save or discard after handing off an item | An overlapping selection identifies Alice as the holder and preserves Bob’s previous selection. After Alice releases the item, Bob can save his note while her rename stays Unsaved. Alice can then save or discard her rename. |
| 7–8. Save or discard after reconnecting | When the project path becomes unavailable, Alice keeps her draft and shared edits pause. After reconnecting, she can reclaim the item when Bob releases it. His saved note survives either choice. |
| 9. Recover after an interrupted Save | The runner stops the writer while it holds the publication lock and kills that process. The shared project opens at one complete revision. Bob can save. Alice recovers her checkpoint with the original project path unavailable. |

A successful run prints nine PASS lines and exits with “All nine shared-bin cases passed.”

## Trial scope

Both writers opt in through **File → Join Shared Bin Trial**. The first selection of a clip or sequence in a bin holds that item until it is released. The trial covers names, labels, metadata, and trimming a selected sequence. Joining currently loads the modular document into memory. Two computers sharing a network volume still need separate testing for locking and connection loss.
