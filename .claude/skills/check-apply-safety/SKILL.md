---
name: check-apply-safety
description: Exhaustively checks Deskflip's layout switching (validate, plan, apply and rollback) against its safety promises on every small desk, with display calls made to fail. Use before finishing any change to src/apply.rs, src/plan.rs, src/validate.rs, the Display trait or Snapshot in src/display/mod.rs, or Role, Layout or MonitorConfig in src/config.rs, and when asked whether a layout change can strand a monitor, hide the PC, or report success or a rollback that did not happen.
---

# Check that applying a layout is safe

Deskflip promises that a layout change "never leaves [the user] worse off: either the monitors
end up as the layout describes, or the desktop is put back as it was and every monitor that was
sent away is told to come back" (`src/apply.rs`). A break means a dark monitor, or a desktop on
a screen showing another device. The unit tests check chosen examples. This check runs the real
code on **every** desk of up to three monitors, every layout over them, and every way a display
call can go wrong.

It is a Rust integration test, `tests\apply_exhaustive.rs`. It calls the real `apply_layout`,
and through it the real `validate` and `plan`, against a pretend desk. Nothing touches real
monitors. It needs stable Rust and nothing else.

## Run it

From the repo root:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .claude\skills\check-apply-safety\check.ps1
```

About 10 seconds after a warm build. Exit code 0 means nothing changed since the last
confirmed state. Add `-Stories` for the step-by-step account of each broken promise.

The plain test is `cargo test --test apply_exhaustive`. It fails while any promise is broken,
known or not, so use `check.ps1` to tell known from new.

## Does my change touch it?

```powershell
git diff --stat 480c78772ba8b5e2fa3418a7b377343d63702d92 -- src/apply.rs src/plan.rs src/validate.rs src/display/mod.rs src/config.rs
```

Any output means the covered code has changed since the check was last confirmed against it:
run the check, then follow "After an intended change".

| File | What the check exercises |
|---|---|
| `src/apply.rs` | `apply_layout`, `execute`, `roll_back`, `ApplyError`, `Outcome` |
| `src/plan.rs` | `plan`, `Step`, `Plan`, `PlanError` |
| `src/validate.rs` | `validate`, `layout_is_usable` (monitor and main-display problems, "no way back") |
| `src/display/mod.rs` | the `Display` trait, `Snapshot`, `ConnectedMonitor`, `MonitorId`, `DisplayError` |
| `src/config.rs` | `Config`, `MonitorConfig`, `Layout`, `LayoutMonitor`, `Role`, `Config::layout`, `Config::monitor` |

**Sync commit: `480c78772ba8b5e2fa3418a7b377343d63702d92`.** At that commit the check was
confirmed to describe the code above. Move it forward only after doing what "After an intended
change" says, at the commit you checked.

## What is promised

| Promise | In plain words | Harm if broken |
|---|---|---|
| `NO-UNCONFIRMED-INPUT` | Deskflip only sends a monitor the input its layout names or its own PC input, and only once a person confirmed that PC input. | A monitor is switched somewhere Deskflip cannot bring it back from, and goes dark. |
| `HONEST-REFUSAL` | When Deskflip refuses a layout, it has changed nothing. | The desk is left half changed with nothing to undo it. |
| `SUCCESS-MATCHES-LAYOUT` | When Deskflip says it switched, every connected monitor is as the layout describes and the main display is the one asked for. | Success is reported while a monitor shows the wrong device or the desktop is on the wrong screens. |
| `PLAN-IS-DOABLE` | On hardware that does what it is told, an accepted layout is applied without a rollback. | A layout can never be applied; every attempt flickers and undoes itself. |
| `ROLLBACK-RESTORES` | When Deskflip says it restored the previous setup, the desktop is on the same monitors with the same main display, and every monitor on it not showing this PC was told to come back. | The desktop extends onto a screen showing another device while Deskflip says all is restored. |
| `NEVER-PANICS` | Applying a layout never crashes. | The tray dies mid-change and the monitors stay half switched. |

Each is a `Promise` constant at the top of `tests\apply_exhaustive.rs`, checked in
`broken_promises`.

## What is covered, and what is not

Covered, every combination:

- 1, 2 and 3 monitors. Each is unplugged, off the desktop showing this PC, off the desktop showing the other device, or on the desktop.
- Each monitor's PC input is unknown, guessed (and wrong), or confirmed.
- Each monitor's role in the layout: this PC, another device, off, or not listed.
- Which monitor is the main display, and which one (or none) the layout names as main.
- Whether another layout with a hotkey shows this PC ("a way back").
- Whether extending the desktop moves the main display.
- One display call going wrong, at every position, on up to 3 monitors: 759,810 desks and layouts, 1,979,543 runs.
- Two calls going wrong, at every pair of positions, on up to 2 monitors: 6,834 desks and layouts, 45,915 runs.

A call goes wrong by failing, by failing after having happened, or (for `extend_all` and
`set_active`) by reporting success without doing anything.

Not covered. A pass says nothing about these:

- Four or more monitors, three or more failures, two failures on three monitors.
- The real Windows and DDC/CI code in `src/display/topology.rs` and `src/display/ddc.rs`. The pretend desk stands in for it.
- A monitor that acknowledges an input switch and ignores it, or a `restore` that reports success and restores nothing. Deskflip cannot detect either.
- A monitor unplugged, or dropping off Windows, in the middle of a change.
- A monitor on the desktop that already shows another device because someone pressed its own input button.
- `apply::run`: the cross-process lock, the state file, the log, waking the tray.
- Hotkey problems, duplicate names, and a layout that sends a monitor to this PC's own input.
- Whether a refusal was justified. The check proves a refusal changed nothing, not that Deskflip was right to refuse.

## Reading the result

`check.ps1` prints two `SCOPE` lines (one per search), then one line per finding:

- `KNOWN` is listed in `known-findings.txt`. Nothing to do.
- `NEW` is a promise broken in a way not seen before. Your change caused it, or uncovered it.
- `CHANGED` is a known finding with a different number of runs. The search is the same every time, so the code behaves differently there. Treat it as `NEW`.
- `FIXED` is a known finding that no longer appears.

A finding line reads: scope, promise, what was made to go wrong, how many runs.
`nothing goes wrong` means the promise breaks on perfectly behaved hardware; that is the most
serious kind.

With `-Stories` each finding has its smallest case, told in order: the desk before, what the
settings know, what the layout asks, each display call and how it ended (`MADE TO FAIL` marks
the injected failure), what Deskflip reported, and the desk after. Monitors are `A`, `B`, `C`.

If `check.ps1` says the check did not run to the end, it did not compile or a test crashed
outside `apply_layout`. Nothing is verified until that is fixed.

## Real bug or wrong check?

For a `NEW` or `CHANGED` finding, walk its story against the code:

1. Follow the calls in `apply_layout`, `execute` and `roll_back` (`src/apply.rs`) and the steps `plan` produced (`src/plan.rs`). If the real code does make those calls in that order, continue. If it does not, the pretend desk has drifted; see step 3.
2. Ask whether the "After" line is the harm the promise names. If yes, it is a **real bug**: fix the product code, or report it with the story. Do not edit the check to make it pass.
3. It is a **wrong check** only if the pretend desk (`Desk` in the test) behaves in a way the real one cannot. Compare the method involved with its real counterpart: `snapshot`, `extend_all`, `set_active`, `save`, `restore` in `src/display/topology.rs`; `set_input` in `src/display/ddc.rs`, reached through `topology::gdi_name`. Fix the `Desk`, and say in your report what was wrong with it.
4. If the code now behaves differently on purpose (a promise was deliberately changed), that is an intended change; see the next section.

What the pretend desk assumes, each from the real code:

- A monitor can be sent a command only while it is on the desktop; otherwise `NotActive` (`topology::gdi_name`).
- `set_active` can only take monitors away and needs the main one among those kept; otherwise `NotActive` (`topology::set_active`).
- `extend_all` puts every plugged-in monitor on the desktop, and Windows may move the main display when it does (`plan`'s comment: "Windows decides the arrangement").
- `restore` puts back which monitors are on the desktop and which is main. It does not touch inputs.
- A confirmed PC input is right. A guessed one is wrong, the worst case.

## After an intended change

1. Run `check.ps1`. Read every `NEW`, `CHANGED` and `FIXED` line with `-Stories`.
2. If the product gained something the check cannot see, teach the test first:
   - a new `Role`: add it to `Ask`, to `Case::config`, and to `matches_layout`;
   - a new `Display` method: implement it on `Desk`, add a `Call`, and list its `faults`;
   - a new `ApplyError` variant: classify it in `run` (refusal, rollback, or failed rollback);
   - a new or reworded promise: change its `Promise` constant and its test in `broken_promises`.
3. Prove the check still bites. Break the real code on purpose, run `check.ps1`, see `NEW` lines for the right promise, and put the code back. Breaks known to be caught:

   | Scratch change | Promise it breaks |
   |---|---|
   | `src/plan.rs`: drop `&& monitor.pc_input_confirmed` | `NO-UNCONFIRMED-INPUT` |
   | `src/apply.rs`: return an error from `apply_layout` without calling `roll_back` | `HONEST-REFUSAL` |
   | `src/plan.rs`: drop `turned_off.insert(...)` | `SUCCESS-MATCHES-LAYOUT` (when nothing goes wrong) |
   | `src/plan.rs`: drop `steps.push(Step::ExtendAll)` | `PLAN-IS-DOABLE` |
   | `src/apply.rs`: skip the `return_inputs` loop in `roll_back` | `ROLLBACK-RESTORES` (with one failure) |
   | `src/apply.rs`: `.unwrap()` the snapshot in `roll_back` | `NEVER-PANICS` |

4. Update `known-findings.txt`: remove lines that show as `FIXED` because the code was fixed. Add a line only for a finding the owner has seen and chosen to leave. Never add one to get a green result.
5. Run `check.ps1` again until it exits 0, then set the sync commit in this file to the commit you checked.
6. `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` cover the test file too.

## Known findings

Both are in the code at the sync commit. The check keeps failing on them until they are fixed;
that is deliberate.

**1. A main display that did not move is reported as a success.**
A layout names `A` as the main display. Windows accepts the call and silently changes nothing.
`execute` then compares which monitors are on the desktop, but not which one is main, and
Deskflip reports "Switched". One failure is enough. Where: the final check in `execute`,
`src/apply.rs`.

**2. After a rollback, a failed look at the desktop means nobody is told to come back.**
A monitor has been told to show the other device, a later step fails, and the arrangement is
restored. `roll_back` then reads the desktop to see which monitors it can call back. If that
read fails, it treats the desktop as empty (`unwrap_or_default`), calls no monitor back, and
still reports "your previous display setup was restored". The desktop is now on a screen
showing the other device. Needs two failures in one change. Where: `roll_back`, `src/apply.rs`.

## Files

| Path | What it is |
|---|---|
| `tests\apply_exhaustive.rs` | The check: the promises, the pretend desk, the search |
| `.claude\skills\check-apply-safety\check.ps1` | Runs it and sorts findings into KNOWN, NEW, CHANGED, FIXED |
| `.claude\skills\check-apply-safety\known-findings.txt` | The findings already reported, one `BROKEN` line each |
