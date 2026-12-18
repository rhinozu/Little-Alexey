#!/usr/bin/env python3
"""Little Alexey 0.8.0 — sound of the Survival theme from the files the owner provided.

0.8.1: the app no longer ships all of Bob's reactions. This script now writes them to
<sources>/archive/voice-0.8.0/ (not shipped); scripts/survival_voice_select.py picks the short set
the app plays from the raw Bob part.

    python scripts/survival_audio.py <voicelines.mp3> <main-theme.mp3> <level-up.mp3> [--sources DIR]

Writes (the installer gets only ui/assets/audio/survival/):
  ui/assets/audio/survival/music/main-theme.mp3   the theme as provided (stream copy, not re-encoded)
  ui/assets/audio/survival/sfx/level-up.mp3       the completion sound as provided (stream copy)
  <sources>/archive/voice-0.8.0/bob-NNN.ogg       every reaction of Bob, in order (not shipped)
  <sources>/archive/voice-0.8.0/manifest.json     file list with source times
  <sources>/bob_full_00-00_to_13-59.mp3           the whole raw Bob part (stream copy), not shipped

Bob part: 0 s to the pause at 13:59.37–13:59.99 (cut in its middle, 839.68 s), the pause nearest to
the owner's boundary 13:59 before the next character.
Splitting, without choosing lines by content:
  1. pauses: ffmpeg silencedetect, −42 dBFS, at least 0.12 s;
  2. cut in the middle of every pause of 0.4 s or more;
  3. a piece without any sound is joined to the next one;
  4. a piece longer than 8 s is cut again in the middle of its longest pause of 0.2 s or more;
  5. each file keeps everything between its two cuts except silence: at most 0.08 s before the
     first sound and 0.15 s after the last. Nothing that sounds is dropped (checked at the end).
Encoding: Ogg Vorbis q5, mono (the source is the same in both channels: L−R is −42 dB below the
signal), 44.1 kHz as the source. Pitch, tempo and timbre are not changed; level is set at playback.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "ui" / "assets" / "audio" / "survival"
BOB_END = 839.68
SPLIT_GAP = 0.40
INNER_GAP = 0.20
MAX_LEN = 8.0
PAD_BEFORE = 0.08
PAD_AFTER = 0.15


def silences(source: Path, end: float):
    out = subprocess.run(["ffmpeg", "-hide_banner", "-t", f"{end}", "-i", str(source), "-af",
                          "silencedetect=noise=-42dB:d=0.12", "-f", "null", "-"],
                         capture_output=True, text=True).stderr
    pairs, start = [], None
    for line in out.splitlines():
        if m := re.search(r"silence_start: ([\d.]+)", line):
            start = float(m.group(1))
        elif (m := re.search(r"silence_end: ([\d.]+)", line)) and start is not None:
            pairs.append((start, min(float(m.group(1)), end)))
            start = None
    if start is not None:
        pairs.append((start, end))
    return pairs


def sound(a: float, b: float, quiet):
    """Sounding parts of [a, b]: the interval minus the silences."""
    parts, t = [], a
    for s, e in quiet:
        if e <= t or s >= b:
            continue
        if s > t:
            parts.append((t, s))
        t = max(t, e)
    if t < b:
        parts.append((t, b))
    return [(x, y) for x, y in parts if y - x > 0.005]


def plan(quiet):
    cuts = [0.0] + [(s + e) / 2 for s, e in quiet if e - s >= SPLIT_GAP and 0 < s and e < BOB_END] + [BOB_END]
    pieces = list(zip(cuts, cuts[1:]))
    merged, carry = [], None
    for a, b in pieces:  # 3. silent pieces join the next one
        a = carry if carry is not None else a
        if not sound(a, b, quiet):
            carry = a
            continue
        merged.append((a, b))
        carry = None
    if carry is not None and merged:
        merged[-1] = (merged[-1][0], BOB_END)
    result = []
    stack = list(reversed(merged))
    while stack:  # 4. long pieces split at their longest inner pause
        a, b = stack.pop()
        inner = [(s, e) for s, e in quiet if s > a and e < b and e - s >= INNER_GAP]
        if b - a > MAX_LEN and inner:
            s, e = max(inner, key=lambda p: p[1] - p[0])
            m = (s + e) / 2
            stack.extend([(m, b), (a, m)])
        else:
            result.append((a, b))
    clips = []
    for a, b in result:  # 5. trim silence only
        parts = sound(a, b, quiet)
        start = max(a, parts[0][0] - PAD_BEFORE)
        end = min(b, parts[-1][1] + PAD_AFTER)
        clips.append({"from": round(a, 3), "to": round(b, 3), "start": round(start, 3), "end": round(end, 3)})
    return clips


def check(clips, quiet):
    """Every sounding part of the Bob segment lies inside one of the exported files."""
    total = sound(0, BOB_END, quiet)
    lost = 0.0
    for x, y in total:
        covered = sum(max(0, min(y, c["end"]) - max(x, c["start"])) for c in clips)
        lost += max(0, (y - x) - covered)
    return sum(y - x for x, y in total), lost


def main() -> None:
    voicelines, theme, levelup = map(Path, sys.argv[1:4])
    sources = Path(sys.argv[sys.argv.index("--sources") + 1]) if "--sources" in sys.argv else ROOT / "design" / "Audio_Survival"
    voice = sources / "archive" / "voice-0.8.0"
    for sub in ("music", "sfx"):
        (OUT / sub).mkdir(parents=True, exist_ok=True)
    voice.mkdir(parents=True, exist_ok=True)
    for old in voice.glob("bob-*.ogg"):
        old.unlink()
    sources.mkdir(parents=True, exist_ok=True)
    run = lambda *a: subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *a], check=True)
    run("-i", str(theme), "-map", "0:a", "-c", "copy", "-map_metadata", "-1", str(OUT / "music" / "main-theme.mp3"))
    run("-i", str(levelup), "-map", "0:a", "-c", "copy", "-map_metadata", "-1", str(OUT / "sfx" / "level-up.mp3"))
    run("-t", f"{BOB_END}", "-i", str(voicelines), "-map", "0:a", "-c", "copy", str(sources / "bob_full_00-00_to_13-59.mp3"))
    quiet = silences(voicelines, BOB_END)
    clips = plan(quiet)
    for i, clip in enumerate(clips, 1):
        name = f"bob-{i:03d}.ogg"
        run("-ss", f"{clip['start']}", "-t", f"{clip['end'] - clip['start']:.3f}", "-i", str(voicelines),
            "-map", "0:a", "-ac", "1", "-c:a", "libvorbis", "-q:a", "5", "-map_metadata", "-1", str(voice / name))
        clip["file"] = name
    total, lost = check(clips, quiet)
    manifest = {
        "source": "All Player Character Voicelines Project Zomboid Build 42 [ru2twFa7XNQ].mp3",
        "character": "Bob", "segment": [0, BOB_END], "files": [c["file"] for c in clips],
        "times": [[c["start"], c["end"]] for c in clips],
        "sounding_seconds": round(total, 2), "lost_seconds": round(lost, 3),
    }
    (voice / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    print(f"{len(clips)} reactions, sounding {total:.1f} s, outside files {lost:.3f} s")


if __name__ == "__main__":
    main()
