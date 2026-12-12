# Store listing copy

Text for the Mac App Store and Microsoft Store listings, ready to paste. Character limits are noted where the store enforces one; every field here fits. Screenshots are in [`screenshots/`](screenshots/) (regenerate with [`shots/make.sh`](shots/make.sh)).

Positioning: say plainly what the app does and what it's for (long downloads, presentations, remote sessions, keeping a status from going idle). Don't pitch it as a way to look busy to an employer: App Review pushes back on that, and it isn't the product.

## Name and subtitle

- **Name:** Automau5
- **Subtitle** (Mac App Store, 30 max): `Mouse mover and keep awake`
  - Alternative: `Move, click, type, stay awake`

## Promotional text (Mac App Store, 170 max)

> Keep your computer awake, or move, click and type on a timer. Lives in your menu bar, needs no permission to keep awake, and collects no data.

Promotional text can be changed without a new app version, so use it for news (e.g. "New: safeguards that pause while your screen is locked.").

## Description (both stores, 4000 max)

> Automau5 keeps your computer awake, or moves the mouse, clicks or presses keys for you on a timer. Set an interval, press Start, and get on with your day: it's handy for long downloads and renders, presentations, remote sessions, and anything else that shouldn't be interrupted by sleep or an idle timeout.
>
> FOUR WAYS TO STAY ACTIVE
> • Move: nudges the cursor by a small random amount. Choose a small, medium or large distance.
> • Click: clicks the left mouse button where the cursor is.
> • Type: presses a random letter, or the keys you choose.
> • Keep awake: stops your computer from sleeping using its own power settings. It generates no input and needs no permissions at all.
>
> SET IT AND FORGET IT
> • Run every few seconds or every few minutes, a set number of times, or until you stop it.
> • Vary the timing so actions don't land on an exact beat.
> • Lives in the menu bar: start and stop from there, close the window, and it keeps running. Optionally launch at login.
> • Press Shift+Esc anywhere to stop a running job instantly.
> • An activity log shows exactly what happened and when.
>
> AUTOMAU5 PRO
> A one-time purchase, no subscription:
> • Specific keys: any key or combination, like F5 or Ctrl+Shift+A, held for as long as you like. Add several and it presses them in order, one each time, then starts over.
> • Intervals under a second, down to 50 milliseconds.
> • Safeguards: pause while your screen is locked, and stop automatically when your battery runs low.
>
> PRIVATE BY DESIGN
> Automau5 collects no data, has no accounts, ads or analytics, and never connects to the internet. Move, Click and Type need the Accessibility permission, because macOS only lets approved apps generate mouse and keyboard input; Automau5 uses it only to make the input you set up. Keep awake needs no permission.
>
> Automau5 is small, fast and open source under the MIT License.

**Microsoft Store:** use the same text, with "menu bar" changed to "system tray", and replace the Accessibility sentences in PRIVATE BY DESIGN with: "No special permissions are needed."

## Keywords (Mac App Store, 100 max)

```
mouse,mover,jiggle,keep awake,prevent sleep,no sleep,auto clicker,key press,idle,timer,menu bar
```

Don't add other apps' names (e.g. the "Mouse Jiggler" title, Amphetamine, Caffeine): Apple rejects keywords that are other apps' trademarks. Words already in the name and subtitle don't need repeating.

## Screenshots

2880×1800 (16:10), the largest Mac App Store size; App Store Connect scales them down for smaller sizes. The Microsoft Store accepts them as they are (1366×768 minimum).

| File | Headline | Subline |
|---|---|---|
| `1-hero.png` | Move, click, type, or just stay awake. | Set an interval, press Start, and get on with your day. Vary the timing so it never runs on an exact beat. |
| `2-keep-awake.png` | Keep awake, with no permissions. | Keep awake uses your computer's own power settings. No input, no Accessibility access, nothing to approve. |
| `3-keys.png` | Press the keys you choose. | Any key or combo, like F5 or Ctrl+Shift+A, held as long as you like. Add several and it presses them in order. |
| `4-safeguards.png` | Safeguards built in. | Pause while your screen is locked, and stop before your battery runs low. |

**Fifth shot, to capture yourself:** the menu bar menu open while a job runs (it's a native menu, so it can't be rendered like the others). Headline: "Lives in your menu bar." Subline: "Start, stop and see what's running without opening a window. Launch at login if you like."

## App preview video (optional, up to 30 s)

Screen-record the real app at a 16:10 resolution, no voiceover needed:

1. (0–4 s) The window, Move selected. Press **Start**.
2. (4–10 s) The cursor nudges on its own; the countdown and the Activity log tick.
3. (10–14 s) Press **Shift+Esc**: the job stops.
4. (14–20 s) Pick **Keep awake**, press Start: the status shows Awake, with no permission prompt.
5. (20–26 s) Close the window, open the menu bar menu, choose **Stop**.

Use short intervals (e.g. 2 seconds) so something happens in every shot.

## Pro in-app purchase

- **Display name:** Automau5 Pro
- **Description** (Mac App Store, 55 max): `Specific keys, sub-second intervals and safeguards.`

## What's New (first release)

> First release: move, click, type or keep awake on a timer, from the menu bar. Pro adds specific keys, sub-second intervals and safeguards.

## Notes for App Review (Mac App Store)

> Automau5 generates mouse movement, clicks and key presses on a timer the user sets, or keeps the Mac awake with a standard IOKit power assertion.
>
> Accessibility permission is needed only for Move, Click and Type, because macOS requires it to generate input. It is never used to read other apps. Keep awake needs no permission.
>
> To test: open the app, choose Move, set "Every 2 seconds", press Start. The cursor moves every 2 seconds; press Shift+Esc or Stop to end it. The app also runs from the menu bar icon.
>
> Pro (one-time, non-consumable) unlocks specific keys, sub-second intervals, and the safeguards (pause while the screen is locked, stop on low battery). The app collects no data and makes no network connections.
