---
paths:
  - "crates/sp-server/src/metadata/**"
  - "crates/sp-server/src/reprocess/**"
  - "crates/sp-server/src/api/metadata*.rs"
  - "crates/sp-server/src/gemini_api*.rs"
  - "crates/sp-server/src/lyrics/g35t_client.rs"
  - "e2e/post-deploy-metadata.spec.ts"
  - "e2e/post-deploy-flac.spec.ts"
  - "crates/sp-server/src/api/routes.rs"
  - "crates/sp-server/src/api/routes_tests_patch_metadata.rs"
---

# Metadata providers: ONE chain, the Gemini key LIST, a live gate (#136)

On 29.9.2026 ~110 videos played on the wall and the Presenter under their raw
YouTube title ("Stand On Your Promise by The Emerging Sound (feat. …)") and CI
stayed green. Three defects stacked (design record: #136 comment 5887954703):
the Gemini provider sent the whole comma-separated `gemini_api_key` as ONE
`x-goog-api-key` (Google refused it in ~40 ms), the reprocess worker had its
own list with Gemini alone (so it could never repair a row while Claude
answered correctly), and nothing ever ran the real providers.

## The one chain

- `metadata::provider_chain(&pool, ai_client, gemini_csv, gemini_model)` =
  [the OpenRouter text provider (#321: the `metadata` task's model, name
  `openrouter`), Gemini], gated on the node's paid-AI switch (#229
  item C, `paid-ai.md`): `ProviderChain::providers()` is async and answers
  `None` while it is off — a download then takes the title parser's name
  marked for the repair, the repair a peer's title only, and
  `POST /api/v1/metadata/probe` answers 409; a test's chain
  (`ProviderChain::new`, `provider_chain_at`) is never gated. A pair taken
  from a peer whose title there is a parser's is named by the parser too
  (`peer-exchange.md`). `lib.rs` builds it ONCE; the same `Arc` goes
  to `DownloadWorker`, `ReprocessWorker` and `AppState.metadata_chain` (the
  probe + `status.metadata`). Both workers take `Arc<ProviderChain>`; an
  ad-hoc provider list must not be wired in again (`ProviderChain::new` is
  `pub` for tests and composition, so this is a rule, not a type guarantee).
  Never build a second provider list anywhere.
- Gemini is in the chain even with no key: it then fails at once with "no API
  key configured", visible on the status, instead of silently vanishing.
- Every chain member is wrapped (`chain::Recorded`): each call's outcome +
  latency goes to `MetadataHealth` and to the log (INFO answered / WARN
  failed). `get_metadata` therefore logs a provider failure only at DEBUG.
- ONE walk of the chain: `metadata::first_answer` (sanitize; a song the
  emoji sanitizer reduces to nothing is no answer — ask the NEXT provider;
  keep every provider's reason, flag a rate limit). The download path
  (`get_metadata` = first_answer, else the title parser) and the repair path
  (`ReprocessWorker::try_providers`) both call it — never walk the providers
  by hand (review round 3 found the repair walk could store `song = ""`).

## Gemini on the key list

- ONE Gemini key-list contract: `crate::gemini_api` (the API root,
  `gemini_keys_from_setting`, `key_verdict`, `send_on_key` = one key's
  request + its same-key 5xx retries after `RETRY_BACKOFFS` 2/4/8/16 s). The
  lyrics transcription (`lyrics::g35t_client`) and `metadata::gemini` rotate
  over every key and both send through `send_on_key` / judge by
  `key_verdict` — never a local copy of the rules or the loop (review rounds
  1-2 found two diverging copies). The dub worker (`dabing::worker`) takes
  the FIRST key only (no rotation).
- Metadata reads `gemini_api_key` / `gemini_model` ONCE at startup
  (`lib.rs`): a key change needs a SongPlayer restart (lyrics reads the
  setting per song).
- `GeminiProvider::new(keys, model)` takes the SPLIT list — always
  `gemini_api::gemini_keys_from_setting(csv)`, never the raw setting. One key
  per request; a 429 or a key refusal (403, a 400 whose body names the API
  key) → next key; a 5xx → the SAME key again after each pause; anything else
  stops (it would fail the same on every key). All keys failed →
  `RateLimited(detail)` when any was 429 (the reprocess worker's cooldown),
  else `ApiError(detail)`. The clean-up pass uses the key that answered and
  never retries (it is cosmetic).
- An error text / log line carries the key INDEX (`key 2 of 5`), the status
  and a ≤ 200-char body excerpt redacted (longest key first) BEFORE the cut —
  never a key. ONE excerpt + redaction: `gemini_api::body_excerpt` (one
  line, `redact_keys`, then the cut; #144) — `GeminiProvider::excerpt` cuts
  at 200, `g35t_client` at 400 — and every `g35t_client` failure text is
  redacted with every key, so the live g35t probe answers it as is. A
  recorded / probed provider error is cut to 300 chars
  (`health::bounded_error`): a Claude error carries the proxy's whole reply.
- **The model** (`gemini_model`, default `DEFAULT_GEMINI_MODEL`) is
  `gemini-3.8-flash` since 15.10.2026. That day `gemini-3.1-pro-preview`
  took 59 s grounded and over 120 s even for "reply OK", past the
  provider's 90 s request bound, and the live gate failed twice. 3.8 Flash
  answered the gate's video correctly in 5.2 s (3.7 / 3.5 Flash in
  5–7 s). It was the newest Gemini in `GET /v1beta/models` for the box's
  key; no Pro newer than 3.1 is listed. The box's stored `gemini_model`
  setting wins over the default: change it on each box too (metadata
  reads it at startup). Re-check the list before any change: newest model
  only.
- Request tools: `"tools": [{"google_search": {}}]` is still the grounding
  tool for `generateContent` on Gemini 3 Pro (ai.google.dev, checked
  29.9.2026). The answer text is every non-thought part joined.

## Visibility + the gate

- `GET /api/v1/status.metadata {failed_videos, providers: [{name,
  last_ok_at_ms, last_error}]}`. `failed_videos` counts
  `health::REPAIR_QUEUE_WHERE` — the SAME predicate the reprocess worker
  selects by (one constant), `null` (never a false 0) if unreadable.
- **An operator's title correction is final (#136, release 0.69.0 blockers).**
  `PATCH /api/v1/videos/{id}` with `song` or `artist` also sets
  `gemini_failed = 0, metadata_source = 'manual'`. `REPAIR_QUEUE_WHERE`
  excludes `metadata_source = 'manual'` (`IS NOT`, so a NULL source stays in),
  so the repair never writes over a correction or renames its files. A PATCH
  of the other fields only leaves both alone.
  - **A correction made WHILE a batch runs** (review round 2): `process_all`
    reads the queue once, then each row waits for the providers. So
    `reprocess_one` re-reads the row under `cache::SONG_FILES` with
    `WHERE id = ? AND REPAIR_QUEUE_WHERE` and returns `LeftQueue` (nothing
    renamed or written) when it left the queue; `patch_video` runs a title
    UPDATE under the same lock, so the PATCH and that re-check + write
    serialize. Never add a repair write outside that locked re-check.
  - Pinned by `api/routes_tests_patch_metadata.rs`:
    `a_patched_title_survives_the_metadata_repair` (the real router, then
    `ReprocessWorker::process_all`) and
    `a_correction_made_while_the_repair_batch_runs_survives` (the provider
    mock makes the real PATCH during its call),
    `a_title_patch_waits_for_the_song_files_lock` and
    `a_patch_of_other_fields_does_not_wait_for_the_song_files_lock` (the
    lock and its `corrects_title` gate); and
    `health_tests.rs::a_manual_row_is_not_in_the_repair_queue`. Nothing reads
  `metadata_source` back into `MetadataSource`, so `'manual'` needs no enum
  variant (`metadata::manual::MANUAL_SOURCE`).
  - **The correction belongs to the VIDEO** (ROZHODNUTÉ 5908227964 item 1,
    lane A; lane B's review round 1 listed it as a limit). The same YouTube
    video in another playlist is another row (14 ids had 2+ rows on the box,
    30.9.2026), and one video is one song with one title. So after its own
    UPDATE, still under `cache::SONG_FILES`, a title PATCH runs
    `metadata::manual::apply_to_video`: every row of the `youtube_id` takes
    the patched row's song / artist with `'manual'` + `gemini_failed = 0`,
    and each row's files are renamed after the correction (no `_gf`) in the
    cache dir through `cache::rename_song_files`, the set read right before
    its move and recorded on every row that recorded it
    (`SongColumns::record`, the repair's statement). A row not downloaded
    yet takes the title and records no files. A song-only or artist-only
    PATCH spreads the patched row's WHOLE title — but never an EMPTY song
    (review round 1: `song = COALESCE(NULLIF(?, ''), song)`): an
    artist-only PATCH of a row not downloaded yet leaves every row's song,
    and each row's files are named after that row's own title. Pinned by
    `a_title_correction_applies_to_every_row_of_the_video` (the real
    router: two rows sharing files, a row not downloaded, another video
    untouched, the stem following the audio) and
    `an_artist_only_correction_of_a_row_with_no_song_keeps_the_songs`.
    `apply_to_video` is two steps, `spread_title` (the UPDATE, taking the
    `metadata_source` it writes) and `rename_rows` (each row's files): #269's
    title follow (`peer::follow_title`) writes a peer's title through the
    same two, with the peer's label (a peer's operator title stays
    `'manual'` here), renaming first and writing only once every set moved.
  - **An artist ALONE for a video with no song is refused** (review round
    2): a download keeps a correction only with its song (below), so an
    artist-only PATCH of a video no row of which has a song yet (none
    downloaded) answers 400 and writes nothing
    (`metadata::manual::refused_title`, which also refuses a
    whitespace-only song; a missing row stays 404). The dashboard sends
    the song with the artist. Pinned by
    `an_artist_alone_for_a_video_with_no_song_is_refused`.
  - **A download keeps it** (item 2): `DownloadWorker::process_next` takes
    the title from `metadata::manual::download_title`, which keeps a
    corrected video's title (a row of that `youtube_id` with `'manual'` and
    a song; the lowest id) and never asks the provider chain over it; the
    row records `'manual'` again. That covers a re-download (a row reset to
    `normalized = 0` by the startup 48 kHz reset, `startup.rs`) and the
    first download of the same video added to another playlist later.
    The title is read before the download and the loudnorm (about a
    minute), so a correction can land in between (review round 1): the
    worker records through `metadata::manual::record_download`, which
    reads the video's correction again under `cache::SONG_FILES` and, when
    there is one, renames the fresh pair after it and records it
    (`a_correction_made_during_the_download_names_the_fresh_pair`).
    `process_next` needs yt-dlp, so its calls are pinned by its source
    (`manual_tests.rs::the_download_worker_takes_the_title_from_download_title`).
- `POST /api/v1/metadata/probe {youtube_id, title}` runs EACH provider's `check` (its
  `extract`, for less where it can, #454) on its own (concurrently, each bounded by `PROBE_TIMEOUT` = 180 s, below the spec's
  220 s so a hung provider fails the gate WITH its name), returns each
  outcome, writes nothing. 400 on an empty id / title or one over 64 / 500
  characters (refused before it is logged or sent to the paid providers); a
  missing field is axum's 422.
- `e2e/post-deploy-metadata.spec.ts` probes `gq-4FVRr_ow` with its YouTube
  title: the chain must be [openrouter, gemini] and every provider must answer
  "Stand On Your Promise" / an artist containing "Emerging Sound" (case-
  insensitive). A new provider, model or key-format change must keep this
  gate green on the box, not just the unit tests.
- The transcription has its own live gate (#144): `POST /api/v1/lyrics/g35t/probe`
  and `e2e/post-deploy-g35t.spec.ts`, see `.claude/rules/lyrics-reference-text.md`.
- The reprocess worker WARNs a failed row with EVERY provider's reason, in
  chain order, once per attempt (`backoff_s` = the stage's wait; stages
  shorter than the 30-min cycle are retried every cycle).
- Never gate provider health on stored rows ("at least one video has provider
  metadata"): `post-deploy-flac.spec.ts` had exactly that check and it PASSED
  on 29.9.2026 with 108 rows parser-titled (run 36553367664). It now checks
  only that stored metadata is clean; provider health is the live probe.
  `failed_videos` is logged, not asserted to 0 — right after a deploy the
  reprocess worker is still draining it.

## Tests (no live API in CI)

- `GeminiProvider::with_api_root` / `chain::provider_chain_at` point Gemini at
  a wiremock server; `metadata::test_support` has the fixed video, the
  OpenRouter (`/v1/chat/completions`, `openrouter_answers` /
  `openrouter_refuses`) and Gemini answer shapes, and
  `received_keys` (the header of every request, in order).
- wiremock's `header(k, v)` matcher SPLITS a request's header value on
  commas: a request carrying `k1,k2` does NOT match `header("x-goog-api-key",
  "k1")`. Assert the raw header through `received_keys` when the test is
  about what was sent.
- An OpenRouter mock that fails should answer a 4xx: `AiClient` retries 429 / 5xx
  (#145: after the `Retry-After`, else 5 / 20 / 60 s). A test that must
  drive a 5xx through the client injects `RetryPolicy::NO_WAIT`
  (`AiClient::with_retry_policy`, `ai/retry.rs`): the same 3 retries, no
  real wait. A Gemini 5xx test sets millisecond pauses with
  `GeminiProvider::with_retry_backoffs` (test-only).
- `.cargo/mutants.toml` no longer excludes `reprocess/` (only its timer loop
  `ReprocessWorker::run`): a changed line there needs its killing test.
- The #136 RED kept the old behaviour in two named spots (the key list joined
  into one header; `try_providers` keeping only the last error) — the same
  pattern works for a later change here.
