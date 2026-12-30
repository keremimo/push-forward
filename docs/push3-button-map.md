# Push 3 — Button / Encoder MIDI Map

Empirically verified on Push 3 hardware. Re-verified in full on **tethered**
Push 3 on 2026-08-16 by the sibling `push-tethered-app` project: 87/87 CCs and
13/13 touch notes confirmed, zero unknowns. Corrections from that sweep are
marked inline.  
All messages are **channel 1** (0-indexed: channel 0).  
Channel in MIDI byte = `0x90` (Note On), `0x80` (Note Off), `0xB0` (CC).

---

## Screen buttons

| Position | Name | Type | Number | Notes |
|----------|------|------|--------|-------|
| Top row, left→right | Screen top 1–8 | CC | 102–109 | Press=127, release=0 |
| Bottom row, left→right | Screen bottom 1–8 | CC | 20–27 | Press=127, release=0 |

While an update of this software waits, the Shadow UI uses bottom 8 (CC 27) as UPDATE. Its light is yellow. When the question is open, bottom 7 (CC 26) is OK and bottom 8 is CANCEL. See push-manager's README, "Updates".

## Encoders

| Encoder | Touch (Note On/Off) | Rotate (CC) | Press (CC) |
|---------|---------------------|-------------|------------|
| Encoder 1 | Note 0 | CC 71 | — |
| Encoder 2 | Note 1 | CC 72 | — |
| Encoder 3 | Note 2 | CC 73 | — |
| Encoder 4 | Note 3 | CC 74 | — |
| Encoder 5 | Note 4 | CC 75 | — |
| Encoder 6 | Note 5 | CC 76 | — |
| Encoder 7 | Note 6 | CC 77 | — |
| Encoder 8 | Note 7 | CC 78 | — |
| Volume wheel | Note 8 | CC 79 | **CC 111** |
| *(note 9)* | *unused on Push 3* | — | — |
| Tempo wheel | Note 10 | CC 14 | **CC 15** |

> Touch: velocity 127 on contact, 0 on release (Note Off).
> Rotation is **relative** (delta), same encoding as the jog wheel:
> **CW = 1, CCW = 127.** Decode with `push3.DecodeRel`.

**Corrected 2026-08-16.** The touch notes above were previously listed as 1–10
(encoders 1–8 = notes 1–8, volume = 9). They are off by one: measured by
touching each sensor in isolation, on both a tethered Push 3 and a Push 2, which
agree. **Note 9 is unused on Push 3** — it is the Swing encoder on Push 2, whose
touch notes run contiguously 0–10. Push 3 dropped that encoder and left the gap,
which is what made the old contiguous numbering look plausible.

The rotation direction was also stated backwards ("CW=127, CCW=1").
`DecodeRel`'s implementation was always correct; only the prose was wrong.

**Encoders accelerate.** A fast turn sends larger deltas — ±11 observed — so
never treat one message as one click. Always use `DecodeRel`'s signed value.

**CC 15 and CC 111 are the tempo and volume encoders' push-buttons** (0/127),
not rotation. They were identified by the touch sensor bracketing the press:
note 10 on → CC 15 press/release → note 10 off, and likewise note 8 around
CC 111.

## Jog wheel (main)

| Gesture | Type | Number | Value |
|---------|------|--------|-------|
| Rotate CW | CC | 70 | **1** |
| Rotate CCW | CC | 70 | **127** |
| Touch | Note On | 11 | 127 |
| Press | CC | 94 | 127 / 0 |
| Click left | CC | 93 | 127 / 0 |
| Click right | CC | 95 | 127 / 0 |

> Direction corrected 2026-08-16 — measured CC 70 sending `{1, 127}`, matching
> every other relative encoder. `push3.IsEncoderCC` now includes CC 70; it
> previously excluded it, which made jog turns decode as an endless stream of
> button presses (both 1 and 127 are non-zero).

## Touch strip

| Gesture | Type | Number |
|---------|------|--------|
| Touch | Note On | **12** |
| Position | Pitch bend, channel 1 | 0–16383 |

## Top-right cluster

| Button | CC |
|--------|----|
| Set | 80 |
| Settings | 30 |
| Help | 81 |
| User Mode | 59 |

## View buttons (right side)

| Button | CC |
|--------|----|
| Device View | 110 |
| Mixer View | 112 |
| Clip View | 113 |
| Session View | 34 |

## Edit

| Button | CC |
|--------|----|
| Undo | 119 |
| Save | 82 |
| Add | 32 |
| Swap | 33 |

## Track

| Button | CC |
|--------|----|
| Lock | 83 |
| Stop Clips | 29 |
| Mute | 60 |
| Solo | 61 |
| Select main channel | 28 |

## Transport / global

| Button | CC |
|--------|----|
| Tap Tempo | 3 |
| Metronome | 9 |
| Quantize | 116 |
| Fixed Length | 90 |
| Automate | 89 |
| New | 92 |
| Capture | 65 |
| Record | 86 |
| Play | 85 |

## Scene / step resolution (left column)

| Button | CC |
|--------|----|
| 1/4 | 36 |
| 1/4t | 37 |
| 1/8 | 38 |
| 1/8t | 39 |
| 1/16 | 40 |
| 1/16t | 41 |
| 1/32 | 42 |
| 1/32t | 43 |

## Mode buttons

| Button | CC |
|--------|----|
| Repeat | 56 |
| Accent | 57 |
| Scale | 58 |
| Layout | 31 |
| Note | 50 |
| Session | 51 |

## Loop / clip actions

| Button | CC |
|--------|----|
| Double Loop | 117 |
| Duplicate | 88 |
| Convert | 35 |
| Delete | 118 |

## Navigation

| Button | CC |
|--------|----|
| Octave Up | 55 |
| Octave Down | 54 |
| Page Left | 62 |
| Page Right | 63 |

## Modifiers

| Button | CC |
|--------|----|
| Shift | 49 |
| Select | 48 |

## D-Pad

| Gesture | Type | Number | Value |
|---------|------|--------|-------|
| Up | CC | 46 | 127/0 |
| Right | CC | 45 | 127/0 |
| Down | CC | 47 | 127/0 |
| Left | CC | 44 | 127/0 |
| Center press | CC | 91 | 127/0 |
| Center touch | Note On | 13 | 127 |

---

## Pad grid (8×8)

Push 3 pads send **Note On/Off on channel 1** (0-indexed ch 0).  
Note numbers follow the same layout as Push 2 — bottom-left = 36, top-right = 99.

```
Row 8 (top):  92  93  94  95  96  97  98  99
Row 7:        84  85  86  87  88  89  90  91
Row 6:        76  77  78  79  80  81  82  83
Row 5:        68  69  70  71  72  73  74  75
Row 4:        60  61  62  63  64  65  66  67
Row 3:        52  53  54  55  56  57  58  59
Row 2:        44  45  46  47  48  49  50  51
Row 1 (bot):  36  37  38  39  40  41  42  43
              L                               R
```

Velocity = pressure (1–127). Aftertouch = poly pressure (0xA0).

---

## Notes

- All values confirmed on Push 3 firmware `Push3@2.4.5b8`
- CC value 127 = button pressed, 0 = released (for all buttons above unless noted).
- Jog wheel rotation is **relative** (delta): **CW=1, CCW=127**. All encoders use
  the same encoding, and all of them accelerate — decode with `DecodeRel`.
- Push 2 spec CC numbers mostly match Push 3 but are not identical — use this map,
  not the Push 2 doc. Measured differences: Push 2 uses CC 87 for New (Push 3: 92),
  CC 28 for Master (Push 3: Select), CC 52 for Add Device and CC 53 for Add Track.
  Stop Clip is CC 29 on both. Push 2 has a Browse button at CC 111 and a Swing encoder
  at CC 15 — the two CCs Push 3 uses for the tempo and volume encoder presses.
- **Aftertouch, tethered:** this doc records poly pressure (`0xA0`). On a
  *tethered* Push 3 with MPE active, per-note pressure was observed as channel
  pressure (`0xD0`) on each note's member channel instead. The standalone
  device does the same in MPE mode, see the next point.
- **Pads in MPE mode, standalone** (recorded on AbletonOS 4.2 on 2026-12-30: 437 fast touches, and 49
  seconds of pointing, taps and a press). Each touch has a channel of its own, 2-16. A pad sends its note
  as soon as a finger lies on it, also with pressure 0. Nothing comes before that: a finger in the air is
  not seen. One finger has one note at a time: in 458 landings, two pads were down together once, for
  12 ms.
  - CC 74: how far up the pad, 0-127, absolute. The first one comes in the same millisecond as the note,
    **before** it. It counts only on the middle 72 % of the way from one pad to the next (median of 97
    crossings). On the rest it stands still: at 127 on the lower pad, then at 0 on the upper one. At rest
    it moves by 1 or 2. A finger that lands is not at rest: in five taps the number went up by 5 to 8 in
    the first 18 to 35 ms. A finger that stays then goes down as it gets flat: 15 between 30 and 140 ms
    after the note was seen, and 2 back up after that. Sideways nothing of this shows. Only pressure
    makes a finger flat: in two touches the pressure went through 46, and the number began to go down
    50 ms later, 14 to 16 in 60 ms. Counted from a pressure of 40, these two fingers were 0.4 mm away
    after 62 and 63 ms. A finger that pulls towards the hand and presses harder as it does is on its
    way long before that: two such fingers were 4 steps away 5 and 6 ms after their pressure came to
    40, one of them a finger that had landed with a velocity of 49. A light finger does none of this: in seven strokes on one pad
    (velocity 3 to 38, pressure 0 for the first 60 ms) the number went where the stroke went, from its
    first word, and two light fingers that only lay on a pad for 230 ms did not change it at all.
  - Pitch bend: how far sideways, relative. One pad is about 171 (a semitone of 48). The first one is 0,
    and comes 38-45 ms after the note. It counts from where the finger is at that moment, not from where
    it landed. Around that place is a zone where the bend stays 0, so that a played note stays in tune:
    Push's setting *In Tune Width*. It was at 13 mm for the recordings here (`flat_zone_size` 64,
    `in_tune_location` `Finger`, in `PushPreferences.json` of Live's folder in `/data/.config/Ableton/`).
    Which number is how many millimetres, the names of Push's own pictures say
    ([push3-assets.md](push3-assets.md)): 0 is 0 mm, 4 is 1, 8 is 2, 16 is 3, 24 is 5, 32 is 7, 48 is 10,
    64 is 13, 96 is 20. An earlier text here took 64 for 10 mm.
    In 59 crossings of a pad at 230 to 475 mm a second, the next word came after (8.5 mm / speed) less
    5 ms: the finger was about 6 mm away. After that the numbers grow faster than the finger goes, 8 to
    13 for a millimetre and not 6, until they have caught up: at the end of a crossing the last number
    was short by 1.7. So the sum is right, the speed between two words is not. A finger that goes up
    and down only says exactly 0 sideways: in 4.9 s of pointing on one pad, 44 % of the time, once for
    327 ms while the finger went 9.8 mm down. An earlier text here said that there is no dead zone:
    that was wrong, it took the zone for a delay of a fast finger. With the setting at 10 mm (48), the
    first word that was not 0 came 176 to 302 ms after the note, in eight touches of a finger that
    pointed. Not measured: the bend with *In Tune Width* at 0 mm. Where on the pad the finger landed
    sideways, nothing says.
  - Channel pressure: 0-127. A finger that points peaks at 41-74. A tap peaks at 23-54 and lasts
    35-56 ms. A firm press is at 127 within 55 ms and stays at 120-127. A hard fast sweep can land on a
    pad with 127 and stay above 110 for 50 ms.
  - Over an edge with a firm finger: note off and note on in the same millisecond, on the same channel,
    and the pressure says 0 and then its value again. With a light fast finger the next pad comes 5-30 ms
    later (70 at most), on another channel. Through a corner it can be more than 100 ms.
  - The note's velocity: skin that only lies on a pad gives 1, with pressure 0. A tap gives 46-54, a
    firm press 66 and more. A finger that slides onto a pad from the one beside it gives 38-73.
  - At such a change of pad, all in one millisecond and on one channel: pressure 0, note off, pressure
    0, CC 74 of the new pad, note on, pressure.
  - On one pad, a moving finger gets a new bend or a new CC 74 every 6 to 13 ms, in steps of 1 to 5.
    Both count about 6 for a millimetre, the bend only outside of its zone. That is what the stick
    of the plugin's window uses (`crates/push-midi/src/stick.rs`).
  - The recordings: `crates/push-midi/tests/pads/slides.txt` and `use.txt`, and from one pad seven
    strokes in `stick.txt`, short pulls towards the hand in `pulls.txt`, and a pull with a second pad
    held in `scroll.txt`.
  - Millimetres up and down a pad are not measured with a ruler. These notes take the way from one pad
    to the next as 28 mm, so a step of CC 74 as 0.16 mm. Push's setting *Slide Height* was at 13 mm
    (`slide_height` 39). If that is the way of all 127 steps, a step is 0.10 mm, and every way up and
    down in these notes is 1.6 times too long. Sideways the 28 mm fit: the zone of the bend came out
    as about 6 mm to each side, with *In Tune Width* at 13 mm.
