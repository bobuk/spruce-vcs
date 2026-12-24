Ролик длиннее восьми минут, проверка ослаблена

Follow-up of slides#03 after its review in main (commit cd26e7e5cc7c0ef51053fbe8a61ae40d21c93138).

Criteria:
1. Fixed: [medium] docs/slides/check.py:45 — Criterion 2 (and the Spec's 6-8 minute goal) requires each language's total duration with pauses to stay within 360-480 seconds, which passed on the base commit (396s EN, 400s RU). After slides#03, the English script alone is 516.1s (8:36) and timeline.py:71 takes max(en, ru) per beat, pushing both the combined timeline and rough-cut-ru.mp4 to 518.55s (8:39) even though Russian alone is 469.3s (7:49). At the same time, check.py:45 relaxed the check from `360 <= elapsed <= 480` per language to `420 <= sum(s.seconds for s in shots) <= 600` combined. Trim ~40s of wording (primarily in narration-en.md) or compute per-language timelines within 360-480s, and restore the 360-480s per-language bound in check.py.
2. Fixed: criterion 2 not met: **What spruce does and how it works is explained:** met. The explanation is on slides 2, 5, 6, 8 and 11.