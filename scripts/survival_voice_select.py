#!/usr/bin/env python3
"""Little Alexey 0.8.1 — the short set of Bob's spoken lines for the Survival avatar.

    python scripts/survival_voice_select.py [--source design/Audio_Survival/bob_full_00-00_to_13-59.mp3]
                                            [--preview DIR]

Reads only the raw Bob part (0–13:59 of the owner's "All Player Character Voicelines Project Zomboid
Build 42" recording; see scripts/survival_audio.py) and writes:
  ui/assets/audio/survival/voice/bob-line-NN.ogg   the lines the app plays, in playback order
  design/Audio_Survival/voice_lines_0.8.1.json     what each line says, its source time, levels
  <preview>/Bob_lines_preview.mp3 + .txt           all lines one after another, for listening

Choice (by content, not by count): words or clearly meaningful interjections only; no coughing,
sneezing, vomiting, snoring, pain, death, combat or heavy breathing; one take per phrase (the same
word in another delivery is not added, e.g. the whispered "Hey" next to the shouted one). Each
take was transcribed by two speech recognisers (Whisper base.en and small.en, sherpa-onnx, offline);
the notes say where they disagreed.

Processing: the take's sounding part is found on a 10 ms envelope (−50 dBFS, gaps up to 60 ms),
0.04 s are kept before it and 0.10 s after it (never reaching a neighbouring sound), 10 ms fade-in
and 50 ms fade-out. Level: one linear gain per line to −17.5 LUFS (the Classic greetings), limited
so the true peak stays at or below −1 dBTP. Pitch, tempo and timbre are not changed (no filters,
no compression). Encoding as in 0.8.0: Ogg Vorbis q5, mono, 44.1 kHz.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import tempfile
from pathlib import Path

import numpy as np
import pyloudnorm
from scipy.signal import resample_poly

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "ui" / "assets" / "audio" / "survival" / "voice"
RATE = 44100
TARGET_LUFS = -17.5
CEILING_DBTP = -1.0

# Playback order. start/end: the take in the raw Bob part (seconds), from the 0.8.0 analysis.
LINES = [
    {"text": "Hey!", "ru": "Эй!", "start": 2.897, "end": 3.534, "kind": "окрик (Shouting)",
     "asr": "base: Hey · small: Hey!"},
    {"text": "Huh?", "ru": "А?", "start": 342.970, "end": 343.390, "kind": "удивлённый вопрос",
     "asr": "base: Huh · small: Huh?"},
    {"text": "What?", "ru": "Что?", "start": 315.575, "end": 316.085, "kind": "вопрос",
     "asr": "base: what · small: What?"},
    {"text": "Hmm.", "ru": "Хм.", "start": 814.129, "end": 814.581, "kind": "раздумье",
     "asr": "base: h · small: hmm (тихая реплика, вторая модель распознала частично)"},
    {"text": "Come on!", "ru": "Давай!", "start": 18.755, "end": 19.119, "kind": "призыв",
     "asr": "base: Come on. · small: Come on!"},
    {"text": "Uh-oh.", "ru": "Ой-ой.", "start": 339.279, "end": 339.920, "kind": "«кажется, беда»",
     "asr": "base: uh oh · small: Uh-oh."},
    {"text": "Psst!", "ru": "Пс-с!", "start": 12.757, "end": 13.165, "kind": "шёпот (Psst)",
     "asr": "base: (шум) · small: Psst. — шёпот без голоса, base его не распознаёт"},
    {"text": "Who's there?", "ru": "Кто там?", "start": 834.107, "end": 834.764, "kind": "вопрос в темноту",
     "asr": "base: who · small: Who's there? (фраза целиком — только у small)"},
]


def decode(source: Path) -> np.ndarray:
    raw = subprocess.run(["ffmpeg", "-v", "error", "-i", str(source), "-ac", "1", "-ar", str(RATE), "-f", "f32le", "-"],
                         check=True, capture_output=True).stdout
    return np.frombuffer(raw, dtype=np.float32).copy()


def envelope(x: np.ndarray) -> np.ndarray:
    hop = RATE // 100
    frames = len(x) // hop
    e = np.sqrt((x[: frames * hop].reshape(frames, hop) ** 2).mean(axis=1))
    return 20 * np.log10(e + 1e-9)


def bounds(env: np.ndarray, a: float, b: float, thr: float = -50.0) -> tuple[float, float]:
    on = env > thr
    i, j = int(a * 100), int(b * 100)
    gap = 6
    while i > 0 and on[max(0, i - gap):i].any():
        i -= 1
    while j < len(on) - 1 and on[j:j + gap].any():
        j += 1
    # first/last sounding frame inside
    while i < j and not on[i]:
        i += 1
    while j > i and not on[j - 1]:
        j -= 1
    return i / 100, j / 100


def neighbour(env: np.ndarray, t: float, direction: int, thr: float = -50.0, limit: float = 0.3) -> float:
    """Distance to the next sound before (−1) or after (+1) t, capped at `limit`."""
    k = int(t * 100)
    for step in range(1, int(limit * 100)):
        idx = k + direction * step
        if idx < 0 or idx >= len(env):
            return limit
        if env[idx] > thr:
            return step / 100
    return limit


def true_peak_db(x: np.ndarray) -> float:
    return 20 * np.log10(np.abs(resample_poly(x, 4, 1)).max() + 1e-12)


def loudness(x: np.ndarray) -> float:
    meter = pyloudnorm.Meter(RATE)
    pad = np.zeros(int(0.5 * RATE), dtype=np.float64)
    return float(meter.integrated_loudness(np.concatenate([pad, x.astype(np.float64), pad])))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--source", type=Path, default=ROOT / "design" / "Audio_Survival" / "bob_full_00-00_to_13-59.mp3")
    ap.add_argument("--preview", type=Path, default=ROOT / "reports" / "0.8.1" / "voice_preview")
    args = ap.parse_args()
    x = decode(args.source)
    env = envelope(x)
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("bob-line-*.ogg"):
        old.unlink()
    args.preview.mkdir(parents=True, exist_ok=True)
    report = []
    preview_parts = []
    gap = np.zeros(int(0.8 * RATE), dtype=np.float32)
    with tempfile.TemporaryDirectory() as tmp:
        for n, line in enumerate(LINES, 1):
            s, e = bounds(env, line["start"], line["end"])
            pre = min(0.04, max(0.0, neighbour(env, s, -1) - 0.02))
            post = min(0.10, max(0.0, neighbour(env, e, +1) - 0.02))
            a, b = s - pre, e + post
            clip = x[int(a * RATE):int(b * RATE)].astype(np.float64)
            fi, fo = int(0.010 * RATE), int(0.050 * RATE)
            clip[:fi] *= 0.5 - 0.5 * np.cos(np.linspace(0, np.pi, fi))
            clip[-fo:] *= 0.5 + 0.5 * np.cos(np.linspace(0, np.pi, fo))
            before = loudness(clip)
            gain_db = TARGET_LUFS - before
            peak = true_peak_db(clip)
            limited = False
            if peak + gain_db > CEILING_DBTP:
                gain_db = CEILING_DBTP - peak
                limited = True
            out = (clip * 10 ** (gain_db / 20)).astype(np.float32)
            wav = Path(tmp) / f"{n}.f32"
            out.tofile(wav)
            name = f"bob-line-{n:02d}.ogg"
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "f32le", "-ar", str(RATE), "-ac", "1", "-i", str(wav),
                            "-c:a", "libvorbis", "-q:a", "5", "-map_metadata", "-1", str(OUT / name)], check=True)
            check = decode(OUT / name).astype(np.float64)
            report.append({
                "file": name, "text": line["text"], "ru": line["ru"], "kind": line["kind"],
                "source_seconds": [round(a, 3), round(b, 3)], "duration": round(b - a, 3),
                "lufs_before": round(before, 1), "gain_db": round(gain_db, 1), "peak_limited": limited,
                "lufs_after": round(loudness(check), 1), "true_peak_dbtp": round(true_peak_db(check), 1),
                "recognised": line["asr"],
            })
            preview_parts += [check.astype(np.float32), gap]
            print(f"{name}  {line['text']:13} {a:8.3f}–{b:8.3f}  {before:6.1f} → {report[-1]['lufs_after']:6.1f} LUFS  peak {report[-1]['true_peak_dbtp']} dBTP{'  (peak-limited)' if limited else ''}")
        preview = np.concatenate(preview_parts[:-1])
        raw = Path(tmp) / "preview.f32"
        preview.tofile(raw)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "f32le", "-ar", str(RATE), "-ac", "1", "-i", str(raw),
                        "-c:a", "libmp3lame", "-b:a", "192k", "-map_metadata", "-1", str(args.preview / "Bob_lines_preview.mp3")], check=True)
    meta = {
        "source": "All Player Character Voicelines Project Zomboid Build 42 [ru2twFa7XNQ].mp3 — 0:00–13:59.68 (Bob)",
        "target_lufs": TARGET_LUFS, "ceiling_dbtp": CEILING_DBTP, "lines": report,
    }
    (ROOT / "design" / "Audio_Survival" / "voice_lines_0.8.1.json").write_text(json.dumps(meta, ensure_ascii=False, indent=1), encoding="utf-8")
    t = 0.0
    lines = ["Little Alexey 0.8.1 — реплики Боба (тема Survival), в порядке воспроизведения", ""]
    for n, item in enumerate(report, 1):
        lines.append(f"{n}. {t:5.2f} с  {item['file']}  «{item['text']}» — {item['ru']} ({item['kind']}); исходник {item['source_seconds'][0]:.2f}–{item['source_seconds'][1]:.2f} с")
        t += item["duration"] + 0.8
    (args.preview / "Bob_lines_preview.txt").write_text("\n".join(lines) + "\n", encoding="utf-8-sig")


if __name__ == "__main__":
    main()
