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

For an exact replay of a result posted on #1049, check out the commit linked in that result before building. The runner creates two bins, Cuts and Selects, with a 36-frame sequence in each. It prints the temporary project directory at startup, removes it on success, and leaves it available for diagnosis on failure. The interrupted-Save case deliberately terminates one of the editors the runner launched.

## Bin access in a shared session

Open a bin read-only to browse, select and play without reserving it. A bin with only readers shows **Unlocked**. **Shared** reserves write access for each editor who opens it that way. Within a shared bin, first selection reserves the item, and deselecting releases that item. The editor keeps shared access to the bin until closing it or choosing read-only.

**Exclusive** reserves the whole bin for one writer. Other editors can open it read-only. An Exclusive request identifies any existing writer and leaves their access, selection and draft intact. Save keeps the writer’s access. Closing releases it after Save or Discard succeeds. Switching to read-only with outstanding edits requires a Save or Discard first.

A disconnect releases write access once the storage server releases the session lock. A returning editor must reacquire access and select their edited items again to save a recovered draft. If another editor saved a different trim to the same reel, the draft stays available for offline recovery and the editor can explicitly discard it to reopen the saved cut. All writers must use the updated build. Close older shared sessions before opening the project with bin access.

The desktop control command `projectPanel.openBin` accepts `access` values `readOnly`, `shared` and `exclusive`. Use `project.setBinAccess` with the bin ID to change access to an open bin. Run the two-editor access test against the same locally built binaries.

```sh
python3 crates/ui-egui/examples/shared_bin_trial/bin_access.py
```

## What passes

| Cases | What the reader should see |
| --- | --- |
| 1–2. Save in either order | Alice and Bob each trim one frame in a different bin. A fresh editor sees both 35-frame cuts and the saved project setting. |
| 3–4. Choose a margin | Bob sees Alice’s saved 12% and his proposed 16%. His trim stays off disk until he chooses. The chosen margin and trim then reopen together. |
| 5–6. Save or discard after handing off an item | An overlapping selection identifies Alice as the holder and preserves Bob’s previous selection. After Alice releases the item, Bob can save his note while her rename stays Unsaved. Alice can then save or discard her rename. |
| 7–8. Save or discard after reconnecting | When the project path becomes unavailable, Alice keeps her draft and shared edits pause. After reconnecting, she can reclaim the item when Bob releases it. His saved note survives either choice. |
| 9. Recover after an interrupted Save | The runner stops the writer while it holds the publication lock and kills that process. The shared project opens at one complete revision. Bob can save. Alice recovers her checkpoint with the original project path unavailable. |
| 10–12. Competing clip names | Alice reconnects with her rename Unsaved. Save lets her keep Bob’s saved name or reclaim the item and publish hers. A fresh editor sees the chosen name, Bob’s note, and Alice’s trim in another bin. Identical names require no choice. |
| 13–15. Close and reopen Cuts | Alice closes a clean tab, saves a tab, or discards a floating bin. Her sequence closes and Bob can select it. Bob’s unsaved note and Alice’s selection in Selects survive. |
| 16–17. Resolve a name while closing Cuts | An unrelated save preserves Alice’s name choice. A newer name asks her to choose again. A failed write leaves Cuts open for retry. A fresh editor checks the chosen name and the other Cuts edit together, with no changes to Selects or the project setting. |

A successful run reports all nine original cases, three rename cases, and five close cases passing.

### Review a shared Save

**Close without saving** keeps the draft. If another editor saves a newer name while the dialog is open, Save requests a new choice. To use your own name, select the item again after its holder releases it. You can accept the saved name while the other editor still holds the item.

Automation starts with `file.save` and reads the `conflict` field returned by `project.sharedStatus` when review is requested. The `names` object maps stable item IDs to their saved and proposed names. Supply the reported revision and a choice for each item in one `file.save` call, for example `{"revision":"<reported revision>","names":{"101":"saved","102":"mine"}}`. Include `"margin":"saved"` or `"margin":"mine"` when the response also contains a title-safe margin. `project.dismissSharedSave` closes the review and preserves outstanding edits.

### Close a shared bin

Close the tab or floating bin. If you have edits in it, choose **Save** or **Discard**. Save can show the current and proposed names for a sequence. Another editor can save an unrelated note during review. If the saved name changes, the dialog shows the new name before publishing any edits. Closing releases your selections in that bin, and your edits in other bins and project settings keep their current save state.

Headless clients use `project.closeSharedBin` with the bin ID and a `decision` of `clean`, `save`, or `discard`. When review is required, read `project.sharedStatus.conflict` and submit `save` again with that review’s revision and name choices. The native close controls use the same command.

## Trial scope

For a project used by a team every day, choose **File → Enable Shared Editing** once with your edits saved. The project records this setting immediately. Each editor joins when they open the project, including the first person back after everyone quits. Bin access and item claims start fresh. Closing the project releases them. If the session is unavailable, opening the shared project reports the error. To run the native quit-and-reopen check, use `python3 crates/ui-egui/examples/shared_bin_trial/rejoin.py`.

For a temporary session, each writer can still choose **File → Join Shared Bin Trial**. The first selection of a clip or sequence in a bin holds that item until it is released. The trial covers names, labels, metadata, and trimming a selected sequence. Using the regular Open Project command before joining loads the full modular document. The twelve-reel trial below uses the shared bin list. Two computers sharing a network volume still need separate testing for locking and connection loss.

### Trying an SMB share

Open the project through the mounted SMB share on both computers, including the Mac serving the files. A local path on the serving Mac and an SMB mount can grant exclusive locks on the same item independently. The trial checks for directories exported by macOS File Sharing when joining or reconnecting. Configure the share before either editor joins and keep both editors on that route throughout the session.

For a disconnect rehearsal, have Alice rename a selected clip and confirm her local checkpoint while the bin shows Unsaved. Interrupt only Alice’s connection. Once Bob can claim that clip, have him save a note. Reopen in a fresh editor and verify the original name and Bob’s note. Reconnect Alice, release Bob’s selection, and have Alice reclaim the clip and save. A fresh reader should now show Alice’s name and Bob’s note together.

Check offline recovery separately. After confirming a shared-session checkpoint, isolate the share and terminate Alice’s editor. Start a fresh editor with her local recovery data while the project path is unavailable. The recovered copy should contain her rename, show Unsaved, and have no project path. After reconnecting the share, verify the saved project still has its original name.

In the local Mac–Ubuntu VM rehearsal on 2026-11-28, a fresh editor reopened Bob’s saved note and Alice’s later rename together. With the share offline, a fresh guest editor recovered Alice’s checkpoint as an Unsaved copy, and the original kept its saved name. Both editors used mounted SMB paths. Separate physical computers remain to be tested.

### Two editors on the twelve-reel fixture

Use **File → Open Shared Bin List…** to open a newly converted modular project, then **File → Join Shared Bin Trial** in each editor. Open the Reels bin and double-click a different sequence in each window. The bin list uses the names, types and saved order from conversion. Each editor loads its chosen timeline and required sources on demand. Global Save publishes the trim against the current shared revision and preserves the other editor’s work and the saved project view.

With the two trial binaries built as above, run this from the Projects-drive handoff checkout:

```sh
python3 crates/ui-egui/examples/shared_bin_trial/feature_reels.py ../fixtures/feature-24000.fcproj
```

The test uses fresh profiles and a fresh conversion for each Save order. Alice trims one frame from Reel 01 and Bob trims two frames from Reel 02. A separate native editor reopens the project after each Save. The runner checks the changed item digests, traces timeline payload reads and checks each writer’s resident sequence IDs. The runner waits for both background checkpoints while the edits are Unsaved and reopens a copy of Alice’s checkpoint with the original project path unavailable. The missing-listing case also puts every timeline file behind a macOS sandbox read denial.

This trial covers browsing, trimming, receiving a peer’s saved revision and global Save. On a local macOS volume that supports copy-on-write file clones, the shared checkpoint clones unchanged records into the recovery directory and writes the edited reel. Recovery verifies the captured records by digest. On different volumes the first checkpoint streams a complete recovery copy. While the bin stays Unsaved, later streaming checkpoints reuse locally verified records for unchanged reels and read newly saved reel records as needed. A rotating full-project Auto Save also materializes a complete document. Two-computer shared-storage validation remains open.

### Recover a second trim across two drives

Keep the fixture on the Projects drive and use the Mac’s internal drive for recovery. With the desktop app and converter built as above, run:

```sh
python3 crates/ui-egui/examples/shared_bin_trial/cross_drive_recovery.py ../fixtures/feature-24000.fcproj
```

The runner creates a disposable APFS disk image beside the fixture, mounts it for the shared project, and unmounts it before each offline reopen. The Projects drive can stay mounted throughout. Each run starts with a fresh conversion and empty editor profiles.

| Run | Offline recovery | Shared original after remount |
| --- | --- | --- |
| Alice trims Reel 01 twice without saving | Both trims survive. The second checkpoint leaves the other eleven timeline payloads unread. | Reel 01 keeps its original cut. |
| Bob saves Reel 02 between Alice’s trims | Both edits survive. Alice’s worker reads Bob’s changed record once across refresh and the second trim. Her editor keeps only Reel 01 loaded. | Bob’s trim is saved and Reel 01 keeps its original cut. |
| Alice’s editor is killed during publication | The runner waits for a complete checkpoint with Alice’s first trim and Bob’s save. It then holds the publication lock and verifies that Alice’s second trim has reached recovery storage before killing her editor. The fresh reader gets the first trim and Bob’s save. | Bob’s save survives. |

A fresh process checks all twelve recovered timelines against the original and edited cuts. The trace counts project-volume timeline payload reads after the first checkpoint. Metadata checks on the project volume still occur.

All three runs passed locally on the 24,000-placement fixture. After the first checkpoint the solo run read Reel 01 once. In each run with Bob, Alice’s process read Reel 01 twice and Reel 02 once, with zero payload reads for the other ten reels. After the interrupted publication, all twelve timelines reopened offline with Alice’s first trim and Bob’s saved trim.

### Hand the same open reel from Alice to Bob

Bob can leave a clean timeline open and deselect its sequence in the Reels bin. Alice can then select the sequence, trim it, and save. Bob’s open timeline picks up the saved cut on the next shared update, including during playback. Alice keeps editing rights until she releases her selection. Bob can then select the sequence and continue from her saved cut. If a saved revision overlaps an outstanding local edit to the same reel, refresh reports that it needs review and preserves the local draft.

With the two trial binaries built, the 24,000-placement fixture available and ffmpeg on the path, run:

```sh
python3 crates/ui-egui/examples/shared_bin_trial/reel_handoff.py ../fixtures/feature-24000.fcproj
```

The trial uses two fresh native editors on one Mac and changes two source records in a disposable fixture copy to generated red and green mattes. It checks normal-speed playback, then repeats at slow speed so a screenshot can capture the single changed frame. A reference editor renders that frame independently. After handoff, a fresh reader checks the saved placement duration and sequence ID. Each writer’s read trace and resident sequences are checked separately from the reference and final readers.

Both one-Mac runs passed on the 24,000-placement fixture. At normal speed Bob kept playing from his current position through Alice’s Save. At slow speed his Program monitor showed green at frame 431, matching the saved cut where the original had shown red. Bob trimmed one more frame after Alice released the reel. A fresh editor reopened Reel 01 with both trims, and neither writer read the other eleven reel timelines. The physical two-computer shared-storage test remains open.

The handoff trial also covers **Discard on bin close**. Alice saves her one-frame trim and releases Reel 01. Bob trims the same placement by one more frame, closes Reels, and chooses Discard. On one Mac, this closed Bob’s timeline and released his selection. Bob reopened the bin and Reel 01, and a fresh editor opened the saved project. Both showed Alice’s 46-frame placement and matched her saved timeline. The manifest revision stayed unchanged, and Alice and Bob each read only Reel 01. To repeat just this case, append `--discard-only` to the handoff command above.
