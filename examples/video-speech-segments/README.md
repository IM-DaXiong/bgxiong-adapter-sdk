# Local video-speech-segments sample

Demonstrates a package that negotiates `video-speech-segments-v1` and may return either
`kind: "final"` or a flat `segments[]` covering `0..sampleCount`.

## Fixtures

- `result.final.example.json` — single final video receipt
- `result.segments.example.json` — two contiguous segments with `video.mediaId`

Set configuration `resultMode` to `final` or `segments` (default).

## Host 联调

The host worktree stages these JSON shapes through `completed_speech_delivery` /
`plan_adapter_segments` / `enter_adapter_review` without calling remote H3/Wan GPUs.
Build wasm with the SDK example toolchain when exercising a live adapter process;
fixture-only receive tests do not require GPU.
