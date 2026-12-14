# Singing Profile v1 (`singing-v1`)

Standard V2 adapter profile for singing voice conversion (`std/singing.convert`), line-timed or full-song singing relyrics (`std/singing.relyrics`), and standalone vocal-lyrics alignment (`std/singing.align`).

## Transport and Capability Keys

- Transport slot: `generic`
- Standard capability keys:
  - `singing.convert`
  - `singing.relyrics`
  - `singing.align`
- Operations declaring dynamic UI/preflight inputs MUST set `"inputProfile": "operation-input-v1"` and negotiate `operation-input-preflight-v2`.
- Full-song style/arrangement cover continues to use `std/music.cover` v1 (`profiles/music-v1/cover.input.schema.json`), which remains byte-frozen.

## Voice Asset Management Reuse (S05)

Singing adapters that support platform voice IDs or voice enrollment MUST reuse the existing `speech-v1` voice asset operations rather than inventing parallel operations:

- `std/speech.voices.list` v2 (`voices-v2.input.schema.json`)
- `std/speech.voice.enroll` v3 (`voice-enroll-v3.input.schema.json`)
- `std/speech.voice.get` v1 (`voice-get.input.schema.json`)
- `std/speech.voice.delete` v1 (`voice-delete.input.schema.json`)

Voice IDs are scoped to `(pluginId, bindingId, accountScope)`. Ordinary `std/singing.convert` or `std/singing.relyrics` submissions MUST NOT implicitly enroll, overwrite, or delete cloud voices.
