---
paths:
  - "eval/lyrics/**"
---

# Lyrics-eval backend integration — verified API shapes and traps

Every shape below was proven against the LIVE API on 2026-08-05, and in several
cases the vendor docs were WRONG. Trust this file over the docs; re-verify only
if a call starts failing.

## Monthly model review (owner, 21.11.2026, #349)

**Scope first (owner's ruling, 21.11.2026, after the November run measured
the wrong things):** a candidate is run ONLY when it is a SOTA release NEWER
than the last review (a new version of a vendor's flagship) AND it can
plausibly beat production on quality AND cost both — its price per song is
written next to production's BEFORE any run. Never re-run a model or a line
already tested and closed as unusable (AssemblyAI U3-Pro, WhisperX, the
CTC / open-weight aligners, Qwen) unless the vendor shipped a NEW version.
Spending a review's budget on candidates that cannot improve and cheapen
both is a wasted review.

A model review runs once a month: the next one is due one month after the
last report's date (`eval/lyrics/reports/<date>-review.md`; the first was
2026-11-21, so the next is due 2026-12-21). Each review opens its own ticket
from #349's checklist: every candidate's newest release read on the vendor's
own page that day, each run on the current manifest with `score_aligner.py`
(gold-normalized ≤ 400 ms of ALL gold lines, errored fixtures kept in the
denominator), the production pair (mtl + Gemini 3.5 Transcribe) re-scored on
the same manifest, a table of vendor claim vs our number, and `CHAMPION.md`
updated. A paid candidate with no key in the secret channel is reported as
"no key", never skipped silently. A winner changes production only through a
design comment and the owner's ruling (a pipeline-version bump re-runs the
catalog).

- **dev1 runs the open-weight candidates without the Windows boxes:**
  `review_2026_11/prep_fixtures.py` rebuilds the fixture WAVs with the
  production separation chain, and the production aligner itself
  (LyricsAlignment-MTL, `aligners/lyrics_alignment_mtl/run.py` unchanged,
  upstream cloned) re-run on them is the input-parity anchor —
  `review_2026_11/run_review.sh` runs every stage in order. Every model is
  then read against mtl ON THE SAME AUDIO, never against a number measured on
  win-resolume's eval-cache alone.
- **dev1 venv trap:** a CPU `torchvision` wheel next to a `+cu128` torch makes
  every transformers audio model fail to import with the generic
  `Could not import module 'Wav2Vec2BertForCTC'` (the real error,
  `operator torchvision::nms does not exist`, only shows on a direct import of
  the modeling module). Install the matching `torchvision==<v>+cu128` from the
  PyTorch index.
- **A CTC model's read window is its TRAINED length, context included:**
  w2v-bert-lyrics / sylla were trained on ≤ 30 s, so each read is 30 s total
  (26 s kept + 2 s context each side). Reading "30 s + 2 s each side" (34 s)
  cost the no-text tier 1.1–2.7 pts on 2026-11-21 (aligners ≤ 0.3).
- **Whisper word timestamps (cross-attention DTW) cannot form lines:** words
  come back back-to-back (median gap 0 ms), so the 400 ms grouping yields
  ~0.1× the gold's lines (HeartTranscriptor-oss, 0.1 %). A Whisper-family
  candidate needs its own segment times, or it is no no-text tier.
- **The comparable view is the 17 fixtures the production pair has raw for**
  (`score_review.py` "common"); dev1 CAN download `vpwDdb8r9Bk` /
  `fHYLw-2tTx4`, and an ASR scored on them reads ~3 pts higher — never
  compare that "all" view with the baselines.
- **One GPU stage at a time on the 8 GB card, and HeartTranscriptor at batch
  1:** its word-timestamp DTW keeps every cross-attention, so heartlib's
  batch 16 (and 4) OOM the card even alone; the separation prep holds ~4 GB
  more. `heart_asr.py` defaults to 1 (the batch only groups independent
  chunks, the transcript is unchanged).

## Driving songs-snv from a backend session

- **`mcp__fleet__Call(win-songs-snv, FileWrite)` SILENTLY TRUNCATES content over ~20,000
  characters.** No error — it writes less than you gave it and reports the
  smaller count. Two dispatched agents lost significant time to this. Write
  large files in `append: true` chunks and verify the remote size/line count
  afterwards.
- **PowerShell mangles inline python.** `python -c "..."` breaks on `$`, quotes
  and backticks (`select key, length(value)` → *"The term 'value' is not
  recognized"*). ALWAYS `FileWrite` a `.py` file, then run it via `Shell`.
- **`FileRead` truncates around ~100,000 characters** (undocumented), and pulling
  a batch of result files one-by-one over MCP is punishingly slow. To retrieve
  many/large outputs, start a temporary `python -m http.server` on win-resolume,
  `curl` the files from the dev side, then stop the server. Two independent
  agents converged on this on 2026-08-05.
- Venv with `requests`: `C:\ProgramData\SongPlayer\cache\tools\lyrics_venv\Scripts\python.exe`.
  Fixture audio: `C:\ProgramData\SongPlayer\eval-cache\<video_id>_vocal16k.wav`.
- API keys live in SQLite `C:\ProgramData\SongPlayer\songplayer.db`, table
  `settings`. `eval-run\run_backend.py` holds a `BACKEND_SPECS` registry that
  injects them into the child's env — add new backends there. Never put a key on
  a command line or into a repo file. Note `gemini_api_key` is a COMMA-SEPARATED
  LIST (take the first entry).
- To store a NEW key without it ever touching the transcript: `airuleset.py
  secret request <NAME>` for a one-shot encrypted URL, then `secret exec <NAME>
  -- python3 store.py` where the script PATCHes
  `http://10.77.9.26:8920/api/v1/settings` (a dict of `{name: value}`, returns
  204), then `secret forget <NAME>`. `airuleset.py upload` is a FILE uploader —
  wrong tool for a credential.

## Vendor API shapes (verified live — docs were wrong where noted)

**DashScope / Qwen-Omni**
- Endpoint: the classic `https://dashscope-intl.aliyuncs.com/compatible-mode/v1/chat/completions`.
  **Docs claiming an `sk-ws-` workspace key needs a per-workspace
  `https://{WorkspaceId}.<region>.maas.aliyuncs.com` host are empirically FALSE** —
  the classic host resolves the workspace from the Bearer token. No
  `X-DashScope-WorkSpace` header needed. `dashscope-us` rejects an international key.
- Audio: `{"type":"input_audio","input_audio":{"data":"data:;base64,<B64>","format":"wav"}}`
  (empty MIME before `;base64,`). Set `modalities:["text"]` to avoid paying for
  synthesized speech. `stream:true` is documented as required.
- **The zh docs' "base64 must be <10 MB" is FALSE** — 19.2 MB base64 (14.4 MB raw)
  worked. The real failure is a TLS drop (`SSLEOFError`, not a clean 4xx) around
  57 MB base64; transcode anything over ~14 MB raw to mono MP3 first.
- `qwen3.8-max` has NO audio input (`input_modalities: ["text","image","video"]`,
  and video is frame-sampling only — the audio track is never decoded). Audio
  lives in the Omni line: `qwen3.5-omni-plus` / `-flash`.

**AssemblyAI Universal-3.5 Pro + same-call translation**
- `speech_models: ["universal-3-5-pro"]` — **dashes, not dots**; a wrong id
  returns HTTP 400 listing the valid set.
- Translation nests under `speech_understanding.request.translation`, NOT a
  top-level `translation` key.
- `match_original_utterance` requires `speaker_labels: true`.
- Translated text comes back per-utterance at
  `utterance["translated_texts"]["sk"]` — not `transcript["translation"]["sk"]`.
- Known limitation: translated text carries only utterance-level timing; per-word
  timings exist for the source language only.

**Gemini 3.5 Transcribe (`gemini-3.5-transcribe`, preview 2026-08; verified 2026-09-12)**
- Upload `POST https://generativelanguage.googleapis.com/upload/v1beta/files`
  (`x-goog-api-key`, `X-Goog-Upload-Protocol: raw`,
  `X-Goog-Upload-Header-Content-Type: audio/wav`, body = WAV bytes) → `file.uri`;
  poll `GET /v1beta/{file.name}` until `state != PROCESSING`; then
  `POST /v1beta/interactions` with `{model, input:[{type:"audio",uri,mime_type}],
  generation_config:{transcription_config:{language_codes:["en-US"],
  mode:{type:"verbatim",timestamp_granularities:["word"]}}}}`.
- `language_codes` (official reference, read 5.10.2026): BCP-47 hints of the
  languages PRESENT in the audio, several allowed; omitted or `[]` = automatic
  detection across 85+ locales. The supported table lists Spanish only as
  `es-419` / `es-US` (no `es-ES`, although the guide's short example uses it).
  A `language_codes` sent WITHOUT a `mode` returns a completed interaction with
  zero words (SpekoAI/gateway PR #78), so always send the mode. Production
  sends `["en-US", "es-419"]` since #144 (`g35t_client::LANGUAGE_CODES`); the
  eval backend's default stays `["en-US"]` so the 2026-09-12 numbers stay
  comparable. Set `G35T_LANGUAGE_CODES=en-US,es-419` to measure the
  production hint.
- Words: `steps[*].content[*].annotations[*]` with `type: "word_info"`,
  `start_offset`/`end_offset` as STRINGS `"5.200s"` / `"9s"` (100 ms grid), no
  per-word confidence. `DELETE /v1beta/{name}` afterwards.
- `custom_vocabulary` is refused together with word timestamps — no text-guided
  path. 30 min max per file with timestamps. ≈ $0.005/min; a free-tier key
  returns `429 … exceeded your current quota` after ~14 songs and recovers in
  minutes — rotate through the `gemini_api_key` CSV list (entry #1 of the
  five is INVALID: `API key not valid`).
- Result 2026-09-12: 19.7 % gold-normalized ≤400 ms own lines (best dedicated
  ASR), 29.5 % as time source under Qwen lines — below mtl 31.6 %. Report:
  `reports/2026-09-12-gemini-3-5-transcribe.md`.

**Soniox stt-async-v5**
- `POST /v1/files` (multipart) → `POST /v1/transcriptions` with
  `{"model":"stt-async-v5","file_id":...,"translation":{"type":"one_way","target_language":"sk"}}`
  → poll `GET /v1/transcriptions/{id}` (error detail is `error_message`) →
  `GET /v1/transcriptions/{id}/transcript`.
- Auth is `Authorization: Bearer <key>` (unlike AssemblyAI's raw token).
- **Translated tokens carry NO timestamps** and are produced at segment
  granularity; distinguish them by `translation_status`
  (`original`/`none` vs `translation`). Tokens can be sub-word — join on leading
  spaces before grouping.

## Scoring — ALWAYS state the denominator, and never quote one view alone

A 2026-08-06 adversarial review found four scoring defects that had already put
wrong numbers in front of the user. All are fixed; these are the invariants that
keep them fixed. **Quoting a bare "% ≤400 ms" is the mistake — it is meaningless
without its denominator.**

### Corrections (2026-08-06)

A second-pass prose review of this file's own claims (not the JSON scorers —
those were already correct) found two more errors in the bullets below,
independently of the scoring-defect fixes above.

| # | Was | Is now | Cause |
|---|---|---|---|
| 1 | Conditional-column denominator stated as **1138–1243** | **1138–1236.** The max `n matched` across every committed row (baseline 1191, `ctc` 1139, `ctc-star` 1138, `elevenlabs-fa` 1236, `lyrics-alignment-mtl` 1236) is 1236 — no `1243` value exists in any committed JSON. | Independently re-derived from `2026-08-05-aligner-scores.json` / `2026-08-05-combine-scores.json` / `aligners_11l/scores.json`. |
| 2 | Monotonic view "drops the dropped pair from numerator AND denominator, so every backend's number rises — only the relative ORDER is meaningful" — stated as a universal law | **Usually rises, but not always** — it can FALL when the reordered greedy pass re-pairs to worse deltas (e.g. `gemini36-flash × soniox-v5` 29.3%→21.5% in `2026-08-05-combine-experiment.md`). Also, the 27–28% "binding backwards" rate and the 34–39% "pairs dropped" rate are two different numbers, not one — the original text conflated them. | Overgeneralized without checking every report's combo rows. |

Three views now exist, and a backend comparison quotes at least the first two:

- **conditional** (`pct_within_400ms`) — divides by matched-AND-timed lines only,
  so each backend is graded on the subset it handled and the denominator VARIES
  per backend (1138–1236 in the shootout). Useful, but **not** "% of lines
  correctly timed", and it flatters whichever backend left most lines untimed.
- **gold-normalized** (`pct_gold_within_400ms`) — same numerator over the
  identical gold-line count. **This is the comparable figure.** In the shootout
  the conditional band was 29–44% while the gold-normalized band was 20–32%.
- **monotonic** (`monotonic_match`) — the same matcher with an ordering
  constraint. `greedy_match` has NO monotonicity constraint and picks the
  CLOSEST-START eligible candidate, so on repetitive worship material 27–28% of
  pairs bind backwards in the song; rejecting them cascades and removes
  34–39% of all pairs — two different numbers, not one. The penalty differs
  per backend by up to 4 points, which exceeded the reported winning margin.
  It drops the dropped pair from numerator AND denominator, which USUALLY
  raises each backend's number — but not always: it can FALL when the
  reordered greedy pass re-pairs to worse deltas (e.g. `gemini36-flash ×
  soniox-v5` 29.3%→21.5% in `2026-08-05-combine-experiment.md`). Only the
  relative ORDER is meaningful here, never the direction of change.

Also load-bearing:

- **`POISONED_FIXTURE_VIDEO_ID = "Xvm4_fWkXe8"` must be excluded identically by
  EVERY scorer.** `score_aligner.py` excluded it and `run_combine_experiment.py`
  did not, so the baseline pooled 22 fixtures against the aligners' 21 under a
  header saying 21 — and 297 of the baseline's 394 "untimed" lines came from that
  one fixture, inflating a headline figure 3.3×. A test pins the two constants
  together; keep it.
- **Errored fixtures keep their gold lines in the denominator**
  (`total_gold_lines_all_fixtures`). Otherwise a backend that crashes with NO
  output file scores strictly BETTER than one that honestly writes all-untimed
  nulls — and backends in the same shootout used opposite conventions.
- **`mean` and `p90` are still not quotable** (the out-of-order pairs carry most
  of the delta mass, including a physically impossible 603 s pair).
- **Runtime must be split by device.** A CUDA-OOM→CPU fallback blended two
  fixtures at ~575 s into a 19-fixture GPU mean of 106 s and published 150 s.
  `metadata.device` / `cuda_oom_retried` are carried through — read them.

Reuse `combine_lines_times.py` / `run_combine_experiment.py` / `score_aligner.py`
so numbers stay comparable across sessions; see the `## Corrections (2026-08-06)`
block at the top of each report in `eval/lyrics/reports/`.

Gold itself (lrclib/spotify/yt_subs line-sync) has its own **unmeasured** noise
floor, and the models often transcribe what is REALLY sung more accurately than
the gold text — which weakens text-similarity matching while the timing is fine.
Say so when quoting any figure. Measuring the gold's own accuracy on a few
hand-verified fixtures is the highest-value next step before any further model
hunting — until it exists, every number here is a floor, not a verdict.

## CI eval-checks — verify locally with the PINNED ruff, not your system ruff

The `eval-checks` CI job (`.github/workflows/ci.yml`) runs `ruff check eval/` +
`ruff format --check eval/` + `pytest eval/lyrics/tests` under **`ruff==0.5.7`**
(pinned in the pip install step). A newer local ruff (0.16.x) enables rules the
0.5.7 default set does not (RUF059, I001, E501…) and will report failures CI
never sees — do NOT trust it. Verify eval changes against CI's exact toolchain:

```bash
python3 -m venv /tmp/evalvenv
/tmp/evalvenv/bin/pip install -q ruff==0.5.7 pytest==8.3.2 jsonschema==4.23.0 requests==2.32.3
/tmp/evalvenv/bin/ruff check eval/ && /tmp/evalvenv/bin/ruff format --check eval/
/tmp/evalvenv/bin/python -m pytest eval/lyrics/tests -q
```

Deleting a backend means deleting its `tests/test_<backend>.py` too (pytest
imports it), but the run-script name-string registries (`BASELINE_BACKENDS` /
`COMBOS` / `DEFAULT_BACKENDS`) are dynamic — a stale name there is a `ruff`/
`pytest` no-op, not a failure, so prune them for cleanliness, not correctness.

## one-call Gemini 3.8 Flash eval (#144, 2026-09-23)

The decisive run (design record #144 comment 5801233778): `gemini-3.8-flash`,
ONE call, two arms — `whole` (whole vocal track) and `win60` (60 s `atrim`
windows, 5 s overlap, offsets added, overlap de-duplicated) — against the mtl
raw outputs re-scored on the SAME manifest.

- Code: `backends/gemini38_flash.py` (google-genai 2.24.0 structured output,
  `response_json_schema`, lazy import), `window_merge.py` (pure window math),
  `run_one_call.py` (manifest loop), prompt `prompts/one_call_karaoke.md` rev 2.
  Raw files `<raw-dir>\gemini38-flash-{whole,win60}_<video_id>.json`. A failed
  fixture is an ERROR ROW (never synthesized timing); a `win60` fixture that
  lost only some windows keeps the good windows' lines and records
  `metadata.n_window_errors` (both scorers print `window errors`). A re-run
  skips only complete files and retries error rows + partial rows (`--force`
  re-runs all).
- Overlap de-dup is one-to-one and needs the starts within 1.5 s (a chant
  repeating every few seconds stays two lines); a line cut at a window edge
  keeps its COMPLETE copy. A tail with < 5 s of new audio is folded into the
  previous window (no sliver calls). Inline audio up to 14 MB raw (base64 must
  fit the 20 MB request), longer songs go through the Files API.
- **Prompt-marker trap:** the prompt loader only accepts the PROMPT-START /
  PROMPT-END markers alone on their own line. The 2026-08-05 loader matched the
  header's inline mention and sent `` "` / `" `` as the system prompt — that
  spike's 7.3 % was measured with NO instructions (#144 comment 5801955795).
- Model id + SDK fields verified 2026-09-23 against
  https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash and the 2.24.0
  wheel source. Defaults = model as designed (no thinking cap, no temperature);
  `--thinking-level low|medium|high` exists but is not used for the decision run.
- `vpwDdb8r9Bk` / `fHYLw-2tTx4` have no cached `_vocal16k.wav` (and no mtl
  output) → error rows on BOTH sides, gold kept in the denominator.

**Run on songs-snv** (PowerShell, lyrics venv has google-genai 2.24.0; the
key CSV goes ONLY into the process env — never echoed, never on argv; invalid
key #1 and 429s rotate automatically). Since #229 `GET …/api/v1/settings`
shows `gemini_api_key` as `********` (`settings-masking.md`), so the key CSV
is read read-only from SongPlayer's database inside Python, by
`C:\ProgramData\SongPlayer\eval-run\read_gemini_key.py` (inline `python -c`
breaks in PowerShell, above). First, as its own step: run
`New-Item -ItemType Directory -Force C:\ProgramData\SongPlayer\eval-run | Out-Null`
and `FileWrite` that script, exactly as `dubbing-eval.md` ("Reading the
Gemini key") shows; `--all` prints the whole CSV. Then run the block below
unchanged. UNVERIFIED on the box until its first run (#229). Code from the
integrated branch (`<ref>` = `dev` or the merge sha):

```powershell
$root = 'C:\ProgramData\SongPlayer\eval-run\one-call-144'
New-Item -ItemType Directory -Force $root | Out-Null
Invoke-WebRequest "https://codeload.github.com/zbynekdrlik/songplayer/zip/<ref>" -OutFile "$root\src.zip"
Expand-Archive "$root\src.zip" "$root\src" -Force
$repo = (Get-ChildItem "$root\src" -Directory | Select-Object -First 1).FullName
$py = 'C:\ProgramData\SongPlayer\cache\tools\lyrics_venv\Scripts\python.exe'
$env:GEMINI_API_KEY = & $py C:\ProgramData\SongPlayer\eval-run\read_gemini_key.py --all
Set-Location $repo
# smoke ONE fixture per arm first (catches a request-shape 400 before 40 calls)
& $py -m eval.lyrics.run_one_call --mode whole --raw-dir "$root\raw" --only 5JW87KKDTcU
& $py -m eval.lyrics.run_one_call --mode win60 --raw-dir "$root\raw" --only 5JW87KKDTcU
# then the whole manifest (the smoke files are complete -> skipped)
& $py -m eval.lyrics.run_one_call --mode whole --raw-dir "$root\raw"
& $py -m eval.lyrics.run_one_call --mode win60 --raw-dir "$root\raw"
Remove-Item Env:\GEMINI_API_KEY
```

Exit 1 = a re-run can still fill a gap (error rows / lost windows) → re-run the
same line, it retries only those, at most 3 runs per fixture
(`metadata.attempt`; a fixture still failing after that is deterministic — left
as is, printed as `exhausted=N`, its errors shown in scoring). Exit 0 means
nothing a re-run can fix remains — read the summary line: the expected end
state is `missing input: 2` (`vpwDdb8r9Bk`, `fHYLw-2tTx4` have no WAV) and
`exhausted=0`; any exhausted fixture is named in the report. Pull
`$root\raw\*.json` back with the `python -m http.server` trick above into
`eval/lyrics/reports/2026-09-2x-one-call-raw/`.

**Score (dev side, repo root)** — both arms AND mtl through `score_aligner.py`
(identical views), plus `score_one_call.py` for the SK / past-end columns:

```bash
python3 -m eval.lyrics.score_aligner --raw-dir eval/lyrics/reports/2026-08-05-aligner-raw \
  --backends lyrics-alignment-mtl --out eval/lyrics/reports/2026-09-2x-mtl-rescore.json
python3 -m eval.lyrics.score_aligner --raw-dir eval/lyrics/reports/2026-09-2x-one-call-raw \
  --backends gemini38-flash-whole gemini38-flash-win60 \
  --out eval/lyrics/reports/2026-09-2x-one-call-aligner-views.json
python3 -m eval.lyrics.score_one_call --raw-dir eval/lyrics/reports/2026-09-2x-one-call-raw \
  --out eval/lyrics/reports/2026-09-2x-one-call-scores.json
```

**Decision rule (written before the run):** an arm WINS iff its `same-denom
gold_within400_all` (over all 1414 non-poisoned gold lines, errored fixtures
included) is ≥ mtl's same figure AND `lines past audio end: 0`. Otherwise mtl
stays for timing and only the translation moves. Quote the conditional and
monotonic views beside it, never alone. mtl baseline re-scored 2026-09-23 on
the current manifest (17 fixtures scored, 2 errored): **31.2 % of all 1414**
gold lines (`same-denom` — the bar), 35.3 % of the 1249 gold lines in its 17
scored fixtures, monotonic 31.3 % (also over those 1249), conditional 49.8 %
(over its 885 matched+timed lines) — only the first is comparable to an arm's
`same-denom` figure. An arm with `window errors` > 0 is re-run (up to the
3-attempt cap) before its numbers are quoted; whatever remains is quoted WITH
its window-error count.

## mtl aligner memory + on-box probe (#144 r3)

- **The upstream `wrapper.align` runs whole-song forwards with autograd ON.**
  It keeps the acoustic model's whole-song graph alive while the boundary model
  runs; past ~4:15 an unchecked allocation in torch's CPU conv2d faults the
  interpreter (`c10.dll 0xc0000005`, ~8 s after `preprocess done`). Our
  `run.py::align_fixture` wraps EACH of the three `wrapper.align()` calls (cuda,
  cpu, cuda-OOM→cpu retry) in `torch.inference_mode()` via `_inference_ctx()` —
  drops the graph (probe B: 170 s, peak WS 2.9 GB, identical output, so NO
  `LYRICS_PIPELINE_VERSION` bump). Never remove it; never call the wrapper
  outside it. The mtl child also carries `-X faulthandler` (`mtl_aligner.rs::
  build_args`, before the script path) so any future AV prints the Python stack
  to the stderr tail `run_once` already logs.
- **On-box probe recipe that found it:** pause the workers via
  `PATCH /api/v1/settings {"lyrics_worker_enabled":"false","stem_worker_enabled":"false"}`,
  then run `verify\mtl_probe.py` DETACHED with `Start-Process
  -RedirectStandardOutput/-RedirectStandardError` (Windows PowerShell 5.1 has NO
  `-PriorityClass` — set `$p.PriorityClass='Idle'` and
  `$p.ProcessorAffinity=[IntPtr]0xE00000` on the launcher AND on its `python.exe`
  child after start), `-X faulthandler` so an AV prints the stack; re-enable the
  workers afterwards.
- **`mtl_aligner_venv\Scripts\python.exe` is the venv LAUNCHER (268 KB), not the
  interpreter** — the real CPython is a child `C:\Program Files\Python312\
  python.exe`. So a containment fault sampler on the launcher pid sees 0 faults/s
  and Application-log crash events name the SYSTEM python path, not the venv one.

## Gate replay on the eval set — the one-way line walk loses lines (#144 first-week review, 2026-10-08)

- **What was replayed:** a Python port of `reference_gate::evaluate`
  (`match_lines` + `sung_coverage`, the gate's own `normalize_word`) on the mtl
  lines of `reports/2026-08-05-aligner-raw/lyrics-alignment-mtl_*.json`
  against the real Gemini 3.5 Transcribe words of `reports/2026-09-12-raw`,
  and on the current manifest gold lines against the same words (no mtl).
  Leave out `JjgkhHlTROQ`: its 2026-09-12 g35t transcript has 6 words.
- **Result (all inputs complete texts unless noted):**
  - mtl lines, 21 fixtures: the current gate passes **4**, fails 15 on
    matched lines < 0.60; with lines matched through the LCS word alignment
    (a line counts when ≥ half its words are on it, its start = the ASR start
    of its first aligned word) it passes **18**. The 3 left are correct
    rejections: `Xvm4_fWkXe8` (poisoned) and `edZVnKxKEUU` / `xPkg_vW4yE0`,
    whose 2026-08-05 texts were partial (53 / 13 lines; 90 / 68 today).
  - gold lines, 18 fixtures: matched-lines fails 10 → **0**. (Their timing
    checks then fail on LRCLIB gold timing noise, not on the walk.)
- **Mechanism:** `match_lines` looks for each line's 3-, 2-, then 1-word
  prefix at or after a cursor that never moves back. After an ASR mishearing
  ("Can't take my worship" heard as "can …"), the 1-word fallback finds the
  word minutes later and orphans every line in between. The same mtl lines
  read median +102 s / +313 s / +444 s (KeZaADiRHVI / p74PDWAFk0A /
  q5m09rqOoxE) through the walk and +8 / −27 / −46 ms through the LCS. So a
  large `median_signed_ms` in an audit is first a walk artifact, not mtl's
  wrong-repetition failure. The production numbers this explains are in the
  `lyrics-pipeline` skill § "Observed operational numbers".
